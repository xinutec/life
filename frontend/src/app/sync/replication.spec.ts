import { signal } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { createRxDatabase, type RxCollection, type RxJsonSchema } from 'rxdb';
import { replicateRxCollection } from 'rxdb/plugins/replication';
import { getRxStorageMemory } from 'rxdb/plugins/storage-memory';
import { describe, expect, it, vi } from 'vitest';

import { AuthState } from './auth-state';
import { guardAuth, startHttpReplication } from './replication';
import { SyncStatus } from './sync-status';

/** Minimal Response stand-in — guardAuth classifies status/ok/redirected/headers. */
function res(over: {
  status?: number;
  contentType?: string | null;
  redirected?: boolean;
}): Response {
  const status = over.status ?? 200;
  return {
    status,
    ok: status >= 200 && status < 300,
    redirected: over.redirected ?? false,
    headers: new Headers(
      over.contentType === null ? {} : { 'content-type': over.contentType ?? 'application/json' },
    ),
  } as Response;
}

describe('guardAuth — expired-session detection on sync fetches', () => {
  it('lets a healthy JSON response through and leaves the error signal alone', () => {
    const err = signal<string | null>(null);
    const lost = vi.fn();
    expect(() => guardAuth(res({}), err, lost)).not.toThrow();
    expect(err()).toBeNull();
    expect(lost).not.toHaveBeenCalled();
  });

  it('flags 401 and 403 as login-required', () => {
    for (const status of [401, 403]) {
      const err = signal<string | null>(null);
      expect(() => guardAuth(res({ status }), err)).toThrow('auth-required');
      expect(err()).toContain('login required');
    }
  });

  it('tells the caller the session is gone, so replication can stand down', () => {
    // A 401 is not transient: retrying it forever neither recovers nor
    // informs, so the guard must report the loss rather than just throw.
    for (const status of [401, 403]) {
      const lost = vi.fn();
      expect(() => guardAuth(res({ status }), signal<string | null>(null), lost)).toThrow();
      expect(lost).toHaveBeenCalledOnce();
    }
    // A redirect to the login page is the same story, wearing a 200.
    const lost = vi.fn();
    expect(() =>
      guardAuth(
        res({ redirected: true, contentType: 'text/html' }),
        signal<string | null>(null),
        lost,
      ),
    ).toThrow();
    expect(lost).toHaveBeenCalledOnce();
  });

  it('does NOT report the session lost for a plain server error', () => {
    // A 500 IS transient — retrying is right, and flipping the app to signed-out
    // would throw the user onto a login page over a blip.
    const lost = vi.fn();
    expect(() => guardAuth(res({ status: 500 }), signal<string | null>(null), lost)).not.toThrow();
    expect(lost).not.toHaveBeenCalled();
  });

  it('flags a followed redirect — the stale-cookie 302→login-page→200 case', () => {
    const err = signal<string | null>(null);
    expect(() => guardAuth(res({ redirected: true, contentType: 'text/html' }), err)).toThrow(
      'auth-required',
    );
    expect(err()).toContain('login required');
  });

  it('flags a non-JSON body even on 200 — HTML where JSON was expected', () => {
    const err = signal<string | null>(null);
    expect(() => guardAuth(res({ contentType: 'text/html' }), err)).toThrow('auth-required');
  });

  it('does not sign out on a 200 with no content-type: the body parse fails and retries', () => {
    const err = signal<string | null>(null);
    const lost = vi.fn();
    expect(() => guardAuth(res({ contentType: null }), err, lost)).not.toThrow();
    expect(lost).not.toHaveBeenCalled();
  });

  it('does NOT sign the user out on the service worker’s offline 504', () => {
    // ngsw answers a failed fetch with a bodiless synthetic 504 (no
    // content-type). Offline is never proof of auth loss; the cycle must retry
    // quietly.
    const err = signal<string | null>(null);
    const lost = vi.fn();
    expect(() => guardAuth(res({ status: 504, contentType: null }), err, lost)).not.toThrow();
    expect(err()).toBeNull();
    expect(lost).not.toHaveBeenCalled();
  });

  it('does NOT sign the user out on an ingress HTML error page', () => {
    // Backend down: traefik serves its own HTML 502/503. Same story as the 504 —
    // a non-ok non-JSON response is a broken server, not a logged-out session.
    for (const status of [502, 503]) {
      const lost = vi.fn();
      expect(() =>
        guardAuth(res({ status, contentType: 'text/html' }), signal<string | null>(null), lost),
      ).not.toThrow();
      expect(lost).not.toHaveBeenCalled();
    }
  });

  it('does NOT flag a JSON error status like 500 — that is a plain retry, not auth', () => {
    const err = signal<string | null>(null);
    expect(() => guardAuth(res({ status: 500 }), err)).not.toThrow();
    expect(err()).toBeNull();
  });
});

