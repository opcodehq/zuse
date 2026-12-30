// What people read about Zuse Relay. Says the same as crates/protocol/src/presentation/phone_relay.rs.

/** `RelayAccessStatus`, as far as it is shown. */
export interface Relay {
  running?: boolean;
  origin?: string | null;
  sessions?: number;
  /** Zuse's relay. Missing from a Zuse that doesn't know it yet. */
  account?: boolean;
  connected?: boolean;
  idle?: boolean;
  problem?: string | null;
  pausedUntil?: number | null;
}
export type Offer = "switch" | "signIn" | "comingSoon";

export function relayOffer(relay: Relay): Offer {
  if (relay.account === undefined) return "comingSoon";
  if (relay.problem === "signedOut") return "signIn";
  return relay.problem === "unavailable" && !relay.running ? "comingSoon" : "switch";
}

/** Whether a new device could use it. */
export const relayReachable = (relay: Relay | null) =>
  relay?.running === true && !!relay.origin && !relay.problem && !relay.pausedUntil;

const PROBLEMS: Record<string, string> = {
  signedOut: "Sign in to Zuse to use it again.",
  unavailable: "On · not available right now",
  rejected: "The relay didn't accept this computer.",
  outdated: "This relay runs an older Zuse. Update it to connect.",
  full: "On · the relay is busy, trying again…",
};

export function relayText(relay: Relay, resumes: (at: number) => string): string {
  if (!relay.running || relay.account === undefined) {
    if (relay.problem === "signedOut") return "Sign in to Zuse to reach it from any network.";
    if (relay.problem === "unreachable") return "Zuse can't be reached right now.";
    return "Reach it from any network without setting anything up.";
  }
  if (relay.pausedUntil) return `Today's traffic is used up. Works again at ${resumes(relay.pausedUntil)}. Wi-Fi and Tailscale still work.`;
  if (relay.problem) return PROBLEMS[relay.problem] ?? "On · reconnecting…";
  if (relay.connected) {
    const count = relay.sessions ?? 0;
    if (count === 0) return "On · works from any network";
    return count === 1 ? "On · 1 connection from another network" : `On · ${count} connections from other networks`;
  }
  return relay.idle ? "On · connect a device to use it" : "Connecting…";
}
