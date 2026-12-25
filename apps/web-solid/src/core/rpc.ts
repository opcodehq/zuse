// Request admission and stream lifetime over one transport. Mirrors crates/rpc framing.
import { M, retryableRead } from "./methods";
import type { Transport } from "./transport";
import { wireRequest } from "./intern-legacy";

interface ServerFrame {
  id: number;
  ok?: unknown;
  err?: string;
  item?: unknown;
  done?: boolean;
}

export class RpcError extends Error {
  /** True when a mutation may have reached the engine before the connection dropped. */
  readonly outcomeUnknown: boolean;
  constructor(message: string, outcomeUnknown = false) {
    super(message);
    this.outcomeUnknown = outcomeUnknown;
  }
}

// The generated list misses many feeds and lookups; these change nothing on the engine, so a dropped
// connection must not report them as actions that may have completed.
const READ_NAME = /^(Watch|Get|List|Search)[A-Z]/;
const EXTRA_READS = new Set([
  "CheckHarnessUpdates", "DrawVisual", "EngineInfo", "EngineReady", "LocalImportStatus", "ObservePrWatch", "OpenVisual",
  "PollAgentLogin", "ReadWorkspaceImage", "ResolveGitAvatars", "SimulatorFrames", "SimulatorScreenshot", "SimulatorState",
  "SyncStatus", "UpdateStatus", "WarmWorkspaceSearch",
]);
export const isRead = (method: string, params: unknown) => retryableRead(method, params) || READ_NAME.test(method) || EXTRA_READS.has(method);

export interface CallOptions {
  timeoutMs?: number;
}

type Pending =
  | { kind: "call"; method: string; params: unknown; resolve: (value: unknown) => void; reject: (error: RpcError) => void; timer?: ReturnType<typeof setTimeout> }
  | { kind: "stream"; method: string; params: unknown; onItem: (value: unknown) => void; onEnd: (error?: RpcError) => void }
  | { kind: "relay"; onAnswer: Answer };
/** One answer to another page's request, and whether it was the last. */
type Answer = (answer: Partial<ServerFrame>, ended: boolean) => void;

export interface Subscription {
  cancel(): void;
}

export class RpcClient {
  private nextId = 1;
  private readonly pending = new Map<number, Pending>();
  private transport: Transport | null = null;
  private profileBinding: string | undefined;
  private held: (() => void)[] | null = null;
  private readonly defaultTimeoutMs: number | undefined;

  constructor(options?: { timeoutMs?: number }) {
    this.defaultTimeoutMs = options?.timeoutMs;
  }

  /** A page that shows its saved lists first is used before it connects: until `release`, requests wait for that. */
  hold() {
    this.held ??= [];
  }
  release() {
    const held = this.held ?? [];
    this.held = null;
    for (const send of held) send();
  }

  /** Attach a freshly opened transport. Earlier work is failed, never replayed. */
  attach(transport: Transport) {
    this.detach("Reconnected");
    this.transport = transport;
    transport.onMessage = (text) => this.receive(text);
  }

  /** Discover the engine generation before sending workspace-bound requests. */
  async bindWorkspaceProfile() {
    const transport = this.transport;
    const prefix = "workspace-runtime-binding:";
    const info = await this.call<{ capabilities?: string[] }>(M.ENGINE_INFO).catch(error => {
      if (error instanceof RpcError && /unknown method|not supported/i.test(error.message)) return null;
      throw error;
    });
    if (this.transport !== transport) return;
    this.profileBinding = info?.capabilities?.find(value => value.startsWith(prefix))?.slice(prefix.length) || undefined;
  }

  /** The connection is gone: reads report a retryable failure, mutations an unknown outcome. */
  /** Returns how many mutations were in flight, whose outcome is now unknown. */
  detach(reason: string): number {
    this.transport = null;
    this.profileBinding = undefined;
    const pending = [...this.pending.values()];
    this.pending.clear();
    let uncertainCount = 0;
    for (const entry of pending) {
      // The page that asked says itself what became of its request.
      if (entry.kind === "relay") continue;
      if (entry.kind === "call" && entry.timer !== undefined) clearTimeout(entry.timer);
      const uncertain = !isRead(entry.method, entry.params);
      if (uncertain) uncertainCount++;
      const error = new RpcError(
        uncertain ? `${reason}. The action may have completed; check before trying again.` : reason,
        uncertain,
      );
      if (entry.kind === "call") entry.reject(error);
      else entry.onEnd(error);
    }
    return uncertainCount;
  }

  get connected() {
    return this.transport !== null;
  }