describe('AuthState', () => {
  it('starts hopeful and latches once the session is gone', () => {
    const auth = new AuthState();
    expect(auth.lost()).toBe(false);
    auth.lose();
    expect(auth.lost()).toBe(true);
    // Idempotent: every collection's replication reports the same 401, and the
    // shell must not thrash between states because three stores each said so.
    auth.lose();
    expect(auth.lost()).toBe(true);
  });
});

/** The pull must keep going on its own.
 *
 *  `live: true` is not enough: without a pull stream RxDB performs the first
 *  pull and nothing after it, so an open tab silently freezes at whatever the
 *  server held when it loaded. This asserts a second pull happens unprompted. */
const json = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });

const EMPTY_BATCH = { documents: [], checkpoint: { rev: 0 } };

describe('startHttpReplication', () => {
  /** A replication against a server that answers every pull with `respond`. */
  async function harness(
    pollMs: number,
    respond: (init?: RequestInit) => Response = (init) =>
      json(init?.method === 'POST' ? [] : EMPTY_BATCH),
  ) {
    const db = await createRxDatabase({
      name: `poll-spec-${Date.now()}-${Math.random().toString(36).slice(2)}`,
      storage: getRxStorageMemory(),
      // Leadership gates `start()` only when the database is multi-instance;
      // off here so this test measures the heartbeat and not the election.
      multiInstance: false,
    });
    const added = await db.addCollections({
      entries: {
        schema: {
          version: 0,
          primaryKey: 'ulid',
          type: 'object',
          properties: { ulid: { type: 'string', maxLength: 26 }, rev: { type: 'number' } },
          required: ['ulid', 'rev'],
        } as RxJsonSchema<{ ulid: string; rev: number }>,
      },
    });
    const pulls: string[] = [];
    const pushes: string[] = [];
    vi.stubGlobal(
      'fetch',
      vi.fn((url: string, init?: RequestInit) => {
        if (init?.method === 'POST') pushes.push(typeof init.body === 'string' ? init.body : '');
        else pulls.push(String(url));
        return Promise.resolve(respond(init));
      }),
    );
    const syncError = signal<string | null>(null);
    const syncStatus = new SyncStatus();
    const onAuthLost = vi.fn();
    const replication = startHttpReplication({
      collection: added.entries as RxCollection<{ ulid: string; rev: number }>,
      identifier: 'poll-spec-sync',
      path: '/api/sync/entries',
      syncError,
      // The real SyncStatus: a partial stub cast to it fails at runtime, not
      // at compile time, when a method is added.
      syncStatus,
      label: 'wellbeing sync',
      onAuthLost,
      pollMs,
    });
    const entries = added.entries as RxCollection<{ ulid: string; rev: number }>;
    return { db, entries, pulls, pushes, replication, syncError, syncStatus, onAuthLost };
  }

  it('pulls again on its own after the first cycle', async () => {
    const { db, pulls, replication } = await harness(40);
    await replication.awaitInitialReplication();
    expect(pulls).toHaveLength(1);
    await vi.waitFor(() => expect(pulls.length).toBeGreaterThanOrEqual(3), { timeout: 2000 });
    expect(pulls.every((u) => u.startsWith('/api/sync/entries?since='))).toBe(true);
    await replication.cancel();
    await db.close();
  });

  it('waits for the interval rather than spinning', async () => {
    // The other half of the same change: a stream that emitted immediately, or
    // on every tick of something faster than it claims, would fix the freeze by
    // hammering the server instead. One request per interval, no more.
    const { db, pulls, replication } = await harness(10_000);
    await replication.awaitInitialReplication();
    await new Promise((r) => setTimeout(r, 300));
    expect(pulls).toHaveLength(1);
    await replication.cancel();
    await db.close();
  });

  it('asks each pull for what came after the last checkpoint', async () => {
    // One new row per pull: RxDB keeps a checkpoint only from a batch that
    // carried something.
    let rev = 0;
    const { db, pulls, replication } = await harness(40, () => {
      rev += 7;
      return json({ documents: [{ ulid: `r${rev}`, rev, _deleted: false }], checkpoint: { rev } });
    });
    await vi.waitFor(() => expect(pulls.length).toBeGreaterThanOrEqual(3), { timeout: 2000 });
    expect(pulls[0]).toContain('since=0&');
    expect(pulls[2]).toContain('since=14&');
    await replication.cancel();
    await db.close();
  });

  it('pulls at once when the device comes back online', async () => {
    const { db, pulls, replication } = await harness(10_000);
    await replication.awaitInitialReplication();
    window.dispatchEvent(new Event('online'));
    await vi.waitFor(() => expect(pulls).toHaveLength(2), { timeout: 2000 });
    await replication.cancel();
    await db.close();
  });

  it('pushes a local write to the sync path', async () => {
    const { db, entries, pushes, replication } = await harness(10_000);
    await replication.awaitInitialReplication();
    await entries.insert({ ulid: 'local1', rev: 0 });
    await vi.waitFor(() => expect(pushes.join()).toContain('local1'), { timeout: 2000 });
    await replication.cancel();
    await db.close();
  });

  it('treats a batch with no checkpoint as a failed cycle', async () => {
    // Taking it would rewind the pull to 0 and refetch everything, every cycle.
    const { db, replication, syncStatus } = await harness(10_000, () =>
      json({ documents: [{ ulid: 'r1', rev: 1, _deleted: false }], checkpoint: {} }),
    );
    await vi.waitFor(() => expect(syncStatus.health()).toBe('error'), { timeout: 2000 });
    expect(syncStatus.message()).toContain('saved on this device');
    await replication.cancel();
    await db.close();
  });

  it('stops and asks for a login when the session is gone', async () => {
    // Retrying a 401 every few seconds neither recovers nor tells anyone.
    const { db, pulls, replication, syncError, onAuthLost } = await harness(40, () =>
      json({ error: 'not authenticated' }, 401),
    );
    await vi.waitFor(() => expect(onAuthLost).toHaveBeenCalledOnce(), { timeout: 2000 });
    expect(syncError()).toContain('login required');
    expect(replication.isStopped()).toBe(true);
    await new Promise((r) => setTimeout(r, 300));
    expect(pulls).toHaveLength(1);
    await db.close();
  });

  it('keeps going after a server error, which is not a lost session', async () => {
    const { db, replication, syncStatus, onAuthLost } = await harness(10_000, () =>
      json({ error: 'boom' }, 500),
    );
    await vi.waitFor(() => expect(syncStatus.health()).toBe('error'), { timeout: 2000 });
    await new Promise((r) => setTimeout(r, 100));
    expect(onAuthLost).not.toHaveBeenCalled();
    expect(replication.isStopped()).toBe(false);
    await replication.cancel();
    await db.close();
  });
});

