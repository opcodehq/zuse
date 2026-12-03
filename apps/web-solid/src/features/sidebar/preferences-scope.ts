// Which engine attachment and account/organization scope the confirmed sidebar preferences belong
// to. Pure, so the ordering rules are testable: every watch subscription and mutation reply carries
// the token it was started under, and only the current token's snapshots are ever accepted. A new
// attachment or an in-place account/organization change mints a new token and drops what was
// confirmed, so a late reply from the old scope can neither restore its policies nor, with its higher
// revision, shut out the new scope's first (low-revision) snapshot.

export type Binding = "same" | "attached" | "switched";

export class PreferencesScope<T extends { revision: number }> {
  token = 0;
  scope: string | null = null;
  confirmed: T | null = null;
  private attachment = -1;
  // Revisions are per attachment and scope, so the first snapshot after a (re)binding always wins.
  private fresh = true;

  /** The connection dropped: nothing confirmed or in flight survives it. The scope is remembered. */
  detach() {
    this.attachment = -1;
    this.token++;
    this.confirmed = null;
    this.fresh = true;
  }

  /**
   * Bind the current attachment and its known scope. `switched` when the account/organization
   * differs from the last bound one (in place or across a reconnect), `attached` for a new
   * attachment of the same scope.
   */
  bind(attachment: number, scope: string): Binding {
    if (attachment === this.attachment && scope === this.scope) return "same";
    const switched = this.scope !== null && this.scope !== scope;
    this.attachment = attachment;
    this.scope = scope;
    this.token++;
    this.confirmed = null;
    this.fresh = true;
    return switched ? "switched" : "attached";
  }

  /** Accept a snapshot started under `token`; returns whether it became the confirmed value. */
  accept(value: T, token: number): boolean {
    if (token !== this.token) return false;
    if (!this.fresh && this.confirmed && value.revision < this.confirmed.revision) return false;
    this.fresh = false;
    this.confirmed = value;
    return true;
  }
}
