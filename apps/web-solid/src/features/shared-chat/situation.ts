// What the page says about its connection, in one place.
import type { Refusal } from "./watch";

export interface Situation {
  /** To the relay. Null until it first answers. */
  connected: boolean | null;
  /** Whether the computer running the chat is connected. */
  online: boolean;
  /** What is on screen is the chat as it is now. */
  current: boolean;
  /** Otherwise, when it was like that. */
  asOf?: number;
  /** Messages are on screen. */
  shown: boolean;
  /** Why nothing is shown, or not anymore. */
  over?: Refusal | { type: "unsupported" };
}
export interface Note { label: string; live: boolean; heading: string; detail?: string }

const when = (at: number) => new Date(at).toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });

export function note({ connected, online, current, shown, over }: Situation): Note {
  const say = (label: string, heading: string, detail?: string, live = false): Note => ({ label, heading, detail, live });
  switch (over?.type) {
    case "ended": return say("Not shared", "This link doesn't work", "Sharing was stopped, or part of the link is missing. Ask for a new one.");
    case "expired": return say("Ended", "This link has run out", "Ask whoever sent it to extend it. Then this same link works again.");
    case "busy": return say("Busy", "This link is busy", "Many people are watching it today. Try again later.");
    case "unsupported": return say("Can't open", "This browser can't open the chat", "Update your browser, then open the link again.");
    case "signIn": return say("Private", "Sign in to watch this chat", "It's shared with certain people only. Use the email address it was shared with.");
    case "notInvited": return say("Private", "This chat isn't shared with you", `You're signed in as ${over.email}. Ask whoever sent the link to add that address, or use another account.`);
    // The page asks for the name itself.
    case "name": return say("", "");
  }
  if (connected === null) return say("Connecting…", "Opening the chat…");
  if (!connected) return say("Reconnecting…", "Reconnecting…");
  if (current) return say("Live", "Opening the chat…", undefined, true);
  if (online) return say(shown ? "Catching up…" : "Opening…", "Opening the chat…");
  return say("Offline", "The computer running this chat is offline", "The chat shows here when it's back.");
}

/** Said about a chat that isn't shown as it is now, so nobody takes it for that. */
export function away({ connected, online, current, asOf, shown }: Situation): { title: string; subtitle: string } | null {
  if (!shown || !connected || online || current) return null;
  return { title: "This chat's computer is offline", subtitle: asOf ? `Last updated ${when(asOf)}` : "Showing the last copy" };
}

/** An update of the relay, or a moment without network, is over by then. */
const GAP_MS = 8_000;

/** Passes on what is known, but a live chat only stops being live after a gap: a short one ends with the chat
 *  going on where it was, and nobody needs to hear of it. */
export function steady(say: (situation: Situation) => void, gap = GAP_MS) {
  let said: Situation | undefined;
  let latest: Situation;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const tell = () => {
    clearTimeout(timer);
    timer = undefined;
    said = latest;
    say(latest);
  };
  return {
    update(next: Situation) {
      latest = next;
      if (said?.current && !next.current && next.shown && !next.over) timer ??= setTimeout(tell, gap);
      else tell();
    },
    stop: () => clearTimeout(timer),
  };
}
