// The client's side of crates/mcp-apps/src/shell.html. The shell holds the page, speaks the standard with it and asks
// the person; what it sends here has already been agreed to.
import { sendText } from "@/features/composer/send";
import { saveBlob } from "@/features/export/save";
import type { DisplayMode } from "./context";
import { guardFocus } from "./focus";
import { runAction, type AppView, type Consent } from "./view";

declare const __APP_VERSION__: string;

type FromShell =
  | { type: "ready" | "started" | "failed" | "closed" }
  | { type: "clicked"; clicked: boolean }
  | { type: "size"; height: number }
  | { type: "modes"; fullscreen: boolean }
  | { type: "display"; mode: DisplayMode }
  | { type: "link"; url: string }
  | { type: "call"; id: number; tool: string; arguments: unknown; consent: Consent }
  | { type: "read"; id: number; uri: string; consent: Consent }
  | { type: "message"; id: number; text: string }
  | { type: "file"; id: number; name: string; mimeType: string; encoded: boolean; data: string };

export interface ShellEvents {
  onStarted(): void;
  onFailed(): void;
  onClosed(): void;
  onHeight(height: number): void;
  onFullscreen(offered: boolean): void;
  onDisplay(mode: DisplayMode): void;
}

/** Asked by the shell, in the same words as desktop's `transcript.mcp_app` strings. */
const LABELS = {
  allow: "Allow",
  always: "Always allow here",
  deny: "Don't allow",
  runTool: "Let this view run “{tool}” on {server}?",
  openLink: "Open this link?",
  sendMessage: "Send this message from {server} to the chat?",
  saveFile: "Save this file?",
};

const fileBytes = (data: string) => {
  const binary = atob(data);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes;
};

/** Connect one shell frame. Only messages from that frame's own window count. */
export function connectShell(options: { frame: HTMLIFrameElement; chatId: string; partId: string; view: AppView; height: number; context: () => object; events: ShellEvents }) {
  const { frame, chatId, partId, events } = options;
  const post = (message: object) => frame.contentWindow?.postMessage(message, "*");
  const answer = (id: number, work: Promise<unknown>) => void work.then(
    reply => post({ type: "reply", id, reply: reply ?? {} }),
    error => post({ type: "reply", id, error: error instanceof Error ? error.message : String(error) }),
  );
  let clicked: (yes: boolean) => void = () => {};
  const receive = (event: MessageEvent<FromShell>) => {
    if (event.source !== frame.contentWindow) return;
    const message = event.data;
    switch (message?.type) {
      case "ready": return post({ type: "open", ...options.view, context: options.context(), labels: LABELS, version: __APP_VERSION__, height: options.height });
      case "started": return events.onStarted();
      case "failed": return events.onFailed();
      case "closed": return events.onClosed();
      case "clicked": return clicked(message.clicked);
      case "size": return events.onHeight(message.height);
      case "modes": return events.onFullscreen(message.fullscreen);
      case "display": return events.onDisplay(message.mode);
      case "link": return void window.open(message.url, "_blank", "noopener,noreferrer");
      case "call": return answer(message.id, runAction(chatId, partId, { kind: "call", tool: message.tool, arguments: message.arguments }, message.consent));
      case "read": return answer(message.id, runAction(chatId, partId, { kind: "read", uri: message.uri }, message.consent));
      case "message": return answer(message.id, sendText(chatId, message.text));
      case "file": return answer(message.id, (async () => {
        // Always a download, whatever type the page claims.
        saveBlob(message.name, new Blob([message.encoded ? fileBytes(message.data) : message.data], { type: "application/octet-stream" }));
      })());
    }
  };
  window.addEventListener("message", receive);
  const unguard = guardFocus(frame, () => new Promise(resolve => {
    clicked = resolve;
    post({ type: "clicked" });
  }));
  return {
    context: () => post({ type: "context", context: options.context() }),
    close: () => post({ type: "close" }),
    disconnect: () => {
      window.removeEventListener("message", receive);
      unguard();
    },
  };
}
