// Signing in happens in the app, so the page behind a link leaves its address here and is opened again afterwards.
const KEY = "zuse.sharedChat.return";

/** Goes to the app to sign in, as someone else when `again` is set. */
export async function leaveToSignIn(again: boolean) {
  sessionStorage.setItem(KEY, location.pathname + location.hash);
  if (again) await fetch("/api/session", { method: "DELETE", credentials: "same-origin" });
  location.assign("/app/");
}

/** The link this tab came from, if it came to sign in. */
export function sharedChatWaits(): boolean {
  return !!sessionStorage.getItem(KEY)?.startsWith("/j/");
}
export function returnToSharedChat() {
  const address = sessionStorage.getItem(KEY);
  sessionStorage.removeItem(KEY);
  if (address?.startsWith("/j/")) location.replace(address);
}
