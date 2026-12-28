/** The cloud chat an "Open in Zuse" link names (`open_in_zuse_url` in crates/protocol), and the address without it. */
export function cloudChatLink(href: string): { workspaceId: string | null; address: string } | null {
  const url = new URL(href);
  const id = url.searchParams.get("cloud-chat");
  if (id === null) return null;
  url.searchParams.delete("cloud-chat");
  return { workspaceId: /^[A-Za-z0-9_-]{1,128}$/.test(id) ? id : null, address: url.pathname + url.search + url.hash };
}