  call<T = unknown>(method: string, params: unknown = {}, options?: CallOptions): Promise<T> {
    if (this.held && !this.transport) return new Promise<T>((resolve, reject) => this.held!.push(() => this.call<T>(method, params, options).then(resolve, reject)));
    return new Promise<T>((resolve, reject) => {
      const id = this.send(method, params, reject);
      if (id === null) return;
      const timeoutMs = options?.timeoutMs ?? this.defaultTimeoutMs;
      const entry: Extract<Pending, { kind: "call" }> = {
        kind: "call",
        method,
        params,
        resolve: resolve as (value: unknown) => void,
        reject,
      };
      if (timeoutMs !== undefined && timeoutMs > 0 && Number.isFinite(timeoutMs)) {
        entry.timer = setTimeout(() => {
          if (!this.pending.delete(id)) return;
          const uncertain = !isRead(method, params);
          reject(new RpcError(
            uncertain
              ? "Request timed out. The action may have completed; check before trying again."
              : "Request timed out.",
            uncertain,
          ));
        }, timeoutMs);
      }
      this.pending.set(id, entry);
    });
  }

  subscribe<T = unknown>(
    method: string,
    params: unknown,
    onItem: (value: T) => void,
    onEnd: (error?: RpcError) => void = () => {},
  ): Subscription {
    if (this.held && !this.transport) {
      let cancelled = false;
      let started: Subscription | undefined;
      this.held.push(() => { if (!cancelled) started = this.subscribe(method, params, onItem, onEnd); });
      return { cancel() { cancelled = true; started?.cancel(); } };
    }
    const id = this.send(method, params, onEnd);
    if (id === null) return { cancel() {} };
    this.pending.set(id, { kind: "stream", method, params, onItem: onItem as (value: unknown) => void, onEnd });
    return this.cancellation(id);
  }

  /** Carries another page's request over this connection, as that page wrote it. */
  relay(method: string, params: unknown, onAnswer: Answer): Subscription {
    const id = this.send(method, params, error => onAnswer({ err: error.message }, true), true);
    if (id === null) return { cancel() {} };
    this.pending.set(id, { kind: "relay", onAnswer });
    return this.cancellation(id);
  }

  private cancellation(id: number): Subscription {
    return {
      cancel: () => {
        if (!this.pending.delete(id)) return;
        try {
          this.transport?.send(JSON.stringify({ id, cancel: true }));
        } catch {
          // The stream ends with the connection anyway.
        }
      },
    };
  }

  private send(method: string, params: unknown, fail: (error: RpcError) => void, written = false): number | null {
    if (!this.transport) {
      fail(new RpcError("The engine is not connected. This request was not sent."));
      return null;
    }
    const id = this.nextId++;
    try {
      // Renamed Intern methods go out under their old names, which every engine accepts.
      const wire = written ? { method, params } : wireRequest(method, params);
      const bound = this.profileBinding && wire.params && typeof wire.params === "object" && !Array.isArray(wire.params)
        ? { ...wire.params, _zuseProfile: this.profileBinding }
        : wire.params;
      this.transport.send(JSON.stringify({ id, method: wire.method, params: bound }));
    } catch {
      fail(new RpcError("The engine is not connected. This request was not sent."));
      return null;
    }
    return id;
  }

  private receive(text: string) {
    for (const line of text.split("\n")) {
      if (!line.trim()) continue;
      let frame: ServerFrame;
      try {
        frame = JSON.parse(line) as ServerFrame;
      } catch {
        continue;
      }
      const entry = this.pending.get(frame.id);
      if (!entry) continue;
      if (entry.kind === "relay") {
        const ended = frame.err !== undefined || !!frame.done || "ok" in frame;
        if (ended) this.pending.delete(frame.id);
        entry.onAnswer(frame, ended);
        continue;
      }
      if (entry.kind === "call") {
        if (frame.err !== undefined) {
          this.pending.delete(frame.id);
          if (entry.timer !== undefined) clearTimeout(entry.timer);
          entry.reject(new RpcError(frame.err));
        } else if ("ok" in frame) {
          this.pending.delete(frame.id);
          if (entry.timer !== undefined) clearTimeout(entry.timer);
          entry.resolve(frame.ok);
        } else if ("item" in frame) {
          // A stream answered a unary call: its first item is the reply.
          this.pending.delete(frame.id);
          if (entry.timer !== undefined) clearTimeout(entry.timer);
          this.transport?.send(JSON.stringify({ id: frame.id, cancel: true }));
          entry.resolve(frame.item);
        }
        continue;
      }
      if ("item" in frame) entry.onItem(frame.item);
      else if ("ok" in frame) entry.onItem(frame.ok);
      if (frame.err !== undefined || frame.done) {
        this.pending.delete(frame.id);
        entry.onEnd(frame.err !== undefined ? new RpcError(frame.err) : undefined);
      }
    }
  }
}
