import { TestBed } from '@angular/core/testing';
import { Sheets } from '@xinutec/ui-scaffold';
import { NEVER, Observable, of, throwError } from 'rxjs';
import { describe, expect, it, vi } from 'vitest';

import { Feedback } from '../../shared/feedback';
import { WellbeingEntry } from '../wellbeing/wellbeing-entry';
import { LifeApi } from '../../life-api';
import { AssignedTask, BinDay } from '../../models';
import { ShoppingStore } from '../../sync/shopping-store';
import { TodoDoc, TodoStore } from '../../sync/todo-store';
import { TodoGraph } from '../todo/todo-graph';
import { Today } from './today';

const todo = (ulid: string, over: Record<string, unknown> = {}) => ({
  ulid,
  id: null,
  title: ulid,
  type: 'task',
  status: 'open',
  priority: null,
  notes: null,
  notBefore: null,
  due: null,
  rev: 0,
  ...over,
});

describe('Today', () => {
  function setup(opts: {
    todos?: ReturnType<typeof todo>[];
    state?: Record<string, string>;
    urgency?: Record<string, string>;
    items?: unknown[];
    shopping?: { done: boolean }[];
    bins?: BinDay[];
    tasks?: () => Observable<AssignedTask[]>;
  }) {
    const todos = opts.todos ?? [];
    const api = {
      items: vi.fn(() => of(opts.items ?? [])),
      bins: vi.fn(() => of(opts.bins ?? [])),
      assignedTasks: vi.fn(opts.tasks ?? (() => of([]))),
    };
    const shopping = { items$: of(opts.shopping ?? []) };
    const todoStore = { items$: of(todos), setStatus: vi.fn().mockResolvedValue(undefined) };
    const sheet = { open: vi.fn() };
    const graph = {
      todoItems: () => todos,
      statusOf: vi.fn((t: { ulid: string }) => opts.state?.[t.ulid] ?? 'open'),
      urgencyOf: vi.fn((t: { ulid: string }) => opts.urgency?.[t.ulid] ?? 'none'),
      daysUntil: vi.fn(() => -2),
      // The real chip, over the stubbed urgency and days.
      dueChip(t: TodoDoc) {
        return TodoGraph.prototype.dueChip.call(this as unknown as TodoGraph, t);
      },
    };
    TestBed.configureTestingModule({
      providers: [
        Today,
        { provide: LifeApi, useValue: api },
        { provide: ShoppingStore, useValue: shopping },
        { provide: TodoStore, useValue: todoStore },
        { provide: TodoGraph, useValue: graph },
        { provide: Sheets, useValue: sheet },
        { provide: Feedback, useValue: { undo: vi.fn() } },
      ],
    });
    return { c: TestBed.inject(Today), todoStore, sheet, api };
  }

  it('surfaces overdue and ready to-dos, hiding blocked/waiting/done/plain-open', () => {
    const { c: t } = setup({
      todos: [
        todo('overdue', { due: '2026-01-01' }),
        todo('ready'),
        todo('blocked'),
        todo('waiting'),
        todo('plain'),
        todo('done', { status: 'done' }),
      ],
      state: {
        overdue: 'open',
        ready: 'ready',
        blocked: 'blocked',
        waiting: 'waiting',
        plain: 'open',
        done: 'done',
      },
      urgency: { overdue: 'overdue' },
    });
    const shown = t.attention().map((a) => a.todo.ulid);
    expect(shown).toContain('overdue');
    expect(shown).toContain('ready');
    expect(shown).not.toContain('blocked');
    expect(shown).not.toContain('waiting');
    expect(shown).not.toContain('plain'); // open but not urgent or ready
    expect(shown).not.toContain('done');
    // Overdue sorts above ready.
    expect(shown[0]).toBe('overdue');
  });

  it('lists only expired/soon items, soonest first', () => {
    const { c: t } = setup({
      items: [
        { id: 1, name: 'Old milk', expiry: '2026-01-01' }, // expired
        { id: 2, name: 'Fresh', expiry: '2099-01-01' }, // ok → hidden
      ],
    });
    const names = t.expiring().map((e) => e.item.name);
    expect(names).toEqual(['Old milk']);
  });

  it('counts unbought shopping items', () => {
    const { c: t } = setup({ shopping: [{ done: false }, { done: false }, { done: true }] });
    expect(t.buyCount()).toBe(2);
  });

  it('ticking a row completes the to-do and offers Undo back to open', () => {
    const { c: t, todoStore } = setup({});
    const feedback = TestBed.inject(Feedback) as unknown as { undo: ReturnType<typeof vi.fn> };
    t.complete(todo('a') as never);
    expect(todoStore.setStatus).toHaveBeenCalledWith('a', 'done');
    const undoFn = (feedback.undo.mock.calls[0] as [string, () => void])[1];
    undoFn();
    expect(todoStore.setStatus).toHaveBeenCalledWith('a', 'open');
  });

  it('opens the just-logged check-in, rather than sending you to another screen', () => {
    // Today carries the same strip and opens a sheet for to-dos, so it can open
    // the check-in too.
    const { c, sheet } = setup({});
    c.addDetail('01ABCDEF0000000000000000AB');
    expect(sheet.open).toHaveBeenCalledWith(WellbeingEntry, {
      data: { ulid: '01ABCDEF0000000000000000AB' },
    });
  });

  const task = (id: number, due: string | null = null): AssignedTask => ({
    id,
    subject: `task ${id}`,
    due,
    url: `https://tasks.example/t/${id}`,
  });

  it('shows every assigned task beside the five to-dos, a deadline or "urgent" on each', () => {
    const { c: t } = setup({
      todos: ['a', 'b', 'c', 'd', 'e', 'f'].map((u) => todo(u)),
      state: { a: 'ready', b: 'ready', c: 'ready', d: 'ready', e: 'ready', f: 'ready' },
      tasks: () => of([task(1, '2026-01-01'), task(2)]),
    });
    expect(t.tasks().map((x) => [x.task.id, x.chip.label])).toEqual([
      [1, 'overdue 2d'], // the stubbed graph says -2 days
      [2, 'urgent'],
    ]);
    expect(t.attention()).toHaveLength(5);
  });

  it('drops the tasks it had when they can no longer be loaded, and says so', () => {
    let answer: Observable<AssignedTask[]> = of([task(1)]);
    const { c: t } = setup({ tasks: () => answer });
    expect(t.tasks()).toHaveLength(1);
    expect(t.tasksFailed()).toBe(false);

    answer = throwError(() => new Error('offline'));
    document.dispatchEvent(new Event('visibilitychange')); // back in the app
    expect(t.tasks()).toEqual([]);
    expect(t.tasksFailed()).toBe(true);
    expect(t.loaded()).toBe(true);
  });

  it('holds the to-dos a moment for slow tasks, but never says nothing is pressing', () => {
    vi.useFakeTimers();
    try {
      const { c: busy } = setup({
        todos: [todo('a')],
        state: { a: 'ready' },
        tasks: () => NEVER,
      });
      expect(busy.loaded()).toBe(false);
      vi.advanceTimersByTime(1000);
      expect(busy.loaded()).toBe(true);

      TestBed.resetTestingModule();
      const { c: idle } = setup({ tasks: () => NEVER });
      vi.advanceTimersByTime(1000);
      expect(idle.loaded()).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });
});
