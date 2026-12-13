import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { Button, Spinner } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, onCleanup, Show } from "solid-js";
import { Empty } from "../parts";
import { readErrorText, type Target } from "../store";
import type { WorkspaceFileText } from "../types";
import { type FileChunk, readPdf } from "./pdf";
// Use the compatibility build in both realms, including workers without Uint8Array.toHex.
import pdfWorker from "pdfjs-dist/legacy/build/pdf.worker.min.mjs?url";
import type { PDFDocumentLoadingTask, PDFDocumentProxy, RenderTask } from "pdfjs-dist";

export function PdfPreview(props: { target: Target; file: WorkspaceFileText }) {
  const load = createMemo(() => {
    const { chatId, deviceId: targetDeviceId } = props.target;
    const { path, checkoutId, contentHash } = props.file;
    return (cancelled: () => boolean) => readPdf((offset, expectedCheckoutId, expectedContentHash) => rpc.call<FileChunk>(M.READ_WORKSPACE_FILE_CHUNK, {
      chatId, targetDeviceId, path, offset, expectedCheckoutId, expectedContentHash,
    }), checkoutId, contentHash ?? null, cancelled);
  });
  return <PdfDocumentPreview load={load()} />;
}

export function PdfDocumentPreview(props: { load: (cancelled: () => boolean) => Promise<Uint8Array> }) {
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
  createEffect(() => [props.load, attempt()] as const, ([load]) => {
    const current = ++generation;
    let stale = false;
    const cancelled = () => disposed || stale || current !== generation;
    rendering?.cancel();
    void loading?.destroy();
    document = undefined;
    setError(null); setBusy(true); setPages(0); setPage(1);
    void (async () => {
      try {
        const data = await load(cancelled);
        const pdfjs = await import("pdfjs-dist/legacy/build/pdf.mjs");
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
    <Show when={busy() && !error()}><Spinner label="Loading PDF" /></Show>
    <div class="ws-pdf-page" hidden={!!error()}><canvas role="img" ref={el => { setCanvas(el); }} /></div>
  </div>;
}
