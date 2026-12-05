import { render } from "@solidjs/web";
import { Files } from "@/features/workspace/files/Files";
import { loadDirectory, readFile } from "@/features/workspace/files/model";
import { rpc } from "@/core/connection";
import { setView } from "@/core/view";
import "@/ui/primitives.css";
import { setState } from "@/core/store";
import sample from "@repo/crates/ui/testdata/pdf-preview.pdf?url";
import "@/ui/tokens.css";
import "@/features/workspace/workspace.css";
const pdf = new Uint8Array(await (await fetch(sample)).arrayBuffer());
const binary = new Uint8Array([0, 255, 1, 128, 2, 3]);
let report = pdf;
const text = new TextEncoder().encode("# Workspace report\n\nDownload files from your cloud computer to this computer.\n\n- Original file bytes are preserved.\n- Text, PDF, images and binary files use the same download action.\n- Files stay on the cloud computer.\n");
const fileBytes = (path: string) => path === "workspace-report.pdf" ? report : path === "assets.bin" ? binary : path === "empty.txt" ? new Uint8Array() : text;
const calls: unknown[] = [];
let delay = false;
let failed = false;
let pending: (() => void) | undefined;
rpc.attach({
  onMessage: null, onClose: null, async open() {}, close() {},
  send(frame: string) {
    const { id, method, params } = JSON.parse(frame);
    if (!id) return;
    calls.push({ method, ...params });
    const bytes = fileBytes(params.path);
    let ok: unknown;
    if (method === "ListWorkspaceDirectory") ok = { checkoutId: "checkout", directory: "", entries: ["workspace-report.pdf", "notes.md", "assets.bin", "empty.txt"].map(path => ({ path, name: path, kind: "file", size: fileBytes(path).length, ignored: false })), truncated: false };
    else if (method === "ReadWorkspaceFile") ok = { checkoutId: "checkout", path: params.path, contentHash: params.path, size: bytes.length, text: params.path.endsWith(".md") || params.path.endsWith(".txt") ? new TextDecoder().decode(bytes) : null, encoding: params.path.endsWith(".md") || params.path.endsWith(".txt") ? "utf8" : "binary", readOnlyReason: params.path.endsWith(".pdf") || params.path.endsWith(".bin") ? "binary" : null, truncated: false };
    else if (method === "ReadWorkspaceFileChunk") {
      const part = bytes.slice(params.offset, params.offset + 45 * 1024);
      ok = { checkoutId: "checkout", contentHash: params.path, name: params.path, mimeType: params.path.endsWith(".pdf") ? "application/pdf" : "application/octet-stream", data: btoa(String.fromCharCode(...part)), size: bytes.length, nextOffset: params.offset + part.length, done: params.offset + part.length === bytes.length };
    } else throw new Error(`Unexpected call ${method}`);
    const reply = () => this.onMessage?.(JSON.stringify(failed && method === "ReadWorkspaceFileChunk" ? { id, err: "Computer unavailable. Try again." } : { id, ok }));
    if (delay && method === "ReadWorkspaceFileChunk") pending = reply;
    else queueMicrotask(reply);
  },
});
setState(draft => { Object.assign(draft.chats, { chat: { id: "chat", deviceId: "remote-owner" } }); });
setView(draft => { draft.preferences.rightPanelWidth = 1400; });
loadDirectory("chat", "");
readFile("chat", "workspace-report.pdf");
Object.assign(window, { fileFixture: {
  calls,
  open: (path: string) => readFile("chat", path),
  delay: () => { delay = true; },
  release: () => { delay = false; pending?.(); pending = undefined; },
  fail: (value: boolean) => { failed = value; },
  report: (base64: string) => { report = Uint8Array.from(atob(base64), c => c.charCodeAt(0)); readFile("chat", "workspace-report.pdf"); },
} });
const target = { chatId: "chat", deviceId: "remote-owner", targetDeviceId: "remote-owner", cwd: "/workspace/project", archived: false, space: null, git: false, local: false, branch: "zuse/file-review", repoPath: null };
render(() => <div class="ws-surface" style={{ height: "100vh", display: "flex", "flex-direction": "column" }}>
  <div class="ws-panel-header" style={{ height: "52px", "padding-inline": "20px" }}><strong>Workspace files</strong><div class="ws-grow"/><span class="ws-faint">Cloud computer · project</span></div>
  <Files target={target}/>
</div>, document.getElementById("root")!);
