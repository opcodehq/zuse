// Export a whole chat as markdown, JSON, HTML, PDF (brief or detailed), or a zip that holds all of them with the attachments.
import { state } from "@/core/store";
import { highlight, type CodeTokens } from "@/features/transcript/highlight";
import { dismissToast, toast } from "@/ui/primitives";
import { strToU8, zipSync, type Zippable } from "fflate";
import { codeBlocksIn, highlightKey } from "./code-colors";
import { fetchAttachments, fetchOutputs, fetchTranscript } from "./collect";
import { htmlImageUrl, pdfImageUrl } from "./images";
import { markdownHtmlFor } from "./markdown-html";
import { ATTACHMENT_DIR, attachmentsOf, buildExport, exportStem, outputRefs, planFiles, type ExportChat } from "./model";
import { renderHtml } from "./render-html";
import { renderJson } from "./render-json";
import { renderMarkdown } from "./render-md";
import { renderPdf } from "./render-pdf";
import { saveBlob } from "./save";

export type ExportFormat = "markdown" | "json" | "html" | "pdf" | "pdf-detailed" | "zip";

const markdownSources = (chat: ExportChat) =>
  chat.messages.flatMap((message) =>
    message.blocks.flatMap((block) =>
      block.kind === "text" || block.kind === "reasoning" ? [block.markdown] : block.kind === "question" ? block.items.flatMap((item) => (item.answer ? [item.answer] : [])) : [],
    ),
  );

const FORMAT_LABEL: Record<ExportFormat, string> = {
  markdown: "Markdown",
  json: "JSON",
  html: "HTML",
  pdf: "PDF (brief)",
  "pdf-detailed": "PDF (detailed)",
  zip: "Zip",
};

let running = false;

/** Export one chat, wherever it runs. Asks nothing: the result is a download. */
export async function exportChat(chatId: string, format: ExportFormat): Promise<void> {
  if (running) {
    toast("Another export is still running.");
    return;
  }
  running = true;
  const label = FORMAT_LABEL[format];
  const notice = toast(`Exporting chat as ${label}…`, "default", undefined, 600_000);
  try {
    const chat = state.chats[chatId];
    const device = chat?.deviceId ?? null;
    const entries = await fetchTranscript(chatId);
    const outputs = await fetchOutputs(outputRefs(entries), device);
    const doc = buildExport({ id: chatId, title: chat?.title }, entries, outputs);
    const stem = exportStem(doc);

    // HTML and PDF show images; the zip keeps every attachment. Markdown and JSON only name them.
    const all = attachmentsOf(doc);
    const wanted = format === "zip" ? all : format === "html" || format.startsWith("pdf") ? all.filter((item) => item.image) : [];
    const { bytes, failed } = await fetchAttachments(wanted.map((item) => item.path), device);
    // A file that could not be read is not linked, so nothing in the export points at a missing file.
    const files = format === "zip" ? planFiles(wanted.filter((item) => bytes.has(item.path))) : undefined;

    // Images that were read but cannot be drawn, by path. SVG is left out of the PDF on purpose, so it is not one.
    const undrawn = new Map<string, string>();
    const images = async (convert: (bytes: Uint8Array, mime: string) => Promise<string | null>) => {
      const urls = new Map<string, string>();
      for (const item of wanted) {
        const data = bytes.get(item.path);
        const url = item.image && data ? await convert(data, item.mime) : null;
        if (url) urls.set(item.path, url);
        else if (item.image && data && item.mime !== "image/svg+xml") undrawn.set(item.path, item.name);
      }
      return urls;
    };
    const html = async () => {
      const markdown = await markdownHtmlFor(markdownSources(doc));
      return renderHtml(doc, { files, images: await images(htmlImageUrl), markdown: (source) => markdown.get(source) ?? "" });
    };
    // Both PDFs colour the same code, so it is tokenized once.
    let colours: Promise<Map<string, CodeTokens | null>> | undefined;
    const highlights = () =>
      (colours ??= (async () => {
        const map = new Map<string, CodeTokens | null>();
        await Promise.all(codeBlocksIn(markdownSources(doc)).map(async (block) => map.set(highlightKey(block.lang, block.code), await highlight(block.code, block.lang))));
        return map;
      })());
    const pdf = async (detailed: boolean) => await renderPdf(doc, { files, images: await images(pdfImageUrl), detailed, highlights: await highlights() });

    if (format === "markdown") saveBlob(`${stem}.md`, new Blob([renderMarkdown(doc)], { type: "text/markdown" }));
    else if (format === "json") saveBlob(`${stem}.json`, new Blob([renderJson(doc)], { type: "application/json" }));
    else if (format === "html") saveBlob(`${stem}.html`, new Blob([await html()], { type: "text/html" }));
    else if (format === "pdf") saveBlob(`${stem}.pdf`, await pdf(false));
    else if (format === "pdf-detailed") saveBlob(`${stem}-detailed.pdf`, await pdf(true));
    else {
      const archive: Zippable = {
        // The same documents, with the same names, as the single exports: only attachments are handled differently.
        [`${stem}/${stem}.md`]: strToU8(renderMarkdown(doc, files)),
        [`${stem}/${stem}.json`]: strToU8(renderJson(doc, files)),
        [`${stem}/${stem}.html`]: strToU8(await html()),
        [`${stem}/${stem}.pdf`]: new Uint8Array(await (await pdf(false)).arrayBuffer()),
        [`${stem}/${stem}-detailed.pdf`]: new Uint8Array(await (await pdf(true)).arrayBuffer()),
      };
      // Attachments are mostly compressed already; storing them keeps the export quick.
      for (const [path, name] of files ?? []) archive[`${stem}/${ATTACHMENT_DIR}/${name}`] = [bytes.get(path)!, { level: 0 }];
      saveBlob(`${stem}.zip`, new Blob([zipSync(archive) as BlobPart], { type: "application/zip" }));
    }
    const names = (list: readonly string[]) => (list.length > 3 ? `${list.slice(0, 3).join(", ")} and ${list.length - 3} more` : list.join(", "));
    const warnings = [
      failed.length ? `${failed.length} attachment${failed.length === 1 ? "" : "s"} could not be read and ${failed.length === 1 ? "is" : "are"} not in the export (${names(failed.map((path) => all.find((item) => item.path === path)?.name ?? path))}).` : "",
      undrawn.size ? `${undrawn.size} image${undrawn.size === 1 ? " is" : "s are"} corrupt or of a type the browser cannot show, so ${undrawn.size === 1 ? "it has" : "they have"} no preview (${names([...undrawn.values()])}).` : "",
    ].filter(Boolean);
    if (warnings.length) toast(`Chat exported as ${label}, but the export is incomplete. ${warnings.join(" ")}`, "danger", undefined, 30_000);
    else toast(`Chat exported as ${label}.`);
  } catch (error) {
    toast(`Export failed: ${error instanceof Error ? error.message : String(error)}`, "danger");
  } finally {
    dismissToast(notice);
    running = false;
  }
}
