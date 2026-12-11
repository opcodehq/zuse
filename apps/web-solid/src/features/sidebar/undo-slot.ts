/** Hold the latest sidebar action for Undo. Its toast ends the window by clearing the slot. */
export class UndoSlot {
  private run: (() => void) | null = null;
  remember(run: () => void) { this.run = run; }
  available() { return this.run !== null; }
  clear() { this.run = null; }
  take() { const run = this.run; this.clear(); return run; }
}
