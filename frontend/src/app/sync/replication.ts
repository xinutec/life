import { WritableSignal } from '@angular/core';
import { RxCollection, RxReplicationWriteToMasterRow } from 'rxdb';
import { replicateRxCollection } from 'rxdb/plugins/replication';
import { EMPTY, Observable, fromEvent, interval, map, merge } from 'rxjs';

import { assertNever, classifyFetchResponse } from '../shared/api-error';
import { PULL_INTERVAL_MS } from './cadence';
import { isRecord, numberField } from '../shared/narrow';
import { SyncSource, SyncStatus } from './sync-status';

/** A document as it travels over sync: the local doc plus RxDB's tombstone. */
export type Synced<T> = T & { _deleted: boolean };

/** Throws on a lost session, after reporting it; offline and server failures
 *  return, and the caller's own throw retries them. */
export function guardAuth(
  res: Response,
  syncError: WritableSignal<string | null>,
  onAuthLost?: () => void,
): void {
  const f = classifyFetchResponse(res);
  switch (f.kind) {
    case 'ok':
    case 'offline':
    case 'server':
      return;
    case 'unauthenticated':
      syncError.set('login required — reopen the app to sign in');
      onAuthLost?.();
      throw new Error('auth-required');
    default:
      assertNever(f);
  }
}

/** The body of a refused push. */
export interface Refusal {
  error: string;
}

/** Why the server refuses these entries for good, or null when it does not: a 400
 *  answers the entry, where every other failure is about now and worth a retry. */
async function refusal(res: Response): Promise<string | null> {
  if (res.status !== 400) return null;
  const body: unknown = await res.json().catch(() => null);
  const said = isRecord(body) ? body['error'] : null;
  return typeof said === 'string' ? said : 'The server refused an entry';
}

/** The HTTP pull/push replication every synced collection uses (see
 *  docs/design/sync.md). */
export function startHttpReplication<T extends { ulid: string }>(opts: {
  collection: RxCollection<T>;
  /** Stable RxDB replication identity, e.g. 'shopping-http-sync'. */
  identifier: string;
  /** Sync endpoint, e.g. '/api/sync/shopping'. */
  path: string;
  syncError: WritableSignal<string | null>;
  syncStatus: SyncStatus;
  label: SyncSource;
  /** Replication stops after calling this: only a fresh login helps. */
  onAuthLost: () => void;
  /** For tests; the app uses PULL_INTERVAL_MS. */
  pollMs?: number;
}) {
  let authLost = false;
  /** Entries the server refused, by ulid, with why: they are only on this device. */
  const refused = new Map<string, string>();

  /** The server answered: what is left to say is what it refused. */
  const settled = () => {
    const [why] = refused.values();
    const message =
      why === undefined ? null : `${why}. It is only on this device until you fix it.`;
    opts.syncError.set(message);
    if (message === null) opts.syncStatus.clearError(opts.label);
    else opts.syncStatus.reportError(opts.label, message);
    // A stall throws nothing, so only a reported success shows we are current.
    opts.syncStatus.reportSuccess(opts.label);
  };

  /** The conflicts, or why the server refuses these rows for good. */
  const send = async (rows: RxReplicationWriteToMasterRow<T>[]): Promise<Synced<T>[] | string> => {
    const res = await fetch(opts.path, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      credentials: 'include',
      body: JSON.stringify(rows),
    });
    guardAuth(res, opts.syncError, () => (authLost = true));
    const why = await refusal(res);
    if (why !== null) return why;
    if (!res.ok) throw new Error(`push failed: ${res.status}`);
    const conflicts: unknown = await res.json();
    if (!Array.isArray(conflicts)) throw new Error('push returned a malformed response');
    for (const row of rows) refused.delete(row.newDocumentState.ulid);
    // eslint-disable-next-line @typescript-eslint/no-unsafe-type-assertion -- checked to be an array above
    return conflicts as Synced<T>[];
  };

  /** One entry the server can never store has its whole batch refused, and every edit
   *  after it waiting. So a refused batch goes again one by one: the rest get through,
   *  and only that entry stays behind. */
  const oneByOne = async (rows: RxReplicationWriteToMasterRow<T>[], why: string) => {
    const conflicts: Synced<T>[] = [];
    for (const row of rows) {
      const answer = rows.length === 1 ? why : await send([row]);
      if (typeof answer === 'string') refused.set(row.newDocumentState.ulid, answer);
      else conflicts.push(...answer);
    }
    return conflicts;
  };

  // Without `pull.stream$`, `live: true` pulls once and the tab freezes.
  // Keep `waitForLeadership` (the default): only the leader tab replicates.
  const heartbeat$: Observable<'RESYNC'> = merge(
    interval(opts.pollMs ?? PULL_INTERVAL_MS),
    typeof window === 'undefined' ? EMPTY : fromEvent(window, 'online'),
  ).pipe(map(() => 'RESYNC' as const));

  const replication = replicateRxCollection<T, { rev: number }>({
    collection: opts.collection,
    replicationIdentifier: opts.identifier,
    live: true,
    retryTime: 5000,
    pull: {
      batchSize: 200,
      stream$: heartbeat$,
      handler: async (checkpoint, batchSize) => {
        const since = checkpoint?.rev ?? 0;
        const res = await fetch(`${opts.path}?since=${since}&limit=${batchSize}`, {
          credentials: 'include',
        });
        guardAuth(res, opts.syncError, () => (authLost = true));
        if (!res.ok) throw new Error(`pull failed: ${res.status}`);
        // Rows are trusted; the two shapes RxDB cannot survive are checked (a
        // missing rev would rewind every pull to 0).
        const body: unknown = await res.json();
        const documents =
          isRecord(body) && Array.isArray(body['documents']) ? body['documents'] : null;
        const rev = numberField(isRecord(body) ? body['checkpoint'] : null, 'rev');
        if (documents === null || rev === null) throw new Error('pull returned a malformed batch');
        settled();
        // eslint-disable-next-line @typescript-eslint/no-unsafe-type-assertion -- the pull rows carry _deleted
        return { documents: documents as Synced<T>[], checkpoint: { rev } };
      },
    },
    push: {
      batchSize: 50,
      handler: async (rows) => {
        const answer = await send(rows);
        const conflicts = typeof answer === 'string' ? await oneByOne(rows, answer) : answer;
        settled();
        return conflicts;
      },
    },
  });
  replication.error$.subscribe((err) => {
    const message =
      (authLost ? opts.syncError() : null) ??
      'Can’t reach the server — changes are saved on this device and will sync when it’s back.';
    opts.syncStatus.reportError(opts.label, message);
    if (authLost) {
      // RxDB would retry every 5s forever, certain to fail the same way.
      opts.onAuthLost();
      void replication.cancel();
      return;
    }
    console.warn(`[${opts.label}]`, err);
  });
  return replication;
}