/** Pins the rxdb behaviour `SyncedStore.reSync` relies on: `reSync()` on a
 *  replication that never started (a non-leader tab) is dropped, so a row
 *  restored from the Trash would not come back; `start()` re-syncs or starts as
 *  needed, so the store calls that. `autoStart: false` stands in for "waiting
 *  for leadership". */
describe('rxdb: reSync on a replication that never started', () => {
  async function parked() {
    const db = await createRxDatabase({
      name: `parked-spec-${Date.now()}-${Math.random().toString(36).slice(2)}`,
      storage: getRxStorageMemory(),
      multiInstance: false,
    });
    const added = await db.addCollections({
      entries: {
        schema: {
          version: 0,
          primaryKey: 'ulid',
          type: 'object',
          properties: { ulid: { type: 'string', maxLength: 26 }, rev: { type: 'number' } },
          required: ['ulid', 'rev'],
        } as RxJsonSchema<{ ulid: string; rev: number }>,
      },
    });
    const pulls: number[] = [];
    const replication = replicateRxCollection<{ ulid: string; rev: number }, { rev: number }>({
      collection: added.entries as RxCollection<{ ulid: string; rev: number }>,
      replicationIdentifier: 'parked-spec-sync',
      live: true,
      autoStart: false,
      pull: {
        handler: () => {
          pulls.push(Date.now());
          return Promise.resolve({ documents: [], checkpoint: { rev: 0 } });
        },
      },
    });
    return { db, pulls, replication };
  }

  it('drops the reSync silently', async () => {
    const { db, pulls, replication } = await parked();
    replication.reSync();
    await new Promise((r) => setTimeout(r, 200));
    expect(pulls).toHaveLength(0);
    await replication.cancel();
    await db.close();
  });

  it('but honours start(), which is why the store calls that', async () => {
    const { db, pulls, replication } = await parked();
    await replication.start();
    await vi.waitFor(() => expect(pulls.length).toBeGreaterThanOrEqual(1), { timeout: 2000 });
    await replication.cancel();
    await db.close();
  });
});

