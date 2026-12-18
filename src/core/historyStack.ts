// Deterministic explicit-transaction undo/redo history stack.
// Zero DOM, zero React, and zero @tauri-apps/* dependencies.
// Aligns with docs/TDD.md section 7.3.5.

import type { ProjectSchema } from './types';

export const DEFAULT_HISTORY_LIMIT = 50;

function cloneSnapshot<T>(snapshot: T): T {
  return structuredClone(snapshot);
}

function areSnapshotsEqual<T>(a: T, b: T): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

export class HistoryStack<T = ProjectSchema> {
  private past: T[] = [];
  private future: T[] = [];
  private pendingBase: T | null = null;
  private readonly maxDepth: number;

  constructor(maxDepth: number = DEFAULT_HISTORY_LIMIT) {
    this.maxDepth = Math.max(1, Math.floor(maxDepth));
  }

  get canUndo(): boolean {
    return this.past.length > 0;
  }

  get canRedo(): boolean {
    return this.future.length > 0;
  }

  get pastLength(): number {
    return this.past.length;
  }

  get futureLength(): number {
    return this.future.length;
  }

  get hasPendingTransaction(): boolean {
    return this.pendingBase !== null;
  }

  private pushToPast(snapshot: T): void {
    this.past.push(snapshot);
    if (this.past.length > this.maxDepth) {
      this.past.splice(0, this.past.length - this.maxDepth);
    }
  }

  /**
   * Records a discrete single-step edit by pushing the state before the edit.
   */
  pushStep(prevSnapshot: T): void {
    this.pendingBase = null;
    this.pushToPast(cloneSnapshot(prevSnapshot));
    this.future = [];
  }

  /**
   * Captures the baseline snapshot before a continuous drag/slider gesture begins.
   * Repeated calls while a transaction is already active preserve the initial baseline.
   */
  beginTransaction(currentSnapshot: T): void {
    if (this.pendingBase !== null) {
      return;
    }
    this.pendingBase = cloneSnapshot(currentSnapshot);
  }

  /**
   * Commits an active transaction if `finalSnapshot` differs from the captured baseline.
   * Returns true when a history entry was actually pushed.
   */
  commitTransaction(finalSnapshot: T): boolean {
    if (this.pendingBase === null) {
      return false;
    }
    const base = this.pendingBase;
    this.pendingBase = null;

    if (areSnapshotsEqual(base, finalSnapshot)) {
      return false;
    }

    this.pushToPast(base);
    this.future = [];
    return true;
  }

  cancelTransaction(): void {
    this.pendingBase = null;
  }

  undo(currentSnapshot: T): T | null {
    this.pendingBase = null;
    const previous = this.past.pop();
    if (previous === undefined) {
      return null;
    }
    this.future.push(cloneSnapshot(currentSnapshot));
    return cloneSnapshot(previous);
  }

  redo(currentSnapshot: T): T | null {
    this.pendingBase = null;
    const next = this.future.pop();
    if (next === undefined) {
      return null;
    }
    this.pushToPast(cloneSnapshot(currentSnapshot));
    return cloneSnapshot(next);
  }

  clear(): void {
    this.past = [];
    this.future = [];
    this.pendingBase = null;
  }
}
