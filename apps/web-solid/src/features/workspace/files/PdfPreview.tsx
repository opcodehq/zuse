import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { Button } from "@/ui/primitives";
import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { Empty, Loading } from "../parts";
import { readErrorText, type Target } from "../store";
import type { WorkspaceFileText } from "../types";
import { type FileChunk, readPdf } from "./pdf";
import pdfWorker from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import type { PDFDocumentLoadingTask, PDFDocumentProxy, RenderTask } from "pdfjs-dist";

export function PdfPreview(props: { target: Target; file: WorkspaceFileText }) {
  const [page, setPage] = createSignal(1);
  const [pages, setPages] = createSignal(0);
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(true);
  const [attempt, retry] = createSignal(0);
  const [canvas, setCanvas] = createSignal<HTMLCanvasElement | null>(null);
  let document: PDFDocumentProxy | undefined;
  let loading: PDFDocumentLoadingTask | undefined;
  let rendering: RenderTask | undefined;
  let generation = 0;
  let disposed = false;
  let renderChain = Promise.resolve();

  onCleanup(() => { disposed = true; generation++; rendering?.cancel(); void loading?.destroy(); });
  createEffect(() => [props.file.path, props.file.contentHash, props.target.chatId, props.target.deviceId, props.file.checkoutId, attempt()] as const, ([path, hash, chatId, targetDeviceId, checkout]) => {
    const current = ++generation;
    let stale = false;
    const cancelled = () => disposed || stale || current !== generation;
    rendering?.cancel();
    void loading?.destroy();
    document = undefined;
    setError(null); setBusy(true); setPages(0); setPage(1);
    void (async () => {
      try {
        const data = await readPdf((offset, expectedCheckoutId, expectedContentHash) => rpc.call<FileChunk>(M.READ_WORKSPACE_FILE_CHUNK, {
          chatId, targetDeviceId, path, offset, expectedCheckoutId, expectedContentHash,
        }), checkout, hash ?? null, cancelled);
        const pdfjs = await import("pdfjs-dist");
        if (cancelled()) return;
        pdfjs.GlobalWorkerOptions.workerSrc = pdfWorker;
        const task = pdfjs.getDocument({ data, useWasm: false });
        loading = task;
        const next = await task.promise;
        if (cancelled()) { await task.destroy(); return; }
        document = next;
        setPages(next.numPages);
      } catch (e) {
        if (!cancelled()) { setError(readErrorText(e, "Couldn't load this PDF.")); setBusy(false); }
      }
    })();
    return () => { stale = true; };
  });

  createEffect(() => [page(), pages(), canvas()] as const, ([index, count, target]) => {
    if (!target) return;
    if (!count) { target.width = 0; target.height = 0; return; }
    if (!document) return;
    const pdf = document;
    const current = generation;
    let stale = false;
    rendering?.cancel();
    setBusy(true);
    // A canvas cannot be reused until its cancelled render has settled.
    renderChain = renderChain.catch(() => {}).then(async () => {
      try {
        const sheet = await pdf.getPage(index);
        if (stale || disposed || current !== generation) return;
        const size = sheet.getViewport({ scale: 1 });
        const scale = Math.min(2, 2000 / Math.max(size.width, size.height));
        const viewport = sheet.getViewport({ scale });
        target.width = Math.ceil(viewport.width);
        target.height = Math.ceil(viewport.height);
        target.setAttribute("aria-label", `PDF page ${index} of ${count}`);
        const task = sheet.render({ canvas: target, viewport });
        rendering = task;
        await task.promise;
        if (!stale && !disposed && current === generation) { setBusy(false); setError(null); }
      } catch (e) {
        if (!stale && !disposed && current === generation) { setBusy(false); setError(readErrorText(e, "Couldn't render this PDF page.")); }
      }
    });
    return () => { stale = true; rendering?.cancel(); };
  });

  return <div class="ws-pdf-preview">
    <div class="ws-pdf-toolbar" aria-label="PDF navigation">
      <Button size="sm" variant="ghost" disabled={page() <= 1 || busy()} onClick={() => setPage(page() - 1)}>Previous</Button>
      <span aria-live="polite">{pages() ? `Page ${page()} of ${pages()}` : "PDF"}</span>
      <Button size="sm" variant="ghost" disabled={page() >= pages() || busy()} onClick={() => setPage(page() + 1)}>Next</Button>
    </div>
    <Show when={error()}>{(message) => <Empty icon="document" title="Couldn't preview PDF" detail={message()}><Button size="sm" onClick={() => retry(attempt() + 1)}>Retry</Button></Empty>}</Show>
    <Show when={busy() && !error()}><Loading label="Loading PDF" shape="page" /></Show>
    <div class="ws-pdf-page" hidden={!!error()}><canvas role="img" ref={el => { setCanvas(el); }} /></div>
  </div>;
}
