// Profile images come from the engine, never from a third-party origin: the page is cross-origin
// isolated, so the browser blocks an image whose host does not opt in. The engine resolves the image
// through the host's API and sends the bytes over the connection.
import { createEffect, createSignal } from "solid-js";
import { rpc } from "./connection";
import { M } from "./methods";
import { state } from "./store";

export type AvatarAccount = { host: string; login: string };

/** Accounts nobody shows any more keep their image this many entries deep, oldest dropped first. */
export const MAX_IDLE_AVATARS = 64;
/** An account without an image is asked about again after this long: the cause may be temporary. */
export const MISSING_AVATAR_MS = 60_000;

type Entry = { key: string; image: Promise<string | null>; url: string | null; users: number };

const entries = new Map<string, Entry>();

function forget(entry: Entry) {
  if (entries.get(entry.key) === entry) entries.delete(entry.key);
  if (entry.url) URL.revokeObjectURL(entry.url);
  entry.url = null;
}

/** Drops the oldest entries nobody shows, so the images held stay bounded. */
function trim() {
  const idle = [...entries.values()].filter((entry) => entry.users === 0);
  for (const entry of idle.slice(0, Math.max(0, idle.length - MAX_IDLE_AVATARS))) forget(entry);
}

/** Starts, or joins, the lookup for an account. Every acquire needs one release. */
export function acquireAvatar({ host, login }: AvatarAccount): Entry {
  const key = `${host}/${login}`.toLowerCase();
  let entry = entries.get(key);
  if (entry) {
    // Most recently used goes last, so trim drops the least recently used.
    entries.delete(key);
    entries.set(key, entry);
  } else {
    const created: Entry = { key, url: null, users: 0, image: Promise.resolve(null) };
    created.image = rpc
      .call<{ mimeType: string; data: string } | null>(M.RESOLVE_AVATAR, { host, login })
      .then((reply) => {
        if (!reply) {
          setTimeout(() => forget(created), MISSING_AVATAR_MS);
          return null;
        }
        // Dropped while the bytes were on the way: nothing shows them.
        if (entries.get(key) !== created) return null;
        const bytes = Uint8Array.from(atob(reply.data), (c) => c.charCodeAt(0));
        created.url = URL.createObjectURL(new Blob([bytes], { type: reply.mimeType }));
        return created.url;
      })
      .catch(() => {
        // A dropped connection is not an answer: ask again next time.
        forget(created);
        return null;
      });
    entries.set(key, created);
    entry = created;
  }
  entry.users++;
  return entry;
}

export function releaseAvatar(entry: Entry) {
  entry.users = Math.max(0, entry.users - 1);
  if (entry.users === 0) trim();
}

/** Forgets every image. For tests: nothing else needs to empty the cache. */
export function clearAvatars() {
  for (const entry of [...entries.values()]) forget(entry);
}

/** An object URL for the account's image, or null while loading, when the host has none, or while offline. */
export function createAvatar(account: () => AvatarAccount | null) {
  const [src, setSrc] = createSignal<string | null>(null);
  createEffect(
    () => {
      const current = account();
      return [state.connection.kind === "connected", current?.host, current?.login] as const;
    },
    ([live, host, login]) => {
      setSrc(null);
      if (!live || !host || !login) return;
      let stale = false;
      const entry = acquireAvatar({ host, login });
      void entry.image.then((url) => {
        if (!stale) setSrc(url);
      });
      return () => {
        stale = true;
        releaseAvatar(entry);
      };
    },
  );
  return src;
}
