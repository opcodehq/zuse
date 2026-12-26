// One item of the account's change feed (crates/engine/src/cloud/events.rs).
export interface Frame { type?: string; live?: boolean; events?: { kind?: string }[]; revokedWorkspaceIds?: string[] }

/** What a frame says: whether the feed works from here on, and what to read again. `again`: this page had a feed
 * before, so a feed that already works may have told changes meanwhile. */
export function readFrame(frame: Frame, again: boolean): { live?: boolean; changed?: ReadonlySet<string> | "all" } {
  switch (frame.type) {
    // Anything may have changed while it was down.
    case "connected": return { live: true, changed: "all" };
    case "revalidate": return frame.live ? { live: true, changed: again ? "all" : undefined } : {};
    case "reset": return { changed: "all" };
    case "events": {
      const kinds = new Set((frame.events ?? []).flatMap(event => event?.kind ?? []));
      if (frame.revokedWorkspaceIds?.length) kinds.add("workspace");
      return { live: true, changed: kinds };
    }
    case "reconnecting": case "disabled": case "closed": case "error": return { live: false };
    default: return {};
  }
}
