// PDF export. The markdown is lexed with `marked` and laid out by pdfmake, so the text stays selectable.
// A page cannot fold, so there are two forms. Brief shows each run of reasoning and tool calls as the one line its fold
// has in the HTML, and no more; detailed keeps all of it.
// Questions and answers are in both. Roboto sets Latin, Greek and Cyrillic. Chinese and Japanese runs use a subset of
// Noto Sans SC (fonts/README.md), loaded only when the text has such characters. Code is Courier, coloured as in the
// transcript, in one shaded block.
import type { CodeTokens } from "@/features/transcript/highlight";
import { lexer, type Token, type Tokens } from "marked";
import { highlightKey, resolveColor, segments, type Segment } from "./code-colors";
import { fileLink, formatWhen, groupSteps, roleLabel, stepsLabel, type ExportBlock, type ExportChat, type ExportQuestion } from "./model";

export interface PdfOptions {
  /** File names inside the zip, by attachment path. Absent for a lone PDF. */
  files?: ReadonlyMap<string, string>;
  /** PNG or JPEG `data:` URLs of the images to embed, by attachment path. */
  images: ReadonlyMap<string, string>;
  /** Keep tool calls, tool output and reasoning. The brief form leaves them out. */
  detailed?: boolean;
  /** Code colours by `highlightKey`. A block with no entry is set plain. */
  highlights?: ReadonlyMap<string, CodeTokens | null>;
}

type Node = Record<string, unknown>;

const LINK_COLOR = "#0969da";
const MUTED = "#656d76";
const CODE_BACKGROUND = "#eef0f2";
const RULE = "#d0d7de";
const MONO = "Courier";
/** A line of 8 pt Courier holds this many characters across the text column. Longer lines wrap, as in a terminal. */
const CODE_COLUMNS = 100;
/** Tool output longer than this is cut in the detailed form. */
export const PDF_OUTPUT_LINES = 300;
const HEADING_SIZE = [18, 15, 13, 12, 11, 10];

const safeHref = (href: string) => /^(https?:|mailto:)/i.test(href);

const BASIC_ENTITIES: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: "\u00a0" };

let decoder: HTMLTextAreaElement | undefined;

/** One reference, `&copy;` or `&#169;`, as the character it names, or the text itself when it names none. */
function decodeReference(reference: string): string {
  // A browser knows every HTML name. A textarea reads references without running markup.
  if (typeof document !== "undefined") {
    decoder ??= document.createElement("textarea");
    decoder.innerHTML = reference;
    return decoder.value;
  }
  const body = reference.slice(1, -1);
  if (body[0] !== "#") return BASIC_ENTITIES[body] ?? reference;
  const code = body[1] === "x" || body[1] === "X" ? parseInt(body.slice(2), 16) : Number(body.slice(1));
  return code > 0 && code <= 0x10ffff && !(code >= 0xd800 && code <= 0xdfff) ? String.fromCodePoint(code) : reference;
}

