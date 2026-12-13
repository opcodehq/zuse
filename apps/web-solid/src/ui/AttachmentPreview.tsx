import { CodeBlock } from "@/features/transcript/Markdown";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { createEffect, createSignal, Match, Show, Switch } from "solid-js";
import { readAttachmentBytes, type AttachmentChunk } from "./attachmentBytes";
import { attachmentText, type AttachmentPreviewKind } from "./attachmentPreviewModel";
import { attachmentMarkdownHtml } from "./markdown";
import { Button, Spinner } from "./primitives";

export function AttachmentPreview(props: { name: string; path: string; device: string | null; kind: AttachmentPreviewKind; mime?: string }) {
  const [text, setText] = createSignal<string | null>(null);
  const [url, setUrl] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [attempt, retry] = createSignal(0);
  const language = () => {
    const ext = props.name.split(".").pop()?.toLowerCase();
    if (!ext || /^(txt|text|log|srt|vtt)$/.test(ext)) return;
    return /^(jsonl|ndjson)$/.test(ext) ? "json" : ext === "htm" ? "html" : ext;
  };
  createEffect(() => [props.path, props.device, props.kind, props.mime, attempt()] as const, ([path, targetDeviceId, kind, mime]) => {
    let stale = false;
    let objectUrl: string | undefined;
    setText(null); setUrl(null); setError(null);
    void (async () => {
      try {
        const limit = kind === "markdown" ? 256 * 1024 : kind === "text" ? 1024 * 1024 : 32 * 1024 * 1024;
        const bytes = await readAttachmentBytes(offset => rpc.call<AttachmentChunk>(M.READ_ATTACHMENT_CHUNK, { path, offset, targetDeviceId }), () => stale, limit);
        if (stale) return;
        if (kind === "text" || kind === "markdown") setText(attachmentText(bytes));
        else {
          objectUrl = URL.createObjectURL(new Blob([bytes as BlobPart], { type: mime }));
          setUrl(objectUrl);
        }
      } catch (e) { if (!stale) setError(e instanceof Error ? e.message : String(e)); }
    })();
    return () => { stale = true; if (objectUrl) URL.revokeObjectURL(objectUrl); };
  });
  const mediaError = () => setError("Your browser could not play this file. Download it to open it in another app.");
  return <div class="attachment-preview-body">
    <Show when={error()}>{message => <div role="alert"><p>{message()}</p><Button size="sm" onClick={() => retry(attempt() + 1)}>Retry</Button></div>}</Show>
    <Switch fallback={<Show when={!error()}><Spinner label="Loading attachment" /></Show>}>
      <Match when={text() !== null && props.kind === "text" && language()}>
        <div class="t-root"><CodeBlock code={text()!} lang={language()} settled /></div>
      </Match>
      <Match when={text() !== null && props.kind === "text"}><pre class="attachment-text">{text()}</pre></Match>
      <Match when={text() !== null && props.kind === "markdown"}>
        <div
          class="md attachment-markdown"
          // eslint-disable-next-line solid/no-innerhtml -- attachmentMarkdownHtml sanitizes the parsed Markdown with DOMPurify.
          innerHTML={attachmentMarkdownHtml(text() ?? "")}
        />
      </Match>
      <Match when={url() && props.kind === "audio"}><audio controls preload="metadata" src={url()!} onError={mediaError} aria-label="Audio preview" /></Match>
      <Match when={url() && props.kind === "video"}><video controls playsinline preload="metadata" src={url()!} onError={mediaError} aria-label="Video preview" /></Match>
    </Switch>
  </div>;
}
