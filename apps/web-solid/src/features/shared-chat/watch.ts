// Keeps a shared chat on screen up to date: one socket, reconnected, that continues where the last one stopped.
import { joiner, opener, follows, type Frame, type Place } from "./open";

const PROTOCOL = "zuse.shared-chat.v1";
const DELAYS = [500, 1000, 2000, 5000, 10_000, 30_000];
/** A connection that lasted this long worked: the next one doesn't wait. */
const SETTLED_MS = 30_000;
/** Without a word for this long, the connection is gone. The relay repeats its state every `PING` in
 * crates/cloud/src/shared_chats/sockets.rs. */
const SILENCE_MS = 75_000;

/** What the frames so far are worth: `ToViewer::State` in crates/protocol/src/shared_chats.rs. */
export interface Worth { online: boolean; current: boolean; asOf?: number }

/** Why the relay lets nobody in: the rest of `ToViewer` there. The page has to do something first, or can't. */
export type Refusal = { type: "name" | "signIn" | "expired" | "ended" | "busy" } | { type: "notInvited"; email: string };
const REFUSALS = ["name", "signIn", "notInvited", "expired", "ended", "busy"];

export interface Watcher {
  /** Applies a frame. Throwing asks for the whole chat again. */
  frame(frame: Frame): void;
  state(state: Worth): void;
  /** The connection to the relay itself. */
  connected(connected: boolean): void;
  /** Nothing more comes. Watching starts over with a new `watch`. */
  refused(why: Refusal): void;
}

/** `name` is what the viewer wants to be called, if they said so. */
export async function watch(origin: string, share: string, secret: string, name: string | null, on: Watcher): Promise<() => void> {
  const { token, open } = await opener(share, secret);
  let at: Place | null = null;
  let attempt = 0;
  let stopped = false;
  /** When the relay last said anything. It does so more often than SILENCE_MS. */
  let heard = Date.now();
  let socket: WebSocket | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const watchdog = setInterval(() => { if (socket?.readyState === WebSocket.OPEN) check(); }, SILENCE_MS / 5);
  const stop = () => {
    stopped = true;
    clearTimeout(timer);
    clearInterval(watchdog);
    socket?.close();
    document.removeEventListener("visibilitychange", check);
    window.removeEventListener("online", again);
  };

  const connect = () => {
    if (stopped) return;
    clearTimeout(timer);
    const opened = Date.now();
    const current = new WebSocket(`${origin.replace(/^http/, "ws")}/v1/shared-chats/${share}/watch`, PROTOCOL);
    socket = current;
    current.binaryType = "arraybuffer";
    let queue = Promise.resolve();
    const join = joiner();
    /** What is on screen can't be continued: forget the place and get the whole chat. */
    const restart = (error: unknown) => {
      if (socket !== current) return;
      console.warn("Shared chat restarted", error);
      at = null;
      current.close();
    };
    current.onopen = () => {
      heard = Date.now();
      current.send(JSON.stringify({ token, ...(name ? { name } : {}), ...(at ? { have: { stream: at.stream, seq: Number(at.seq) } } : {}) }));
    };
    current.onmessage = (event: MessageEvent<string | ArrayBuffer>) => {
      heard = Date.now();
      const data = typeof event.data === "string" ? event.data : join(event.data);
      if (data === null) return;
      // In order, though opening a frame takes a moment.
      queue = queue.then(async () => {
        if (socket !== current || stopped) return;
        if (typeof data === "string") {
          const message = JSON.parse(data) as { type: string; email?: string } & Partial<Worth>;
          if (message.type === "state") {
            // Said before the connection was lost.
            if (current.readyState !== WebSocket.OPEN) return;
            on.connected(true);
            on.state({ online: message.online === true, current: message.current === true, asOf: message.asOf });
          } else if (REFUSALS.includes(message.type)) { stop(); on.refused(message as Refusal); }
          return;
        }
        const frame = await open(data);
        if (socket !== current || stopped) return;
        if (!follows(at, frame)) throw new Error("A change was missed");
        on.frame(frame);
        at = { stream: frame.stream, seq: frame.seq };
      }).catch(restart);
    };
    current.onclose = () => {
      if (socket !== current || stopped) return;
      on.connected(false);
      if (Date.now() - opened > SETTLED_MS) attempt = 0;
      timer = setTimeout(connect, DELAYS[Math.min(attempt++, DELAYS.length - 1)]);
    };
  };
  // Back from sleep or a lost network: don't wait out the delay. The browser may not know that the old
  // connection is gone, and a new one only brings what was missed.
  const again = () => {
    if (stopped) return;
    const old = socket;
    socket = null;
    old?.close();
    on.connected(false);
    attempt = 0;
    connect();
  };
  const check = () => {
    const silent = socket?.readyState === WebSocket.OPEN && Date.now() - heard > SILENCE_MS;
    if (document.visibilityState === "visible" && (silent || socket?.readyState === WebSocket.CLOSED)) again();
  };
  document.addEventListener("visibilitychange", check);
  window.addEventListener("online", again);
  connect();
  return stop;
}
