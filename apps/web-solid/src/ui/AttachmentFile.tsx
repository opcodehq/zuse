import { fileIconUrl } from "@/features/workspace/fileIcons";
import { rpc } from "@/core/connection";
import type { JSX } from "@solidjs/web";
import { M } from "@/core/methods";
import { createMemo, createSignal, lazy, Show } from "solid-js";
import { Dialog } from "./primitives";
import { readAttachmentBytes, type AttachmentChunk } from "./attachmentBytes";
import { Icon } from "./Icon";
import { AttachmentDownload } from "./AttachmentDownload";
import { attachmentPreview } from "./attachmentPreviewModel";
import "./attachment-file.css";

const Pdf = lazy(async () => ({ default: (await import("@/features/workspace/files/PdfPreview")).PdfDocumentPreview }));
const Preview = lazy(async () => ({ default: (await import("./AttachmentPreview")).AttachmentPreview }));

export function AttachmentIcon(props: { name: string }) {
  return <img class="attachment-type-icon" src={fileIconUrl(props.name)} alt="" draggable="false" />;
}

export function AttachmentFile(props: { name: string; path?: string; device: string | null; class: string; download?: boolean; card?: boolean; children?: JSX.Element }) {
  const [open, setOpen] = createSignal(false);
  let opener: HTMLButtonElement | undefined;
  const close = () => { setOpen(false); queueMicrotask(() => opener?.focus()); };
  const preview = createMemo(() => attachmentPreview(props.name));
  return <><span class={props.card ? "attachment-file t-attachment-card" : "attachment-file"}>
    <button ref={opener} type="button" class={props.class} title={props.name} aria-label={`Open ${props.name}`} disabled={!props.path || !preview()} onClick={() => setOpen(true)}>
      <Show when={props.children} fallback={<><Icon name="document" size={14} /><span class="truncate">{props.name}</span></>}>{props.children}</Show>
    </button>
    <Show when={props.download !== false}><AttachmentDownload name={props.name} path={props.path} device={props.device} /></Show>
    </span>
    <Show when={open()}>
      <Dialog open onOpenChange={value => { if (!value) close(); }} title={props.name} footer={<><Show when={props.download !== false}><AttachmentDownload name={props.name} path={props.path} device={props.device} /></Show><button type="button" class="btn" onClick={close}>Close</button></>}>
        <Show when={preview()?.kind === "pdf"} fallback={<div class="attachment-preview"><Preview name={props.name} path={props.path!} device={props.device} kind={preview()!.kind} mime={preview()?.mime} /></div>}>
        <div class="attachment-pdf"><Pdf load={cancelled => readAttachmentBytes(
          offset => rpc.call<AttachmentChunk>(M.READ_ATTACHMENT_CHUNK, { path: props.path, offset, targetDeviceId: props.device }), cancelled,
        )} /></div>
        </Show>
      </Dialog>
    </Show>
  </>;
}
