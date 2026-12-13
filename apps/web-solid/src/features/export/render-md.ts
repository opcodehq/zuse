// Markdown export. Reasoning and tool output sit in <details>, which most viewers fold; a run of two or more steps is
// one outer fold around the inner ones. Attachments are file names, or links into the zip's attachments folder.
import { fileLink, formatWhen, groupSteps, roleLabel, stepsSummary, type ExportAttachment, type ExportBlock, type ExportChat } from "./model";

const longestBacktickRun = (text: string) => {
  let longest = 0;
  for (const run of text.match(/`+/g) ?? []) if (run.length > longest) longest = run.length;
  return longest;
};

/** A fenced block that its own content cannot close. */
export function fenced(text: string, lang = "text") {
  const fence = "`".repeat(Math.max(3, longestBacktickRun(text) + 1));
  return `${fence}${lang}\n${text}\n${fence}`;
}

const escapeLabel = (text: string) => text.replace(/[[\]\\]/g, "\\$&");

const quote = (text: string) => text.split("\n").map((line) => (line ? `> ${line}` : ">")).join("\n");

const escapeHtml = (text: string) => text.replace(/[&<>]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;" })[c]!);

/** A folded section. The blank lines let a viewer read the body as markdown, not as part of the HTML. */
const folded = (summary: string, body: string) => `<details>\n<summary>${summary}</summary>\n\n${body}\n\n</details>`;

/**
 * A user's text is what they typed, so each line break in it stays a line break. Markdown would join the lines of a
 * paragraph; two spaces at a line end keep them apart. Code blocks are left as they are.
 */
export function hardBreaks(text: string): string {
  const lines = text.split("\n");
  let fence: { char: string; size: number } | null = null;
  return lines
    .map((line, i) => {
      // A fence inside a blockquote is a fence still; its lines start with the quote marks.
      const body = line.replace(/^(?: {0,3}> ?)+/, "");
      const edge = /^ {0,3}(`{3,}|~{3,})/.exec(body)?.[1];
      if (fence) {
        const closing = edge && edge[0] === fence.char && edge.length >= fence.size && new RegExp(`^ {0,3}\\${fence.char}+\\s*$`).test(body);
        if (closing) fence = null;
        return line;
      }
      if (edge) {
        fence = { char: edge[0]!, size: edge.length };
        return line;
      }
      const next = lines[i + 1];
      const joined = next !== undefined && line.trim() && next.trim() && !/^ {4}/.test(line) && !/ {2}$|\\$/.test(line);
      return joined ? `${line}  ` : line;
    })
    .join("\n");
}

function attachmentLine(attachment: ExportAttachment, files: ReadonlyMap<string, string> | undefined) {
  const link = fileLink(files, attachment);
  return link ? `- [${escapeLabel(attachment.name)}](${link})` : `- ${attachment.name}`;
}

function blockText(block: ExportBlock, files: ReadonlyMap<string, string> | undefined, typed = false): string {
  switch (block.kind) {
    case "text": return typed ? hardBreaks(block.markdown.trimEnd()) : block.markdown.trimEnd();
    case "reasoning": return folded("Reasoning", quote(block.markdown.trim()));
    case "tool": {
      // The summary is HTML: markdown inside it is not rendered by every viewer.
      const head = `<b>${escapeHtml(block.label)}${block.failed ? " (failed)" : ""}</b>${block.detail ? ` <code>${escapeHtml(block.detail)}</code>` : ""}`;
      // The summary is one line; a longer command or a call's content opens inside the fold, above the output.
      const body = [block.input ? fenced(block.input, block.inputLang) : "", block.output ? fenced(block.output) : ""].filter(Boolean).join("\n\n");
      return body ? folded(head, body) : head;
    }
    case "attachment": return attachmentLine(block.attachment, files);
    case "question":
      return block.items
        .map((item) => {
          const answer = item.answer ? (item.answer.includes("\n") ? `**Answer:**\n\n${item.answer}` : `**Answer:** ${item.answer}`) : "_Not answered._";
          const options = item.options.map((option, i) => `${i + 1}. ${option}`).join("\n");
          return quote([`**Question${item.header ? ` · ${item.header}` : ""}**`, item.question, options, "---", answer].filter(Boolean).join("\n\n"));
        })
        .join("\n\n");
    case "note": return `_${block.failed ? "Error: " : ""}${block.text.replace(/\n+/g, " ")}_`;
  }
}

export function renderMarkdown(chat: ExportChat, files?: ReadonlyMap<string, string>): string {
  const out = [`# ${chat.title.replace(/\s+/g, " ")}`, `Exported ${formatWhen(chat.exportedAt, chat.utcOffset)}`];
  for (const message of chat.messages) {
    out.push(`## ${roleLabel(message.role)} · ${formatWhen(message.createdAt, chat.utcOffset)}${message.status === "aborted" ? " (stopped)" : ""}`);
    // Adjacent attachments form one list. A run of reasoning and tool blocks folds together. The rest are paragraphs.
    let list: string[] = [];
    const flushList = () => {
      if (list.length) out.push(list.join("\n"));
      list = [];
    };
    const typed = message.role === "user";
    for (const section of groupSteps(message.blocks, message.role === "assistant")) {
      if (section.kind === "steps") {
        flushList();
        const { steps, body } = section;
        out.push(body.length === 1 ? blockText(body[0]!, files) : folded(stepsSummary(steps), body.map((block) => blockText(block, files)).join("\n\n")));
      } else if (section.kind === "attachment") list.push(blockText(section, files));
      else {
        flushList();
        out.push(blockText(section, files, typed));
      }
    }
    flushList();
  }
  return `${out.join("\n\n")}\n`;
}
