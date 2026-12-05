/** Canonical repository location, shared by cloud catalogs and checkout remotes. */
export function repositoryKey(spelling: string | null | undefined): string | null {
  if (!spelling) return null;
  let text = spelling.trim().toLowerCase();
  const scheme = /^(https?|ssh|git):\/\//.test(text);
  text = text.replace(/^(https?|ssh|git):\/\//, "").replace(/^[^/@]+@/, "");
  const colon = text.indexOf(":"), slash = text.indexOf("/");
  const split = !scheme && colon >= 0 && (slash < 0 || colon < slash) ? colon : slash;
  if (split < 0) return null;
  const host = text.slice(0, split).split(":")[0];
  const path = text.slice(split + 1).replace(/\/+$/, "").replace(/\.git$/, "").split("/").filter(Boolean);
  return host?.includes(".") && path.length >= 2 ? `${host}/${path.join("/")}` : null;
}
