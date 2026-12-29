// An MCP server's view as the engine keeps it (crates/protocol/src/mcp_app.rs). The engine decides what it may do:
// a request names the view's message part, never a server.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import type { Subscription } from "@/core/rpc";
import { state } from "@/core/store";

/** `Snapshot` in crates/mcp-apps. Everything in it but `policy` and `domains` was written by the server. */
export interface AppView {
  server: string;
  title: string;
  domains: { connect: string[]; resource: string[]; frame: string[]; baseUri: string[] };
  border?: boolean;
  [field: string]: unknown;
}

type Frame = { kind: "piece"; text: string; last: boolean } | { kind: "live"; live: boolean };

export type Action = { kind: "call"; tool: string; arguments: unknown } | { kind: "read"; uri: string };
/** `standing`: yes to this tool while the view is open. `given`: yes to exactly this call. */
export type Consent = "none" | "standing" | "given";
export type Reply = { result: unknown } | { approval: { title: string; arguments: unknown; repeat?: boolean } };

export interface Watcher {
  onView(view: AppView): void;
  /** Whether the agent that made the view still runs, so its server answers. */
  onLive(live: boolean): void;
  onEnd(error?: Error): void;
}

const target = (chatId: string, partId: string) => ({ chatId, partId, targetDeviceId: state.chats[chatId]?.deviceId ?? state.localDeviceId ?? "" });

export function watchView(chatId: string, partId: string, watcher: Watcher): Subscription {
  let text = "";
  return rpc.subscribe<Frame>(M.OPEN_MCP_APP, target(chatId, partId), frame => {
    if (frame.kind === "live") return watcher.onLive(frame.live);
    if (frame.kind !== "piece") return;
    text += frame.text;
    if (!frame.last) return;
    const whole = text;
    text = "";
    watcher.onView(JSON.parse(whole) as AppView);
  }, watcher.onEnd);
}

/** Run what the page asked of its server. The first answer may be that the person has to agree. */
export const runAction = (chatId: string, partId: string, action: Action, consent: Consent) =>
  rpc.call<Reply>(M.CALL_MCP_APP, { ...target(chatId, partId), action, consent });

/** Where the trusted page around the view is served. Its headers name what the page inside may reach. */
export function shellUrl(domains: AppView["domains"], base: string, credentialless: boolean) {
  const query = new URLSearchParams();
  const allowed = [...new Set([...domains.connect, ...domains.resource, ...domains.frame])];
  if (allowed.length) query.set("allow", allowed.join(","));
  if (credentialless) query.set("embedder", "credentialless");
  const text = query.toString();
  return `${base}mcp-view.html${text ? `?${text}` : ""}`;
}
