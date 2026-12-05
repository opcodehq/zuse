/** Keep the latest sidebar action available for Undo for five seconds. */
export class UndoSlot {
  private value: { expires: number; run: () => void } | null = null;
  remember(now: number, run: () => void) { this.value = { expires: now + 5000, run }; }
  available(now: number) { return this.value !== null && now < this.value.expires; }
  clear() { this.value = null; }
  take(now: number) { const run = this.available(now) ? this.value?.run : undefined; this.clear(); return run; }
}
