import { flush } from "solid-js";
// Connection lifecycle: authenticate, open a transport, start the standing watches, reconnect.

// Connection lifecycle: authenticate, open a transport, start the standing watches, reconnect.
import { checkSession, hostedBrowser, unlockFromLink } from "./auth";
import { type ManagedPolicy, setManagedPolicy } from "./managed-policy";
import { M } from "./methods";
import { savedAccount } from "./saved-start";
import { RpcClient, type Subscription } from "./rpc";
import { applyListUpdate, isResetListFrame, ListDesync, setState, state, type ConnectionStatus, type ListDomain } from "./store";
import { OwnerTransport, type Transport } from "./transport";
import type { Intern } from "./intern-types";
import { reconcile } from "solid-js";

export const rpc = new RpcClient();

/** Opens a transport for the current target. Replaced by the paired transport when a pairing is selected. */
export type TransportFactory = () => Transport | Promise<Transport>;
/** Settles the account a hosted connection starts on, so nothing shows the wrong workspace first. */
let settleAccount: (() => Promise<Record<string, unknown> | null>) | null = null;
export function setAccountStart(settle: () => Promise<Record<string, unknown> | null>) { settleAccount = settle; }
let factory: TransportFactory = () => new OwnerTransport();
/** Paired and account transports authenticate themselves; only the owner socket needs the session cookie. */
let ownerSession = true;
export function setTransportFactory(next: TransportFactory, options: { ownerSession?: boolean } = {}) {
  factory = next;
  ownerSession = options.ownerSession ?? true;
  setState(draft => { draft.transportGeneration += 1; });
}

/** Thrown by a transport that cannot connect until the user acts, such as a revoked pairing. */
export class ConnectionBlocked extends Error {
  constructor(readonly status: Exclude<ConnectionStatus, { kind: "connected" | "connecting" | "reconnecting" }>) {
    super(status.message ?? status.kind);
  }
}
let unblock: (() => void) | null = null;
/** Retry now: ends a blocked wait or a reconnect delay. */
export function retryConnection() {
  unblock?.();
}

type Watch = (epoch: number) => Subscription | void;
const watches = new Set<Watch>();
let active: Subscription[] = [];
const ranAt = new WeakMap<Watch, number>();
/** Starts a watch for this connection once, however it was reached. */
function run(watch: Watch, epoch: number) {
  if (ranAt.get(watch) === epoch) return;
  ranAt.set(watch, epoch);
  const sub = watch(epoch);
  if (sub) active.push(sub);
}

/** Register work that runs on every (re)connection; its subscription is cancelled on disconnect. */
export function onConnected(watch: Watch): () => void {
  watches.add(watch);
  if (state.connection.kind === "connected") {
    // Modules register at top level; a module loaded after connecting must finish evaluating before its watch runs.
    const epoch = state.epoch;
    queueMicrotask(() => {
      if (watches.has(watch) && state.connection.kind === "connected" && state.epoch === epoch) run(watch, epoch);
    });
  }
  return () => watches.delete(watch);
}

const delays = [250, 500, 1000, 2000, 4000, 8000];
let started = false;

export async function start() {
  if (started) return;
  started = true;
  const unlocked = await unlockFromLink().catch(() => false);
  if (!unlocked) setState(draft => { draft["connection"] = { kind: "authRequired", message: "This access link is no longer valid." }; });
  void loop();
}

async function loop() {
  // Lists from the last visit are already on screen: their session most likely still stands, so the socket goes first.
  let trusted = savedAccount() !== null && hostedBrowser();
  for (let attempt = 0; ; attempt++) {
    if (ownerSession && !trusted) {
      const session = await checkSession();
      if (session === "hostedUnavailable") {
        setState(draft => { draft.connection = { kind: "reconnecting", attempt, message: "The cloud workspace service is unavailable. Please try again shortly." }; });
        await sleep(5000);
        continue;
      }
      if (session === "signedOut" || session === "noOwnerSessions") {
        rpc.release();
        setState(draft => {
          draft.connection = session === "signedOut"
            ? { kind: "authRequired", message: "This link has expired. Run zuse serve on your computer and paste the link it prints." }
            : { kind: "pairingRequired", message: "Run zuse serve on your computer and paste the link it prints." };
        });
        await sleep(8000);
        continue;
      }
    }
    trusted = false;
    let account: Record<string, unknown> | null = null;
    try {
      const transport = await factory();
      await transport.open();
      const lost = new Promise<string>((resolve) => (transport.onClose = resolve));
      rpc.attach(transport);
      try {
        await Promise.race([
          Promise.all([rpc.bindWorkspaceProfile(), ownerSession && hostedBrowser() ? settleAccount?.().then(value => { account = value; }) : null]),
          lost.then(reason => { throw new Error(reason); }),
        ]);
      } catch (error) {
        transport.close();
        rpc.detach("Could not initialize the engine connection");
        throw error;
      }
      attempt = 0;
      (() => {
        setState(draft => {
          draft.epoch += 1;
          if (account) { draft.account = account; draft.accountEpoch = draft.epoch; }
        });
        setState(draft => { draft["connection"] = { kind: "connected" }; });
      })();
      // Watches receive the committed connection epoch and may read connection state.
      flush();
      active = [];
      for (const watch of [...watches]) run(watch, state.epoch);
      rpc.release();
      const reason = await lost;
      for (const sub of active) sub.cancel();
      active = [];
      const uncertain = rpc.detach(reason);
      (() => {
        if (uncertain > 0) setState(draft => { draft["uncertainMutation"] = true; });
        setState(draft => { draft["connection"] = { kind: "reconnecting", attempt: 0, message: reason }; });
      })();
    } catch (error) {
      if (error instanceof ConnectionBlocked) {
        rpc.release();
        setState(draft => { draft["connection"] = error.status; });
        await new Promise<void>((resolve) => (unblock = resolve));
        unblock = null;
        attempt = -1;
        continue;
      }
      setState(draft => {
        draft["connection"] = {
          kind: "reconnecting",
          attempt,
          message: error instanceof Error ? error.message : "Could not reach the engine",
        };
      });
      await sleep(delays[Math.min(attempt, delays.length - 1)]!);
    }
  }
}

