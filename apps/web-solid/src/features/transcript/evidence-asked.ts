// Which replies have been asked about, and what followed each one at the time.
// A message sent mid-turn makes a finished reply the first half of a longer turn, so an answer only holds until what follows changes.
export class Asked {
  private readonly at = new Map<string, string>();
  /** Whether to ask now, noting that it was asked. */
  ask(key: string, followedBy: string): boolean {
    if (this.at.get(key) === followedBy) return false;
    this.at.set(key, followedBy);
    return true;
  }
  /** Whether an answer to that question still counts. */
  current(key: string, followedBy: string): boolean {
    return this.at.get(key) === followedBy;
  }
  /** The question got no answer, so it can be asked again. */
  forget(key: string, followedBy: string): void {
    if (this.current(key, followedBy)) this.at.delete(key);
  }
}
