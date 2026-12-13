// HTML export: one self-contained page. Styles are inline and images are data: URLs, so it opens anywhere, offline.
// Inside the zip an embedded image also links to its file in the attachments folder.
import { shikiCss } from "./code-colors";
import { fileLink, formatWhen, groupSteps, roleLabel, stepsSummary, type ExportAttachment, type ExportBlock, type ExportChat } from "./model";

export interface HtmlOptions {
  /** File names inside the zip, by attachment path. Absent for a lone HTML file. */
  files?: ReadonlyMap<string, string>;
  /** `data:` URLs of the images to embed, by attachment path. */
  images: ReadonlyMap<string, string>;
  /** Sanitized HTML for a markdown source. */
  markdown: (source: string) => string;
}

const esc = (text: string) => text.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);

const CSS = `
:root{color-scheme:light dark;--fg:#1f2328;--muted:#656d76;--line:#d0d7de;--soft:#f6f8fa;--user:#0969da;--assistant:#1a7f37;--bad:#cf222e}
@media(prefers-color-scheme:dark){:root{--fg:#e6edf3;--muted:#8d96a0;--line:#30363d;--soft:#161b22;--user:#58a6ff;--assistant:#3fb950;--bad:#ff7b72}}
body{margin:0 auto;max-width:56rem;padding:2rem 1rem 4rem;font:16px/1.55 system-ui,sans-serif;color:var(--fg);background:Canvas}
h1{margin:0 0 .25rem}.meta{color:var(--muted);font-size:.85rem;margin:0 0 1.5rem}
.msg{border-top:1px solid var(--line);padding-top:.75rem;margin-top:1.25rem}
.who{font-size:.9rem;font-weight:600}.who time{color:var(--muted);font-weight:400;margin-left:.5rem;font-size:.8rem}
.msg.user .who{color:var(--user)}.msg.assistant .who{color:var(--assistant)}
pre{background:var(--soft);border:1px solid var(--line);border-radius:6px;padding:.6rem .8rem;overflow:auto;font:13px/1.45 ui-monospace,monospace;white-space:pre}
code{font:.9em ui-monospace,monospace;background:var(--soft);padding:.1em .3em;border-radius:4px;white-space:pre-wrap}pre code{background:none;padding:0;white-space:inherit}
details{margin:.5rem 0}summary{cursor:pointer;color:var(--muted);font-size:.9rem}details.failed summary{color:var(--bad)}details.tool>summary{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}pre.in{border-left:3px solid var(--line)}
.reasoning{border-left:3px solid var(--line);padding-left:.8rem;color:var(--muted)}
.qa{border:1px solid var(--line);border-left:3px solid var(--user);border-radius:8px;margin:.9rem 0;overflow:hidden}
.qa .q{padding:.55rem .85rem;background:var(--soft)}.qa .a{padding:.55rem .85rem;border-top:1px solid var(--line)}
.qa .tag{font:600 .68rem/1.2 system-ui,sans-serif;letter-spacing:.07em;text-transform:uppercase;color:var(--user)}.qa .a .tag{color:var(--muted)}
.qa .head{font-weight:600;margin-left:.5rem}.qa p{margin:.25rem 0}.qa ol.opts{margin:.35rem 0 0;padding-left:1.4rem;color:var(--muted)}
.steps{margin:.6rem 0}.steps>summary{color:var(--fg);font-weight:500}.steps>details,.steps>.reasoning{margin-left:1.1rem}
.note{color:var(--muted);font-style:italic}.note.failed{color:var(--bad)}
figure{margin:.6rem 0}figure img{max-width:100%;max-height:28rem;border:1px solid var(--line);border-radius:6px}figcaption{color:var(--muted);font-size:.8rem}
table{border-collapse:collapse}td,th{border:1px solid var(--line);padding:.25rem .6rem}blockquote{margin:.5rem 0;padding-left:.8rem;border-left:3px solid var(--line);color:var(--muted)}
ul.files{padding-left:1.2rem}
`;

function attachmentHtml(attachment: ExportAttachment, options: HtmlOptions) {
  const link = fileLink(options.files, attachment);
  const image = options.images.get(attachment.path);
  if (image) {
    const img = `<img src="${esc(image)}" alt="${esc(attachment.name)}">`;
    return `<figure>${link ? `<a href="${esc(link)}">${img}</a>` : img}<figcaption>${esc(attachment.name)}</figcaption></figure>`;
  }
  return `<li>${link ? `<a href="${esc(link)}">${esc(attachment.name)}</a>` : esc(attachment.name)}</li>`;
}

function blockHtml(block: ExportBlock, options: HtmlOptions): string {
  switch (block.kind) {
    case "text": return options.markdown(block.markdown);
    case "reasoning": return `<details><summary>Reasoning</summary><div class="reasoning">${options.markdown(block.markdown)}</div></details>`;
    case "tool": {
      const title = `${esc(block.label)}${block.failed ? " (failed)" : ""}${block.detail ? ` <code>${esc(block.detail)}</code>` : ""}`;
      const body = `${block.input ? `<pre class="in">${esc(block.input)}</pre>` : ""}${block.output ? `<pre>${esc(block.output)}</pre>` : ""}`;
      return `<details class="tool${block.failed ? " failed" : ""}"><summary>${title}</summary>${body}</details>`;
    }
    case "attachment": return attachmentHtml(block.attachment, options);
    case "question":
      return block.items
        .map(
          (item) =>
            `<div class="qa"><div class="q"><span class="tag">Question</span>${item.header ? `<span class="head">${esc(item.header)}</span>` : ""}<p>${esc(item.question)}</p>${item.options.length ? `<ol class="opts">${item.options.map((option) => `<li>${esc(option)}</li>`).join("")}</ol>` : ""}</div><div class="a"><span class="tag">Answer</span>${item.answer ? options.markdown(item.answer) : "<p><i>Not answered.</i></p>"}</div></div>`,
        )
        .join("");
    case "note": return `<p class="note${block.failed ? " failed" : ""}">${block.failed ? "Error: " : ""}${esc(block.text)}</p>`;
  }
}

export function renderHtml(chat: ExportChat, options: HtmlOptions): string {
  const body: string[] = [];
  for (const message of chat.messages) {
    body.push(`<section class="msg ${esc(message.role)}"><div class="who">${roleLabel(message.role)}<time datetime="${new Date(message.createdAt).toISOString()}">${formatWhen(message.createdAt, chat.utcOffset)}</time></div>`);
    // Attachments that are not shown as figures form one list. A run of steps folds as one, around the folds of its own.
    let list: string[] = [];
    const flush = () => {
      if (list.length) body.push(`<ul class="files">${list.join("")}</ul>`);
      list = [];
    };
    for (const section of groupSteps(message.blocks, message.role === "assistant")) {
      if (section.kind === "steps") {
        flush();
        const { steps, body: inside } = section;
        body.push(inside.length === 1 ? blockHtml(inside[0]!, options) : `<details class="steps"><summary>${stepsSummary(steps)}</summary>${inside.map((block) => blockHtml(block, options)).join("")}</details>`);
        continue;
      }
      const html = blockHtml(section, options);
      if (section.kind === "attachment" && html.startsWith("<li>")) list.push(html);
      else {
        flush();
        body.push(html);
      }
    }
    flush();
    body.push("</section>");
  }
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${esc(chat.title)}</title><style>${shikiCss()}${CSS}</style></head>
<body><h1>${esc(chat.title)}</h1><p class="meta">Exported ${formatWhen(chat.exportedAt, chat.utcOffset)}</p>
${body.join("\n")}
</body></html>
`;
}