describe('an entry the server refuses for good', () => {
  interface Doc {
    ulid: string;
    title: string;
    rev: number;
  }
  const schema: RxJsonSchema<Doc> = {
    version: 0,
    primaryKey: 'ulid',
    type: 'object',
    properties: {
      ulid: { type: 'string', maxLength: 26 },
      title: { type: 'string' },
      rev: { type: 'number' },
    },
    required: ['ulid', 'title', 'rev'],
  };
  const TOO_LONG = 'x'.repeat(300);

  /** The server's half of the bargain: a batch with one bad entry is refused whole. */
  function server() {
    const stored: string[] = [];
    let posts = 0;
    const answer = (status: number, body: unknown) =>
      new Response(JSON.stringify(body), {
        status,
        headers: { 'content-type': 'application/json' },
      });
    const fetched = vi.fn((_url: string, init?: RequestInit) => {
      if (init?.method !== 'POST')
        return Promise.resolve(answer(200, { documents: [], checkpoint: { rev: 0 } }));
      posts += 1;
      const rows = JSON.parse(init.body as string) as { newDocumentState: Doc }[];
      if (rows.some((r) => r.newDocumentState.title.length > 255))
        return Promise.resolve(answer(400, { error: '“xxx…”: title over 255 characters' }));
      stored.push(...rows.map((r) => r.newDocumentState.title));
      return Promise.resolve(answer(200, []));
    });
    vi.stubGlobal('fetch', fetched);
    return { stored, posts: () => posts };
  }

  async function client() {
    const db = await createRxDatabase({
      name: `refused-spec-${Math.random()}`,
      storage: getRxStorageMemory(),
      multiInstance: false,
    });
    const { docs } = await db.addCollections({ docs: { schema } });
    const syncError = signal<string | null>(null);
    const syncStatus = TestBed.inject(SyncStatus);
    const collection = docs as RxCollection<Doc>;
    const start = () =>
      startHttpReplication<Doc>({
        collection,
        identifier: 'refused-spec',
        path: '/api/sync/todo',
        syncError,
        syncStatus,
        label: 'todo sync',
        onAuthLost: () => undefined,
      });
    return { db, collection, syncError, syncStatus, start };
  }

  it('stays behind alone: the others get through, and it is named', async () => {
    const { stored, posts } = server();
    const { db, collection, syncError, syncStatus, start } = await client();
    await collection.bulkInsert([
      { ulid: 'a', title: 'Before', rev: 0 },
      { ulid: 'b', title: TOO_LONG, rev: 0 },
      { ulid: 'c', title: 'After', rev: 0 },
    ]);
    const replication = start();
    await replication.awaitInSync();
    expect(stored).toEqual(['Before', 'After']);
    expect(syncError()).toBe(
      '“xxx…”: title over 255 characters. It is only on this device until you fix it.',
    );
    expect(syncStatus.health()).toBe('error');
    expect(syncStatus.message()).toContain('title over 255 characters');

    // It is not sent again and again, and an edit after it does not wait for it.
    const before = posts();
    await collection.insert({ ulid: 'd', title: 'Later', rev: 0 });
    await replication.awaitInSync();
    expect(stored).toEqual(['Before', 'After', 'Later']);
    expect(posts()).toBe(before + 1);
    expect(syncStatus.health()).toBe('error');

    // Shortened, it goes, and nothing is left to say.
    const doc = await collection.findOne('b').exec();
    await doc?.incrementalPatch({ title: 'Shorter' });
    await replication.awaitInSync();
    expect(stored).toContain('Shorter');
    expect(syncError()).toBeNull();
    expect(syncStatus.health()).toBe('synced');
    await db.close();
  });
});
