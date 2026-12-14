import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { Button, Spinner } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, Show } from "solid-js";
import { Empty } from "../parts";
import { readErrorText, type Target } from "../store";
import type { WorkspaceFileText } from "../types";
import { type FileChunk, readPdf } from "./pdf";
// Use the compatibility build in both realms, including workers without Uint8Array.toHex.
import pdfWorker from "pdfjs-dist/legacy/build/pdf.worker.min.mjs?url";
import type { PDFDocumentLoadingTask, PDFDocumentProxy, PDFPageProxy, RenderTask } from "pdfjs-dist";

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
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(true);
  const [attempt, retry] = createSignal(0);
  let scroller!: HTMLDivElement;

  createEffect(() => [props.load, attempt()] as const, ([load]) => {
    let stale = false;
    let loading: PDFDocumentLoadingTask | undefined;
    let release: (() => void) | undefined;
    setError(null);
    setBusy(true);
    void (async () => {
      try {
        const data = await load(() => stale);
        const pdfjs = await import("pdfjs-dist/legacy/build/pdf.mjs");
        if (stale) return;
        pdfjs.GlobalWorkerOptions.workerSrc = pdfWorker;
        loading = pdfjs.getDocument({ data, useWasm: false });
        const pdf = await loading.promise;
        if (stale) return;
        const first = await pdf.getPage(1);
        if (stale) return;
        const size = first.getViewport({ scale: 1 });
        release = observePages(scroller, pdf, size.width / size.height, (e) => {
          setError(readErrorText(e, "Couldn't render this PDF page."));
        });
        setBusy(false);
      } catch (e) {
        if (!stale) setError(readErrorText(e, "Couldn't load this PDF."));
      }
    })();
    return () => {
      stale = true;
      release?.();
      void loading?.destroy();
    };
  });

  return <div class="ws-pdf-preview">
    <Show when={error()}>{(message) => <Empty icon="document" title="Couldn't preview PDF" detail={message()}><Button size="sm" onClick={() => retry(attempt() + 1)}>Retry</Button></Empty>}</Show>
    <Show when={busy() && !error()}><Spinner label="Loading PDF" /></Show>
    <div class="ws-pdf-page" ref={scroller} hidden={!!error()} role="region" aria-label="PDF pages" tabindex={0} />
  </div>;
}

// Keep lightweight page slots for scrolling. Only nearby pages own a canvas.
function observePages(root: HTMLElement, pdf: PDFDocumentProxy, ratio: number, fail: (error: unknown) => void) {
  type Entry = { page?: PDFPageProxy; task?: RenderTask };
  const active = new Map<HTMLElement, Entry>();
  async function render(slot: HTMLElement) {
    const entry: Entry = {};
    active.set(slot, entry);
    try {
      const index = Number(slot.dataset.page);
      const page = await pdf.getPage(index);
      if (active.get(slot) !== entry) return;
      entry.page = page;
      const size = page.getViewport({ scale: 1 });
      const viewport = page.getViewport({ scale: Math.min(2, 2000 / Math.max(size.width, size.height)) });
      slot.style.aspectRatio = String(viewport.width / viewport.height);
      const canvas = document.createElement("canvas");
      canvas.width = Math.ceil(viewport.width);
      canvas.height = Math.ceil(viewport.height);
      canvas.setAttribute("role", "img");
      canvas.setAttribute("aria-label", `PDF page ${index} of ${pdf.numPages}`);
      entry.task = page.render({ canvas, viewport });
      await entry.task.promise;
      if (active.get(slot) === entry) slot.append(canvas);
    } catch (e) {
      if (active.get(slot) === entry) fail(e);
    }
  }

  const observer = new IntersectionObserver(entries => {
    for (const { target, isIntersecting } of entries) {
      const slot = target as HTMLElement;
      if (isIntersecting) {
        if (!active.has(slot)) void render(slot);
      } else {
        const entry = active.get(slot);
        entry?.task?.cancel();
        entry?.page?.cleanup();
        active.delete(slot);
        slot.replaceChildren();
      }
    }
  }, { root, rootMargin: "600px 0px" });
  for (let index = 1; index <= pdf.numPages; index++) {
    const slot = document.createElement("div");
    slot.dataset.page = String(index);
    slot.style.aspectRatio = String(ratio);
    root.append(slot);
    observer.observe(slot);
  }
  return () => {
    observer.disconnect();
    for (const entry of active.values()) entry.task?.cancel();
    active.clear();
    root.replaceChildren();
  };
}
