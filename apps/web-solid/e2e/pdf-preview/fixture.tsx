import { render } from "@solidjs/web";
import { createSignal, flush, Show } from "solid-js";
import { rpc } from "@/core/connection";
import { FileDownload } from "@/features/workspace/files/FileDownload";
import { PdfPreview } from "@/features/workspace/files/PdfPreview";
import sample from "@repo/crates/ui/testdata/pdf-preview.pdf?url";
import "@/ui/tokens.css";
import "@/ui/primitives.css";
import "@/features/workspace/workspace.css";
const calls: unknown[] = [];
const bytes = new Uint8Array(await (await fetch(sample)).arrayBuffer());
let actual = bytes;
let corrupt = false;
rpc.attach({
  onMessage: null, onClose: null, async open() {}, close() {},
  send(text: string) {
    const { id, method, params } = JSON.parse(text);
    calls.push({ method, ...params });
    const data = corrupt ? new TextEncoder().encode("broken PDF") : params.path === "roadmap.pdf" ? actual : bytes;
    const part = data.slice(params.offset, params.offset + 45 * 1024);
    const nextOffset = params.offset + part.length;
    queueMicrotask(() => this.onMessage?.(JSON.stringify({ id, ok: { checkoutId: "checkout", contentHash: params.path, mimeType: "application/pdf", data: btoa(String.fromCharCode(...part)), nextOffset, size: data.length, done: nextOffset === data.length } })));
  },
});
function Fixture() {
  const [path, setPath] = createSignal("sample.pdf");
  const [visible, setVisible] = createSignal(true);
  Object.assign(window, { pdfFixture: { calls, corrupt: () => { corrupt = true; flush(() => setPath("corrupt.pdf")); }, repair: () => { corrupt = false; }, roadmap: (base64: string) => { actual = Uint8Array.from(atob(base64), c => c.charCodeAt(0)); corrupt = false; flush(() => setPath("roadmap.pdf")); }, close: () => flush(() => setVisible(false)) } });
  return <div style={{ height: "95vh" }}><div class="ws-panel-header"><span class="ws-editor-name">{path()}</span><span class="ws-faint">Cloud computer</span><div class="ws-grow"/><FileDownload target={{ chatId: "chat", deviceId: "remote-owner" }} file={{ checkoutId: "checkout", contentHash: path(), path: path(), size: bytes.length, encoding: "binary", truncated: false }} /></div><Show when={visible()}><PdfPreview target={{ chatId: "chat", deviceId: "remote-owner" }} file={{ checkoutId: "checkout", contentHash: path(), path: path(), size: bytes.length, encoding: "binary", truncated: false }} /></Show></div>;
}
render(() => <Fixture />, document.getElementById("root")!);
