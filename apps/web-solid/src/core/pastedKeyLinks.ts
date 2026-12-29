// A pasted key in a message is a chip: its name, and where its value is (crates/protocol/src/pasted_keys.rs).

/** The client's own id for a key that isn't sent yet, or its file on the computer that runs the chat. */
export type KeyPlace = { id: string } | { path: string };

const LINK = /\[([\w-]+)\]\(zuse-secret:([^)\s]+)\)/g;

/**
 * Only files that Zuse's store writes count. A chip can come from outside, in a pasted message or a link, and shows
 * only its name: with any other path it would send the agent to a file nobody meant to share.
 */
function keyPlace(target: string): KeyPlace | null {
  if (/^[A-Za-z0-9-]{1,64}$/.test(target)) return { id: target };
  let path: string;
  try { path = decodeURIComponent(target); } catch { return null; }
  const windows = /^.:\\/.test(path);
  if (!windows && !path.startsWith("/")) return null;
  const parts = path.split(windows ? /[\\/]/ : "/");
  const stored = /^[0-9a-f]{32}$/i.test(parts.at(-1)!) && parts.at(-2) === "pasted-keys" && !parts.includes("..");
  return stored && !/\p{Cc}/u.test(path) ? { path } : null;
}

/** `text` with each key chip replaced. What only looks like one stays as it is. */
export function replaceKeys(text: string, replace: (name: string, place: KeyPlace, link: string) => string): string {
  return text.replace(LINK, (link, name: string, target: string) => {
    const place = keyPlace(target);
    return place ? replace(name, place, link) : link;
  });
}

export const keyNames = (text: string) => replaceKeys(text, name => name);

/** Whether `text` is one key chip and nothing else. */
export const isKeyLink = (text: string) => replaceKeys(text, () => "") === "" && text !== "";
