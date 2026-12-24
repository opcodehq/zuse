// A stream that stays open for as long as its viewer wants it, whatever ends it in between.
import type { RpcClient, RpcError, Subscription } from "./rpc";

const FIRST_RETRY = 250;
const LAST_RETRY = 30_000;
/** A stream that ends sooner than this never settled, so the backoff continues. */
const SETTLED = 10_000;

const systemClock = {
  now: () => Date.now(),
  setTimer: (callback: () => void, delay: number): unknown => setTimeout(callback, delay),
  clearTimer: (timer: unknown) => clearTimeout(timer as ReturnType<typeof setTimeout>),
};

/**
 * Subscribe and reopen whenever the stream ends, with or without an error, until cancelled. Waits grow from a
 * quarter of a second to 30 seconds. While disconnected it stops: callers subscribe again per connection.
 */
export function keepSubscribed<T>(
  client: Pick<RpcClient, "connected" | "subscribe">,
  method: string,
  params: unknown,
  onItem: (value: T) => void,
  onError?: (error: RpcError) => void,
  clock = systemClock,
): Subscription {
  let sub: Subscription | undefined;
  let retry: unknown;
  let cancelled = false;
  let attempts = 0;
  const open = () => {
    const opened = clock.now();
    sub = client.subscribe<T>(method, params, onItem, (error) => {
      if (cancelled) return;
      if (error) onError?.(error);
      if (!client.connected) return;
      if (clock.now() - opened >= SETTLED) attempts = 0;
      retry = clock.setTimer(open, Math.min(FIRST_RETRY * 2 ** attempts++, LAST_RETRY));
    });
  };
  open();
  return {
    cancel() {
      cancelled = true;
      clock.clearTimer(retry);
      sub?.cancel();
    },
  };
}
