// A cloud chat's frame works over the connection of the page around it: no sign-in check, socket or account read of its
// own. Only text crosses between the two, so each side's stores hold their own objects.
//
// The page serves the chat on screen. One that left it keeps its connection for a moment, for a quick look elsewhere,
// and then waits to be shown again: a chat nobody looks at must not keep its computer awake.
import { hostedBrowser } from "@/core/auth";
import { rpc } from "@/core/connection";
import type { Subscription } from "@/core/rpc";
import { state } from "@/core/store";
import type { Transport } from "@/core/transport";
import { createEffect, createRoot } from "solid-js";
import { frameId, inComputerFrame } from "./multi/model";

interface PageConnection { send(text: string): void; close(): void }
export interface PageLink {
  hosted: boolean;
  /** Resolves once the page is connected and shows this frame. */
  connect(frame: string, receive: (text: string) => void, lost: (reason: string) => void): Promise<PageConnection>;
  /** The conversation as the server saved it, asked for when the frame was opened. */
  saved(frame: string): Promise<string | null>;
}
declare global { interface Window { __zusePageLink?: PageLink } }

const LEFT_MS = 30_000;
const live = new Map<string, (reason: string | null) => void>();
const waiting = new Map<string, () => void>();
const conversations = new Map<string, Promise<string | null>>();
let shown: string | null = null;
let leaving: ReturnType<typeof setTimeout> | undefined;

function admit() {
  if (!shown || state.connection.kind !== "connected") return;
  const go = waiting.get(shown);
  waiting.delete(shown);
  go?.();
}
/** The frame on screen, or null when another page is. */
export function showFrame(frame: string | null) {
  if (frame === shown) return;
  const left = shown;
  shown = frame;
  clearTimeout(leaving);
  for (const [id, drop] of [...live]) if (id !== frame && id !== left) drop("Not on screen");
  if (left) leaving = setTimeout(() => live.get(left)?.("Not on screen"), LEFT_MS);
  admit();
}
/** Reads what a frame shows first while its page still loads. */
export function openFrame(frame: string, saved: () => Promise<unknown>) {
  conversations.set(frame, saved().then(value => JSON.stringify(value), () => null));
}
export function closeFrame(frame: string) {
  live.get(frame)?.(null);
  waiting.delete(frame);
  conversations.delete(frame);
}

/** Lets this page's frames work over its connection. */
export function servePageLink() {
  if (window.__zusePageLink || inComputerFrame()) return;
  createRoot(() => {
    createEffect(() => state.connection.kind === "connected", connected => {
      if (connected) admit();
      else for (const drop of [...live.values()]) drop("Connection closed");
    });
  });
  window.__zusePageLink = {
    get hosted() { return hostedBrowser(); },
    saved: frame => conversations.get(frame) ?? Promise.resolve(null),
    async connect(frame, receive, lost) {
      live.get(frame)?.(null);
      if (frame !== shown || state.connection.kind !== "connected") await new Promise<void>(resolve => waiting.set(frame, resolve));
      const requests = new Map<number, Subscription>();
      const drop = (reason: string | null) => {
        if (live.get(frame) !== drop) return;
        live.delete(frame);
        for (const request of requests.values()) request.cancel();
        requests.clear();
        if (reason !== null) lost(reason);
      };
      live.set(frame, drop);
      return {
        send(text) {
          if (live.get(frame) !== drop) throw new Error("The engine is not connected");
          const { id, method, params, cancel } = JSON.parse(text) as { id: number; method: string; params: unknown; cancel?: boolean };
          if (cancel) { requests.get(id)?.cancel(); requests.delete(id); return; }
          requests.set(id, rpc.relay(method, params, (answer, ended) => {
            if (ended) requests.delete(id);
            receive(JSON.stringify({ ...answer, id }));
          }));
        },
        close: () => drop(null),
      };
    },
  };
}

/** The page around this frame, when it carries the frame's requests. */
export function pageLink(): PageLink | null {
  if (!inComputerFrame()) return null;
  try { return window.parent.__zusePageLink ?? null; } catch { return null; }
}
export class PageTransport implements Transport {
  onMessage: ((text: string) => void) | null = null;
  onClose: ((reason: string) => void) | null = null;
  private connection: PageConnection | null = null;
  constructor(private readonly link: PageLink) {}
  async open() {
    this.connection = await this.link.connect(frameId()!, text => this.onMessage?.(text), reason => { this.connection = null; this.onClose?.(reason); });
  }
  send(text: string) {
    if (!this.connection) throw new Error("The engine is not connected");
    this.connection.send(text);
  }
  close() {
    this.connection?.close();
    this.connection = null;
  }
}
