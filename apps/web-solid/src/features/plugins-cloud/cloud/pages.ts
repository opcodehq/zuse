// Moving between the cloud settings pages. The hosted app has a section for each; a computer's own web app keeps them
// as tabs of Settings → Cloud workspaces. A cloud chat's frame asks the page around it, which owns settings.
import { hostedBrowser } from "@/core/auth";
import { navigate } from "@/core/view";
import { inComputerFrame } from "@/features/connection/multi/model";
import { createSignal } from "solid-js";

export type CloudTab = "setup" | "machine" | "environments" | "usage" | "chats" | "outputs";
const [tab, setTab] = createSignal<CloudTab>("setup");
export const cloudTab = tab;
export const selectCloudTab = (value: CloudTab) => { setTab(value); };

export type CloudPage = "machine" | "environments" | "setup";
const MESSAGE = "zuse.cloud.settings";
const PAGES: readonly CloudPage[] = ["machine", "environments", "setup"];
export function openCloudPage(page: CloudPage) {
  if (inComputerFrame()) { parent.postMessage({ type: MESSAGE, page }, location.origin); return; }
  if (hostedBrowser() && page !== "setup") return navigate({ kind: "settings", section: page });
  selectCloudTab(page);
  navigate({ kind: "settings", section: "cloud" });
}
/** Listens for a cloud chat's frame asking to open a settings page. Returns the cleanup. */
export function followFrameRequests(frame: () => HTMLIFrameElement | undefined) {
  const listen = (event: MessageEvent) => {
    const data = event.data as { type?: unknown; page?: unknown } | null;
    if (event.origin !== location.origin || !event.source || event.source !== frame()?.contentWindow || data?.type !== MESSAGE) return;
    const page = PAGES.find(item => item === data.page);
    if (page) openCloudPage(page);
  };
  addEventListener("message", listen);
  return () => removeEventListener("message", listen);
}
