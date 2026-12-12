// Code colours for the exports. The tokenizer names colours as CSS variables (`var(--shiki-token-keyword)`) that only the
// app's stylesheet defines, so a file that leaves the app has to carry the values itself. They are the app's own
// palette (ui/native-palette.css), light and dark.
import type { CodeTokens } from "@/features/transcript/highlight";
import { lexer, walkTokens, type Tokens } from "marked";

type Scheme = "light" | "dark";

const TEXT = ["#1b1b1b", "#dfdfdf"] as const;
const MUTED = ["#606060", "#b9b9b9"] as const;
const FUNCTION = ["#2256bf", "#7dd3fc"] as const;
const NUMBER = ["#90600e", "#fbbf24"] as const;
const STRING = ["#297537", "#86efac"] as const;

/** The variables transcript.css gives `.code-body`, as [light, dark]. */
const PALETTE: Record<string, readonly [string, string]> = {
  "--shiki-foreground": TEXT,
  "--shiki-token-comment": ["#7f7f7f", "#a3a3a3"],
  "--shiki-token-keyword": ["#7924b2", "#c084fc"],
  "--shiki-token-string": STRING,
  "--shiki-token-string-expression": STRING,
  "--shiki-token-constant": NUMBER,
  "--shiki-token-number": NUMBER,
  "--shiki-token-function": FUNCTION,
  "--shiki-token-parameter": TEXT,
  "--shiki-token-punctuation": MUTED,
  "--shiki-token-link": FUNCTION,
  "--shiki-token-inserted": ["#15803d", "#34d399"],
  "--shiki-token-deleted": ["#dc2626", "#f87171"],
  "--shiki-token-changed": ["#a16207", "#facc15"],
};

const declarations = (scheme: Scheme) => Object.entries(PALETTE).map(([name, pair]) => `${name}:${pair[scheme === "light" ? 0 : 1]}`).join(";");

/** CSS that defines every colour variable, for a page that follows the reader's light or dark setting. */
export const shikiCss = () => `:root{${declarations("light")}}@media(prefers-color-scheme:dark){:root{${declarations("dark")}}}`;

/** A concrete colour for what the tokenizer reported, or undefined for one that is unknown or unsafe. */
export function resolveColor(color: string | undefined, scheme: Scheme = "light"): string | undefined {
  if (!color) return undefined;
  const variable = /^var\((--shiki-[\w-]+)\)$/.exec(color.trim());
  if (variable) return PALETTE[variable[1]!]?.[scheme === "light" ? 0 : 1];
  return /^#[0-9a-f]{3,8}$/i.test(color.trim()) ? color.trim() : undefined;
}

export interface Segment {
  text: string;
  /** As the tokenizer wrote it. */
  color?: string;
  bold?: boolean;
  italic?: boolean;
}

/** `code` cut into runs by its tokens. The runs, joined, are the code. */
export function segments(code: string, tokens: CodeTokens | null | undefined): Segment[] {
  if (!tokens) return [{ text: code }];
  const { data, colors } = tokens;
  const out: Segment[] = [];
  let at = 0;
  for (let i = 0; i < data.length; i += 4) {
    const start = data[i]!;
    const end = Math.min(code.length, start + data[i + 1]!);
    if (start < at || end <= start) continue;
    if (start > at) out.push({ text: code.slice(at, start) });
    const style = data[i + 3]!;
    out.push({ text: code.slice(start, end), color: colors[data[i + 2]!], bold: !!(style & 2), italic: !!(style & 1) });
    at = end;
  }
  if (at < code.length) out.push({ text: code.slice(at) });
  return out;
}

export const highlightKey = (lang: string | undefined, code: string) => `${lang ?? ""}\u0000${code}`;

export interface CodeBlock {
  code: string;
  lang: string | undefined;
}

/** Every fenced code block in these markdown sources, each distinct block once. */
export function codeBlocksIn(sources: Iterable<string>): CodeBlock[] {
  const found = new Map<string, CodeBlock>();
  for (const source of sources) {
    walkTokens(lexer(source, { gfm: true, breaks: true }), (token) => {
      if (token.type !== "code") return;
      const { text, lang } = token as Tokens.Code;
      const block = { code: text, lang: lang?.split(/\s/)[0] };
      found.set(highlightKey(block.lang, block.code), block);
    });
  }
  return [...found.values()];
}
