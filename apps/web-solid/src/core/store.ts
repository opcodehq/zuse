// The one client-side store. The engine owns the data; this is its normalized projection.
import { createStore, reconcile, snapshot } from "solid-js";
import type { Chat, ContextUsage, Device, Harness, Repo, Session, SessionMessageEntry, Space } from "./protocol";
import type { Zapper } from "./zapper-types";

export type ConnectionStatus =
  | { kind: "connecting" }
  | { kind: "connected" }
  | { kind: "reconnecting"; attempt: number; message?: string }
  | { kind: "authRequired"; message?: string }
  | { kind: "pairingRequired"; message?: string }
  | { kind: "accountRequired"; message?: string };

export interface Transcript {
  chatId: string;
  ready: boolean;
  messages: SessionMessageEntry[];
  contextUsage: ContextUsage | null;
  notice: string | null;
  /** The connection epoch of the last reset frame; matches `state.epoch` once this connection's history arrived. */
  syncedEpoch?: number;
}

export interface AppState {
  zappers: Zapper[];
  zappersReady: boolean;
  zappersSupported: boolean | null;
  zappersError: string | null;
  connection: ConnectionStatus;
  /** Bumps on every new connection, so views can drop work from an earlier one. */
  epoch: number;
  localDeviceId: string | null;
  account: Record<string, unknown> | null;
  /** The connection epoch whose account status (or its failure) `account` reflects. */
  accountEpoch: number;
  /** Bumps whenever the transport target changes (another computer, workspace or account link). */
  transportGeneration: number;
  auth: unknown;
  chats: Record<string, Chat>;
  sessions: Record<string, Session>;
  spaces: Record<string, Space>;
  devices: Record<string, Device>;
  repos: Repo[];
  harnesses: Harness[];
  workspaceSynced: boolean;
  transcript: Transcript | null;
  queue: Record<string, unknown[]>;
  /** Set when a connection dropped while a mutation was in flight; cleared when the user dismisses it. */
  uncertainMutation: boolean;
}

export const [state, setState] = createStore<AppState>({
  zappers: [],
  zappersReady: false,
  zappersSupported: null,
  zappersError: null,
  connection: { kind: "connecting" },
  epoch: 0,
  localDeviceId: null,
  account: null,
  accountEpoch: -1,
  transportGeneration: 0,
  auth: null,
  chats: {},
  sessions: {},
  spaces: {},
  devices: {},
  repos: [],
  harnesses: [],
  workspaceSynced: false,
  transcript: null,
  queue: {},
  uncertainMutation: false,
});

const byId = <T,>(rows: T[], key: (row: T) => string) => Object.fromEntries(rows.map((row) => [key(row), row]));

export type ListDomain = "chats" | "sessions" | "spaces" | "devices";

export class ListDesync extends Error {}

export interface ListDeltaFrame<T = Record<string, unknown>> {
  reset?: T[];
  upsert?: T[];
  remove?: string[];
  order?: string[];
  count?: number;
}

function domainKey(domain: ListDomain, row: Record<string, unknown>): string | null {
  const value = domain === "sessions" ? row.chatId : row.id;
  return typeof value === "string" && value.length > 0 ? value : null;
}

export function isResetListFrame(frame: unknown): boolean {
  return (
    Array.isArray(frame) ||
    (!!frame && typeof frame === "object" && Array.isArray((frame as ListDeltaFrame).reset))
  );
}

/** Replace one keyed collection from a full snapshot, keeping unchanged rows referentially stable. */
export function applySnapshot(domain: ListDomain, rows: unknown) {
  const list = Array.isArray(rows) ? rows : [];
  const key = domain === "sessions" ? (row: Session) => row.chatId : (row: { id: string }) => row.id;
  setState(draft => { { const next = byId(list as never[], key as (row: never) => string); if (draft[domain] == null) draft[domain] = next; else reconcile(next)(draft[domain]); } });
}

/**
 * Apply either a legacy full-array snapshot or a keyed delta frame (`{ reset, upsert, remove, order, count }`).
 * Throws `ListDesync` before touching the store if invariants disagree so callers can resubscribe cleanly.
 */
export function applyListUpdate(domain: ListDomain, frame: unknown): void {
  if (Array.isArray(frame)) {
    applySnapshot(domain, frame);
    return;
  }
  if (!frame || typeof frame !== "object") {
    throw new ListDesync("Invalid list frame");
  }
  const delta = frame as ListDeltaFrame;
  if (Array.isArray(delta.reset)) {
    const seen = new Set<string>();
    for (const row of delta.reset) {
      if (!row || typeof row !== "object") throw new ListDesync("Invalid reset list row");
      const id = domainKey(domain, row as Record<string, unknown>);
      if (!id || seen.has(id)) throw new ListDesync("Duplicate or missing list key");
      seen.add(id);
    }
    if (typeof delta.count === "number" && delta.reset.length !== delta.count) {
      throw new ListDesync(`Reset count mismatch: ${delta.reset.length} != ${delta.count}`);
    }
    applySnapshot(domain, delta.reset);
    return;
  }
  if (typeof delta.count !== "number") {
    throw new ListDesync("Missing list count");
  }
  const removed: string[] = [];
  if (delta.remove !== undefined) {
    if (!Array.isArray(delta.remove)) throw new ListDesync("Invalid remove list");
    for (const id of delta.remove) {
      if (typeof id !== "string" || !id) throw new ListDesync("Invalid removed list key");
      removed.push(id);
    }
  }
  const upserts: [string, Record<string, unknown>][] = [];
  if (delta.upsert !== undefined) {
    if (!Array.isArray(delta.upsert)) throw new ListDesync("Invalid upsert list");
    for (const rawRow of delta.upsert) {
      if (!rawRow || typeof rawRow !== "object") throw new ListDesync("Invalid upserted row");
      const row = rawRow as Record<string, unknown>;
      const id = domainKey(domain, row);
      if (!id) throw new ListDesync("Missing upserted row key");
      upserts.push([id, row]);
    }
  }
  const keys = new Set<string>(Object.keys(snapshot(state[domain])));
  for (const id of removed) keys.delete(id);
  for (const [id] of upserts) keys.add(id);
  if (delta.order !== undefined) {
    if (!Array.isArray(delta.order) || delta.order.length !== keys.size) {
      throw new ListDesync("List order length mismatch");
    }
    const orderKeys = new Set<string>();
    for (const id of delta.order) {
      if (typeof id !== "string" || !keys.has(id) || orderKeys.has(id)) {
        throw new ListDesync("List order key mismatch");
      }
      orderKeys.add(id);
    }
  }
  if (keys.size !== delta.count) {
    throw new ListDesync(`List count mismatch: ${keys.size} != ${delta.count}`);
  }
  setState(draft => {
    const map = draft[domain] as Record<string, Record<string, unknown>>;
    for (const id of removed) delete map[id];
    for (const [id, row] of upserts) {
      if (map[id]) reconcile(row)(map[id]);
      else map[id] = row;
    }
  });
}

export const chatList = () => Object.values(state.chats);
export const sessionFor = (chatId: string) => state.sessions[chatId];
