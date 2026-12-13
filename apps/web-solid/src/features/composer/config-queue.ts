/** Chat config writes, one at a time per chat. Each write is compared against the config the chat holds, so the next one waits until the previous save has reached the chat. */
export function createConfigQueue(options: {
  /** The chat's saved config as it is now, serialized. */
  snapshot: (chatId: string) => string;
  /** The chat the composer is showing. */
  selected: () => string | undefined;
  /** How long a save may take to reach the chat before the next write gives up. */
  timeoutMs?: number;
  pollMs?: number;
}) {
  const { snapshot, selected, timeoutMs = 5000, pollMs = 50 } = options;
  const tails = new Map<string, Promise<unknown>>();
  const unconfirmed = new Map<string, string>();
  const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  const requireChat = (chatId: string) => {
    if (selected() !== chatId) throw new Error("You switched chats before this change was saved. Choose it again.");
  };
  return function enqueue<T>(chatId: string, write: () => Promise<T>): Promise<T> {
    const run = (tails.get(chatId) ?? Promise.resolve()).then(async () => {
      requireChat(chatId);
      const stale = unconfirmed.get(chatId);
      if (stale !== undefined) {
        unconfirmed.delete(chatId);
        // Sending now would carry the config from before the previous save, which the engine rejects.
        for (let waited = 0; snapshot(chatId) === stale; waited += pollMs) {
          if (waited >= timeoutMs) throw new Error("The previous change hasn't reached this chat yet. Try again.");
          await sleep(pollMs);
        }
        requireChat(chatId);
      }
      const before = snapshot(chatId);
      const result = await write();
      unconfirmed.set(chatId, before);
      return result;
    });
    tails.set(chatId, run.then(() => {}, () => {}));
    return run;
  };
}
