import type { OwnedPullRequest } from "./types";

export interface PrSummaryRequest {
  key: string;
  url: string;
  targetDeviceId: string | null;
}

export function summaryTarget(device: string | null | undefined, local: string | null | undefined): string | null {
  // Cloud PRs use the connected engine's GitHub access without waking a computer.
  return device && device !== local && !device.startsWith("cloud:") ? device : null;
}

export function summaryKey(url: string, targetDeviceId?: string | null): string {
  return targetDeviceId ? `${targetDeviceId}\n${url}` : url;
}

export function summaryRequests(
  owned: readonly OwnedPullRequest[],
  discovered: readonly { deviceId: string; changeRequest: { url: string } | null }[],
  chats: Readonly<Record<string, { deviceId: string; archived: boolean }>>,
  local: string | null | undefined,
): PrSummaryRequest[] {
  const requests = new Map<string, PrSummaryRequest>();
  const add = (url: string, device?: string) => {
    const targetDeviceId = summaryTarget(device, local);
    const key = summaryKey(url, targetDeviceId);
    requests.set(key, { key, url, targetDeviceId });
  };
  for (const pr of owned) {
    const chat = chats[pr.chatKey.slice(5)];
    if (pr.workspaceId) add(pr.url);
    else if (chat && !chat.archived) add(pr.url, chat.deviceId);
  }
  for (const status of discovered) {
    if (status.changeRequest) add(status.changeRequest.url, status.deviceId);
  }
  return [...requests.values()].sort((a, b) => a.key.localeCompare(b.key));
}

type Clock = {
  now(): number;
  setTimer(callback: () => void, delay: number): unknown;
  clearTimer(timer: unknown): void;
};
const clock: Clock = {
  now: Date.now,
  setTimer: (callback, delay) => setTimeout(callback, delay),
  clearTimer: timer => clearTimeout(timer as ReturnType<typeof setTimeout>),
};

/** One-shot reads consume no standing RefreshHub slots. Every key gets a turn. */
export function refreshPrSummaries<T>(
  requests: readonly PrSummaryRequest[],
  read: (request: PrSummaryRequest) => Promise<T>,
  publish: (request: PrSummaryRequest, value: T) => void,
  options: { concurrency?: number; interval?: number; timeout?: number; clock?: Clock } = {},
): { cancel(): void } {
  const time = options.clock ?? clock;
  const limit = Math.max(1, options.concurrency ?? 4);
  const interval = options.interval ?? 60_000;
  const timeout = options.timeout ?? 30_000;
  const pending = requests.map(request => ({ request, next: 0, busy: false }));
  let active = 0;
  let cancelled = false;
  let timer: unknown;
  const deadlines = new Map<unknown, () => void>();
  const schedule = () => {
    if (cancelled) return;
    if (timer !== undefined) { time.clearTimer(timer); timer = undefined; }
    const available = pending.filter(entry => !entry.busy).sort((a, b) => a.next - b.next);
    for (const entry of available) {
      if (active >= limit || entry.next > time.now()) break;
      entry.busy = true;
      active++;
      const task = new Promise<T>((resolve, reject) => {
        const deadline = time.setTimer(() => { deadlines.delete(deadline); reject(new Error("PR summary timed out")); }, timeout);
        deadlines.set(deadline, () => reject(new Error("PR summary cancelled")));
        Promise.resolve().then(() => { if (cancelled) throw new Error("PR summary cancelled"); return read(entry.request); }).then(resolve, reject).finally(() => {
          time.clearTimer(deadline); deadlines.delete(deadline);
        });
      });
      task.then(value => { if (!cancelled) publish(entry.request, value); }, () => {}).finally(() => {
        entry.busy = false;
        entry.next = time.now() + interval;
        active--;
        schedule();
      });
    }
    const next = pending.filter(entry => !entry.busy).reduce((min, entry) => Math.min(min, entry.next), Infinity);
    if (active < limit && next < Infinity) timer = time.setTimer(schedule, Math.max(0, next - time.now()));
  };
  schedule();
  return {
    cancel() {
      cancelled = true;
      if (timer !== undefined) time.clearTimer(timer);
      for (const [deadline, reject] of deadlines) { time.clearTimer(deadline); reject(); }
      deadlines.clear();
    },
  };
}