/** Prose as the reader sees it: marked leaves `&amp;` and `&#39;` in a text token for the HTML renderer to pass on. */
export const decodeEntities = (text: string) => text.replace(/&(?:#\d{1,7}|#[xX][\da-fA-F]{1,6}|[A-Za-z][A-Za-z\d]{1,31});/g, decodeReference);

function inline(tokens: Token[] | undefined, style: Node = {}): Node[] {
  const out: Node[] = [];
  for (const token of tokens ?? []) {
    switch (token.type) {
      case "text":
      case "escape": {
        const text = token as Tokens.Text;
        if (text.tokens?.length) out.push(...inline(text.tokens, style));
        else out.push({ ...style, text: decodeEntities(text.text) });
        break;
      }
      case "strong": out.push(...inline((token as Tokens.Strong).tokens, { ...style, bold: true })); break;
      case "em": out.push(...inline((token as Tokens.Em).tokens, { ...style, italics: true })); break;
      case "del": out.push(...inline((token as Tokens.Del).tokens, { ...style, decoration: "lineThrough" })); break;
      case "codespan": out.push({ ...style, text: monoRuns((token as Tokens.Codespan).text), fontSize: 9, background: CODE_BACKGROUND }); break;
      case "br": out.push({ ...style, text: "\n" }); break;
      case "link": {
        const link = token as Tokens.Link;
        out.push(...inline(link.tokens, safeHref(link.href) ? { ...style, link: link.href, color: LINK_COLOR, decoration: "underline" } : style));
        break;
      }
      // Remote images are never fetched; the alt text stands in, as in the transcript.
      case "image": out.push({ ...style, text: (token as Tokens.Image).text || (token as Tokens.Image).href }); break;
      default: out.push({ ...style, text: token.raw });
    }
  }
  return out;
}

/** Courier sets Latin-1 only. */
const monoSafe = (char: string) => {
  const code = char.codePointAt(0)!;
  return (code >= 0x20 && code <= 0x7e) || (code >= 0xa0 && code <= 0xff);
};

/** Text as runs: Courier where it can set the characters, Roboto for the rest (CJK is then given its own font). */
function monoRuns(text: string, style: Node = {}): Node[] {
  const out: Node[] = [];
  let run = "";
  let safe = true;
  const flush = () => {
    if (run) out.push({ ...style, text: run, font: safe ? MONO : "Roboto" });
    run = "";
  };
  for (const char of text) {
    const isSafe = monoSafe(char);
    if (isSafe !== safe) {
      flush();
      safe = isSafe;
    }
    run += char;
  }
  flush();
  return out;
}

/** Columns a character takes: wide characters take two. */
const columns = (char: string) => (char.codePointAt(0)! >= 0x1100 ? 2 : 1);
const measure = (text: string) => [...text].reduce((sum, char) => sum + columns(char), 0);

/** Where to cut a line so no piece is wider than `max`: after the last space that fits, else mid-word. */
function cutPoints(text: string, max: number): number[] {
  const cuts: number[] = [];
  let start = 0;
  let width = 0;
  let space = -1;
  for (let i = 0; i < text.length; ) {
    const char = String.fromCodePoint(text.codePointAt(i)!);
    const w = columns(char);
    if (width + w > max) {
      const cut = space > start ? space : i;
      cuts.push(cut);
      start = cut;
      width = measure(text.slice(cut, i));
      space = -1;
    }
    width += w;
    i += char.length;
    if (char === " ") space = i;
  }
  return cuts;
}

/** The part of a line's segments between two offsets. */
function sliceSegments(line: Segment[], from: number, to: number): Segment[] {
  const out: Segment[] = [];
  let at = 0;
  for (const segment of line) {
    const start = Math.max(from, at);
    const end = Math.min(to, at + segment.text.length);
    if (end > start) out.push({ ...segment, text: segment.text.slice(start - at, end - at) });
    at += segment.text.length;
  }
  return out;
}

/** Segments cut into lines, each wrapped to the column width. */
function codeLines(segs: Segment[]): Segment[][] {
  const lines: Segment[][] = [[]];
  for (const segment of segs) {
    segment.text.replace(/\r\n?/g, "\n").split("\n").forEach((part, i) => {
      if (i > 0) lines.push([]);
      if (part) lines[lines.length - 1]!.push({ ...segment, text: part.replace(/\t/g, "    ") });
    });
  }
  return lines.flatMap((line) => {
    const cuts = cutPoints(line.map((segment) => segment.text).join(""), CODE_COLUMNS);
    return cuts.length ? [0, ...cuts].map((from, i, all) => sliceSegments(line, from, all[i + 1] ?? Infinity)) : [line];
  });
}

/**
 * Code as one shaded block: a table with a row per line, so the block runs on across pages and no line is cut
 * short, and the shading has no gaps. `tokens` colour it; without them it is plain.
 */
function codeBlock(code: string, tokens: CodeTokens | null | undefined, margin: number[] = [0, 2, 0, 6]): Node {
  const rows = codeLines(segments(code, tokens)).map((line) => [
    {
      text: line.length
        ? line.flatMap((segment) => monoRuns(segment.text, { color: resolveColor(segment.color), bold: segment.bold, italics: segment.italic }))
        : " ",
      font: MONO,
      fontSize: 8,
      lineHeight: 1.25,
      preserveLeadingSpaces: true,
    },
  ]);
  return {
    table: { widths: ["*"], dontBreakRows: true, body: rows },
    layout: {
      hLineWidth: () => 0,
      vLineWidth: () => 0,
      paddingLeft: () => 6,
      paddingRight: () => 6,
      paddingTop: (i: number) => (i === 0 ? 5 : 0),
      paddingBottom: (i: number, node: { table: { body: unknown[] } }) => (i === node.table.body.length - 1 ? 5 : 0),
      fillColor: () => CODE_BACKGROUND,
    },
    margin,
  };
}

function listItem(item: Tokens.ListItem, highlights?: PdfOptions["highlights"]): Node {
  const content = blocks(item.tokens.filter((token) => token.type !== "checkbox"), highlights);
  const first = content[0];
  if (item.task && first && Array.isArray(first["text"])) (first["text"] as Node[]).unshift({ text: item.checked ? "[x] " : "[ ] " });
  return content.length === 1 && first ? first : { stack: content };
}

function blocks(tokens: Token[], highlights?: PdfOptions["highlights"]): Node[] {
  const out: Node[] = [];
  for (const token of tokens) {
    switch (token.type) {
      case "heading": {
        const heading = token as Tokens.Heading;
        out.push({ text: inline(heading.tokens), fontSize: HEADING_SIZE[Math.min(heading.depth, 6) - 1], bold: true, margin: [0, 8, 0, 4] });
        break;
      }
      case "paragraph": out.push({ text: inline((token as Tokens.Paragraph).tokens), margin: [0, 0, 0, 6] }); break;
      case "text": {
        const text = token as Tokens.Text;
        out.push({ text: text.tokens?.length ? inline(text.tokens) : decodeEntities(text.text), margin: [0, 0, 0, 3] });
        break;
      }
      case "list": {
        const list = token as Tokens.List;
        out.push({ [list.ordered ? "ol" : "ul"]: list.items.map((item) => listItem(item, highlights)), ...(list.ordered && list.start !== "" ? { start: list.start } : {}), margin: [0, 0, 0, 6] });
        break;
      }
      case "code": {
        const { text, lang } = token as Tokens.Code;
        out.push(codeBlock(text, highlights?.get(highlightKey(lang?.split(/\s/)[0], text))));
        break;
      }
      case "blockquote": out.push({ stack: blocks((token as Tokens.Blockquote).tokens, highlights), margin: [12, 0, 0, 6], color: MUTED }); break;
      case "hr": out.push({ canvas: [{ type: "line", x1: 0, y1: 0, x2: 515, y2: 0, lineWidth: 0.5, lineColor: "#cccccc" }], margin: [0, 6, 0, 6] }); break;
      case "table": {
        const table = token as Tokens.Table;
        out.push({
          table: {
            headerRows: 1,
            widths: table.header.map(() => "*"),
            body: [
              table.header.map((cell) => ({ text: inline(cell.tokens), bold: true, fillColor: "#f0f0f0" })),
              ...table.rows.map((row) => row.map((cell) => ({ text: inline(cell.tokens) }))),
            ],
          },
          layout: "lightHorizontalLines",
          margin: [0, 0, 0, 8],
        });
        break;
      }
      case "space":
      case "def":
        break;
      default: out.push({ text: token.raw, margin: [0, 0, 0, 4] });
    }
  }
  return out;
}

const markdown = (source: string, options: PdfOptions) => blocks(lexer(source, { gfm: true, breaks: true }), options.highlights);

const QUESTION_LAYOUT = {
  hLineWidth: (i: number, node: { table: { body: unknown[] } }) => (i === 0 || i === 1 || i === node.table.body.length ? 0.5 : 0),
  hLineColor: () => RULE,
  vLineWidth: (i: number) => (i === 0 ? 3 : 0.5),
  vLineColor: (i: number) => (i === 0 ? LINK_COLOR : RULE),
  paddingLeft: () => 10,
  paddingRight: () => 10,
  paddingTop: () => 6,
  paddingBottom: () => 6,
  fillColor: (i: number) => (i === 0 ? "#f1f5fb" : null),
};

const label = (text: string, color: string): Node => ({ text, bold: true, color, fontSize: 7, characterSpacing: 0.7 });

/** A question the agent asked, as a card: the question and its numbered options above a rule, the answer below. */
function questionCard(item: ExportQuestion, options: PdfOptions): Node {
  const asked: Node[] = [
    { text: [label("QUESTION", LINK_COLOR), ...(item.header ? [{ text: `   ${item.header}`, bold: true, fontSize: 9 }] : [])] },
    { text: item.question, margin: [0, 3, 0, 0] },
    ...(item.options.length ? [{ ol: item.options.map((option) => ({ text: option })), fontSize: 9, color: MUTED, margin: [0, 4, 0, 0] }] : []),
  ];
  const answered: Node[] = [label("ANSWER", MUTED), ...(item.answer ? markdown(item.answer, options) : [{ text: "Not answered.", italics: true, color: MUTED }])];
  return { table: { widths: ["*"], dontBreakRows: true, body: [[{ stack: asked }], [{ stack: answered }]] }, layout: QUESTION_LAYOUT, margin: [0, 6, 0, 8] };
}

/** At most `PDF_OUTPUT_LINES` lines, and a note of what was cut. */
function cutLines(text: string): string {
  const lines = text.split("\n");
  const more = lines.length - PDF_OUTPUT_LINES;
  return more > 0 ? `${lines.slice(0, PDF_OUTPUT_LINES).join("\n")}\n… ${more} more lines` : text;
}

function blockNodes(block: ExportBlock, options: PdfOptions): Node[] {
  switch (block.kind) {
    case "text": return markdown(block.markdown, options);
    case "reasoning":
      return options.detailed
        ? [{ stack: [{ text: "Reasoning", bold: true, fontSize: 8 }, ...markdown(block.markdown, options)], color: MUTED, fontSize: 9, margin: [10, 0, 0, 6] }]
        : [];
    case "tool": {
      if (!options.detailed) return [];
      const nodes: Node[] = [
        { text: [{ text: `${block.label}${block.failed ? " (failed)" : ""}`, bold: true }, ...(block.detail ? [{ text: ` ${block.detail}` }] : [])], fontSize: 9, color: block.failed ? "#cf222e" : MUTED, margin: [0, 2, 0, 2] },
      ];
      if (block.input) nodes.push(codeBlock(cutLines(block.input), null, [8, 0, 0, 4]));
      if (block.output) nodes.push(codeBlock(cutLines(block.output), null, [8, 0, 0, 6]));
      return nodes;
    }
    case "attachment": {
      const { attachment } = block;
      const image = options.images.get(attachment.path);
      const link = fileLink(options.files, attachment);
      if (!image) return [{ text: `Attachment: ${attachment.name}`, fontSize: 9, color: MUTED, margin: [0, 2, 0, 4], ...(link ? { link, decoration: "underline" } : {}) }];
      return [
        { image, fit: [300, 240], margin: [0, 4, 0, 2], ...(link ? { link } : {}) },
        { text: attachment.name, fontSize: 8, color: MUTED, margin: [0, 0, 0, 6] },
      ];
    }
    case "question": return block.items.map((item) => questionCard(item, options));
    case "note": return [{ text: `${block.failed ? "Error: " : ""}${block.text}`, italics: true, color: block.failed ? "#cf222e" : MUTED, margin: [0, 0, 0, 6] }];
  }
}

export const CJK_FONT = "NotoSC";
/** Han, kana, CJK punctuation and full-width forms: what Roboto lacks and the Noto subset has. */
const CJK_RUN = /[\u3000-\u9FFF\uF900-\uFAFF\uFF00-\uFFEF]+/g;
export const hasCjk = (text: string) => /[\u3000-\u9FFF\uF900-\uFAFF\uFF00-\uFFEF]/.test(text);

/** `text` split so each CJK run names the CJK font; the rest stays a plain string that takes its parent's font. */
function cjkRuns(text: string): (string | Node)[] {
  const out: (string | Node)[] = [];
  let at = 0;
  for (const match of text.matchAll(CJK_RUN)) {
    if (match.index > at) out.push(text.slice(at, match.index));
    out.push({ text: match[0], font: CJK_FONT });
    at = match.index + match[0].length;
  }
  if (at < text.length) out.push(text.slice(at));
  return out;
}

/** Walk a document and give every CJK run of text the CJK font. Style on a parent still reaches its runs. */
function withCjkFont(node: unknown): unknown {
  if (Array.isArray(node)) return node.flatMap((item) => (typeof item === "string" && hasCjk(item) ? cjkRuns(item) : [withCjkFont(item)]));
  if (!node || typeof node !== "object") return node;
  const out: Node = {};
  for (const [key, value] of Object.entries(node)) {
    out[key] = key === "text" && typeof value === "string" && hasCjk(value) ? cjkRuns(value) : withCjkFont(value);
  }
  return out;
}

/** The pdfmake document for a chat. Pure, so it can be inspected without a PDF library. */
export function pdfDocument(chat: ExportChat, options: PdfOptions): Node {
  return withCjkFont(layout(chat, options)) as Node;
}

function layout(chat: ExportChat, options: PdfOptions): Node {
  const content: Node[] = [
    { text: chat.title, fontSize: 20, bold: true, margin: [0, 0, 0, 2] },
    { text: `Exported ${formatWhen(chat.exportedAt, chat.utcOffset)}`, fontSize: 8, color: MUTED, margin: [0, 0, 0, 8] },
  ];
  for (const message of chat.messages) {
    content.push({
      text: [{ text: roleLabel(message.role), bold: true, color: message.role === "user" ? LINK_COLOR : "#1a7f37" }, { text: `   ${formatWhen(message.createdAt, chat.utcOffset)}`, fontSize: 8, color: MUTED }],
      margin: [0, 12, 0, 4],
    });
    // The brief form is compact, as the transcript folds a turn; the detailed form lists everything in time order.
    for (const section of groupSteps(message.blocks, !options.detailed && message.role === "assistant")) {
      if (section.kind !== "steps") content.push(...blockNodes(section, options));
      else if (options.detailed) for (const step of section.steps) content.push(...blockNodes(step, options));
      else content.push({ text: `› ${stepsLabel(section.steps)}`, fontSize: 9, color: MUTED, margin: [0, 2, 0, 4] });
    }
  }
  return {
    info: { title: chat.title },
    pageSize: "A4",
    pageMargins: [40, 48, 40, 48],
    defaultStyle: { font: "Roboto", fontSize: 10, lineHeight: 1.2 },
    content,
    footer: (page: number, pages: number) => ({ text: `${page} / ${pages}`, alignment: "center", fontSize: 8, color: MUTED, margin: [0, 18, 0, 0] }),
  };
}

/** The CJK font as base64, fetched from the app's own files. It is 2 MB, so only a chat that needs it pays for it. */
async function cjkFontData(): Promise<string> {
  const { default: url } = await import("./fonts/NotoSansSC-Subset.otf?url");
  const response = await fetch(url);
  if (!response.ok) throw new Error("The font for Chinese text could not be loaded.");
  const bytes = new Blob([await response.arrayBuffer()]);
  const data = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error ?? new Error("The font could not be read."));
    reader.readAsDataURL(bytes);
  });
  return data.slice(data.indexOf(",") + 1);
}

export async function renderPdf(chat: ExportChat, options: PdfOptions): Promise<Blob> {
  // The library and its font are large, so they load only when a PDF is asked for.
  const [{ default: pdfMake }, { default: roboto }, { default: courier }] = await Promise.all([
    import("pdfmake/build/pdfmake.js"),
    import("pdfmake/build/fonts/Roboto.js"),
    import("pdfmake/build/standard-fonts/Courier.js"),
  ]);
  pdfMake.addFontContainer(roboto);
  pdfMake.addFontContainer(courier);
  const document = pdfDocument(chat, options);
  if (hasCjk(JSON.stringify(document))) {
    // One regular face stands in for bold and italic: the subset has no others.
    pdfMake.addVirtualFileSystem({ "NotoSansSC.otf": { data: await cjkFontData(), encoding: "base64" } });
    pdfMake.addFonts({ [CJK_FONT]: { normal: "NotoSansSC.otf", bold: "NotoSansSC.otf", italics: "NotoSansSC.otf", bolditalics: "NotoSansSC.otf" } });
  }
  return await pdfMake.createPdf(document).getBlob();
}
