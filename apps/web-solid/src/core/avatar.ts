// Profile images come from the engine, never from a third-party origin: the page is cross-origin
// isolated, so the browser blocks an image whose host does not opt in. The engine resolves the image
// through the host's API and sends the bytes over the connection.
import { createEffect, createSignal } from "solid-js";
import { rpc } from "./connection";
import { M } from "./methods";
import { state } from "./store";

export type AvatarAccount = { host: string; login: string };

const images = new Map<string, Promise<string | null>>();

function load({ host, login }: AvatarAccount) {
  const key = `${host}/${login}`.toLowerCase();
  let image = images.get(key);
  if (!image) {
    image = rpc
      .call<{ mimeType: string; data: string } | null>(M.RESOLVE_AVATAR, { host, login })
      .then((reply) => {
        if (!reply) return null;
        const bytes = Uint8Array.from(atob(reply.data), (c) => c.charCodeAt(0));
        return URL.createObjectURL(new Blob([bytes], { type: reply.mimeType }));
      })
      .catch(() => {
        // A dropped connection is not an answer: ask again next time.
        images.delete(key);
        return null;
      });
    images.set(key, image);
  }
  return image;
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
      void load({ host, login }).then((url) => {
        if (!stale) setSrc(url);
      });
      return () => {
        stale = true;
      };
    },
  );
  return src;
}
