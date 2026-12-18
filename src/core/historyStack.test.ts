// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import { HistoryStack } from './historyStack';

interface DocState {
  value: number;
  label: string;
}

describe('HistoryStack', () => {
  test('supports discrete pushStep, undo, redo, and clears future on new push', () => {
    const stack = new HistoryStack<DocState>(50);
    let state: DocState = { value: 1, label: 'a' };

    stack.pushStep(state);
    state = { value: 2, label: 'b' };
    stack.pushStep(state);
    state = { value: 3, label: 'c' };

    expect(stack.pastLength).toBe(2);
    expect(stack.canUndo).toBe(true);
    expect(stack.canRedo).toBe(false);

    const undone = stack.undo(state);
    expect(undone).toEqual({ value: 2, label: 'b' });
    state = undone!;
    expect(stack.canRedo).toBe(true);

    const redone = stack.redo(state);
    expect(redone).toEqual({ value: 3, label: 'c' });
    state = redone!;

    state = stack.undo(state)!;
    stack.pushStep(state);
    state = { value: 99, label: 'branch' };
    expect(stack.canRedo).toBe(false);
    expect(stack.undo(state)).toEqual({ value: 2, label: 'b' });
  });

  test('merges continuous drag into a single transaction and ignores no-op commits', () => {
    const stack = new HistoryStack<DocState>(50);
    const initial: DocState = { value: 10, label: 'start' };

    stack.beginTransaction(initial);
    // Repeated beginTransaction during drag keeps the initial baseline.
    stack.beginTransaction({ value: 15, label: 'mid' });
    // No-op commit if value returned to initial.
    expect(stack.commitTransaction({ value: 10, label: 'start' })).toBe(false);
    expect(stack.pastLength).toBe(0);

    // Real change commits once.
    stack.beginTransaction(initial);
    expect(stack.commitTransaction({ value: 42, label: 'end' })).toBe(true);
    expect(stack.pastLength).toBe(1);
    expect(stack.undo({ value: 42, label: 'end' })).toEqual({ value: 10, label: 'start' });
  });

  test('enforces max depth of 50 steps by dropping oldest entries', () => {
    const stack = new HistoryStack<DocState>(50);
    let state: DocState = { value: 0, label: '0' };

    for (let i = 1; i <= 60; i += 1) {
      stack.pushStep(state);
      state = { value: i, label: String(i) };
    }

    expect(stack.pastLength).toBe(50);

    let lastPopped: DocState | null = null;
    while (stack.canUndo) {
      lastPopped = stack.undo(state);
      state = lastPopped!;
    }
    expect(lastPopped).toEqual({ value: 10, label: '10' });
  });
});
