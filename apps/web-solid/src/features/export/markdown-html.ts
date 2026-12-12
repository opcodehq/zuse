// Markdown to sanitized HTML for the export page, with code coloured by the same tokenizer the transcript uses.
// The sanitizer strips `style`, so each code block leaves as a placeholder and its coloured spans go in afterwards.
import { highlight, type CodeTokens } from "@/features/transcript/highlight";
import { escapeHtml, purify, untrustedRenderer } from "@/ui/markdown";
import { resolveColor, segments } from "./code-colors";
import { Marked, type Tokens } from "marked";

function coloured(code: string, tokens: CodeTokens | null): string {
  return segments(code, tokens)
    .map((segment) => {
      // `resolveColor` is the check that the colour is one the page defines, so it is safe in a style attribute.
      const css = `${resolveColor(segment.color) ? `color:${segment.color};` : ""}${segment.italic ? "font-style:italic;" : ""}${segment.bold ? "font-weight:600;" : ""}`;
      return css ? `<span style="${css}">${escapeHtml(segment.text)}</span>` : escapeHtml(segment.text);
    })
    .join("");
}

let found: { code: string; lang: string | undefined }[] = [];
const marked = new Marked({ gfm: true, breaks: true });
marked.use(untrustedRenderer);
marked.use({
  renderer: {
    code: (token: Tokens.Code) => `<pre data-hl="${found.push({ code: token.text, lang: token.lang?.split(/\s/)[0] }) - 1}"></pre>`,
  },
});

async function toHtml(source: string): Promise<string> {
  found = [];
  const html = purify(marked.parse(source, { async: false }) as string);
  const blocks = found;
  const tokens = await Promise.all(blocks.map((block) => highlight(block.code, block.lang)));
  return html.replace(/<pre data-hl="(\d+)"><\/pre>/g, (_, index: string) => {
    const block = blocks[Number(index)];
    return block ? `<pre><code>${coloured(block.code, tokens[Number(index)] ?? null)}</code></pre>` : "";
  });
}

/** Sanitized, coloured HTML for each distinct markdown source. */
export async function markdownHtmlFor(sources: Iterable<string>): Promise<Map<string, string>> {
  const html = new Map<string, string>();
  for (const source of new Set(sources)) html.set(source, await toHtml(source));
  return html;
}