const sleep = (ms: number) =>
  new Promise<void>((resolve) => {
    const timer = setTimeout(done, ms);
    function done() {
      clearTimeout(timer);
      unblock = null;
      resolve();
    }
    unblock = done;
  });

function watchList(method: string, domain: ListDomain, onApplied?: () => void): Subscription {
  let ready = false;
  let sub: Subscription | undefined;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let cancelled = false;
  const restart = () => {
    if (cancelled) return;
    sub?.cancel();
    sub = undefined;
    ready = false;
    clearTimeout(retry);
    retry = setTimeout(() => {
      if (!cancelled && rpc.connected) open();
    }, 250);
  };
  const open = () => {
    ready = false;
    sub = rpc.subscribe(
      method,
      { delta: true },
      (frame) => {
        const reset = isResetListFrame(frame);
        if (!ready && !reset) return restart();
        try {
          applyListUpdate(domain, frame);
          ready = true;
          onApplied?.();
        } catch (error) {
          if (error instanceof ListDesync) return restart();
          throw error;
        }
      },
      (error) => {
        if (error && rpc.connected) restart();
      },
    );
  };
  open();
  return {
    cancel() {
      cancelled = true;
      clearTimeout(retry);
      sub?.cancel();
    },
  };
}

// Standing workspace watches, matching what desktop keeps open.
onConnected(() => watchList(M.WATCH_CHATS, "chats", () => setState(draft => { draft["workspaceSynced"] = true; })));
onConnected(() => watchList(M.WATCH_SESSIONS, "sessions"));
onConnected(() => {
  // The hosted app has no engine of its own to watch: its Interns live in the cloud (features/interns/cloud.ts).
  const hosted = hostedBrowser() && !location.hash.startsWith("#cloud=");
  setState(draft => { draft.internsReady = hosted; draft.internsError = null; });
  if (hosted) return;
  return rpc.subscribe<Intern[]>(M.CONTROL_WATCH_INTERNS, {}, rows => {
    setState(draft => {
      reconcile(rows, "id")(draft.interns);
      draft.internsReady = true;
      draft.internsSupported = true;
      draft.internsError = null;
    });
  }, error => {
    setState(draft => {
      draft.internsReady = true;
      if (error) {
        const unsupported = /capability|unknown method|not supported/i.test(error.message);
        draft.internsSupported = !unsupported;
        if (unsupported) draft.interns = [];
        draft.internsError = unsupported ? null : error.message;
      }
    });
  });
});
onConnected(() => watchList(M.WATCH_SPACES, "spaces"));
onConnected(() => watchList(M.WATCH_DEVICES, "devices"));
onConnected((epoch) => rpc.subscribe(
  M.CLOUD_ACCOUNT_STATUS,
  {},
  (status) => setState(draft => { draft["account"] = status as Record<string, unknown>; draft.accountEpoch = epoch; }),
  // An engine without account status still has a known (accountless) scope.
  (error) => {
    if (error && /unknown method|capability|not supported/i.test(error.message))
      setState(draft => { draft["account"] = null; draft.accountEpoch = epoch; });
  },
));
onConnected(() => rpc.subscribe<ManagedPolicy>(M.MANAGED_POLICY_WATCH, {}, setManagedPolicy, (error) => {
  if (error && /unknown method|capability|not supported/i.test(error.message)) setManagedPolicy(null);
}));
onConnected(() => {
  void rpc.call<{ deviceId: string }>(M.LOCAL_DEVICE).then((value) => setState(draft => { draft["localDeviceId"] = value.deviceId; }), () => {});
  void rpc.call(M.AUTH_STATUS).then((value) => setState(draft => { draft["auth"] = value; }), () => {});
  void refreshRepos();
  void refreshHarnesses();
});

export function refreshRepos() {
  return rpc.call<unknown[]>(M.LIST_REPOS).then((repos) => setState(draft => { draft["repos"] = repos as never; }), () => {});
}
let harnessCalls = 0;
let readsShown = 0;
let writesShown = 0;
export async function callHarnesses(method: string, params?: Record<string, unknown>): Promise<void> {
  const read = method === M.LIST_HARNESSES;
  const call = ++harnessCalls;
  const rows = await rpc.call<unknown[]>(method, params);
  if (!Array.isArray(rows) || (read && call <= readsShown)) return;
  if (!read && call < writesShown) return refreshHarnesses();
  if (!read) writesShown = call;
  readsShown = read ? call : harnessCalls;
  setState(draft => { { const next = rows as never[]; if (draft["harnesses"] == null) draft["harnesses"] = next; else reconcile(next, "id")(draft["harnesses"]); } });
}
export function refreshHarnesses() {
  return callHarnesses(M.LIST_HARNESSES).catch(() => {});
}
