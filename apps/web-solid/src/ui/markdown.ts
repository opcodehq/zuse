// The one sanitizer for markdown nobody here wrote: agent output and provider content (PR bodies, review comments).
import { isKeyLink, keyNames } from "@/core/pastedKeyLinks";
import DOMPurify from "dompurify";
import katex from "katex";
import "katex/dist/katex.min.css";
import { Marked, type MarkedExtension, type Tokens, type TokenizerAndRendererExtension } from "marked";

export const escapeHtml = (text: string) =>
  text.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);

const unescapeHtml = (text: string) =>
  text.replace(/&(amp|lt|gt|quot|#39);/g, (_, entity: string) =>
    ({ amp: "&", lt: "<", gt: ">", quot: '"', "#39": "'" })[entity]!,
  );

export const untrustedRenderer: MarkedExtension = {
  renderer: {
    // Raw HTML is never trusted markup: it shows as text.
    html: (token: Tokens.HTML | Tokens.Tag) => escapeHtml(token.text),
    // Remote images would load third-party content (and report the viewer); show their alt text as a link.
    // Markdown has no links in code, so a pasted key there shows as its name.
    codespan: (token: Tokens.Codespan) => `<code>${escapeHtml(keyNames(token.text))}</code>`,
    // A link to any file but a stored key would hide its path behind the name.
    link: (token: Tokens.Link) => (token.href.startsWith("zuse-secret:") && !isKeyLink(token.raw) ? escapeHtml(token.raw) : false),
    image: (token: Tokens.Image) => `<a href="${escapeHtml(token.href)}">${escapeHtml(token.text || token.href)}</a>`,
  },
};

interface MathBlockToken extends Tokens.Generic {
  type: "mathBlock";
  raw: string;
  text: string;
}

interface MathInlineToken extends Tokens.Generic {
  type: "mathInline";
  raw: string;
  text: string;
  display: boolean;
}

const mathBlockExtension: TokenizerAndRendererExtension = {
  name: "mathBlock",
  level: "block",
  start(src: string) {
    const m = /(?:^|\n)[ \t]{0,3}(?:\$\$|\\\[)/.exec(src);
    if (!m) return undefined;
    return m[0].startsWith("\n") ? m.index + 1 : m.index;
  },
  tokenizer(src: string) {
    const dollar = /^[ \t]{0,3}\$\$[ \t]*\r?\n?([\s\S]+?)\r?\n?[ \t]{0,3}\$\$[ \t]*(?:\r?\n|$)/.exec(src);
    if (dollar && dollar[1]!.trim()) {
      return { type: "mathBlock", raw: dollar[0], text: dollar[1]!.trim() } satisfies MathBlockToken;
    }
    const bracket = /^[ \t]{0,3}\\\[[ \t]*\r?\n?([\s\S]+?)\r?\n?[ \t]{0,3}\\\][ \t]*(?:\r?\n|$)/.exec(src);
    if (bracket && bracket[1]!.trim()) {
      return { type: "mathBlock", raw: bracket[0], text: bracket[1]!.trim() } satisfies MathBlockToken;
    }
    return undefined;
  },
  renderer(token) {
    const { text } = token as MathBlockToken;
    return `<div class="md-math-block"><span class="md-math" data-display="true" data-math="${escapeHtml(text)}"></span></div>\n`;
  },
};

/** Find the closing unescaped single `$` for an inline math span starting at index 1. */
function findInlineDollarClose(src: string): number {
  for (let i = 1; i < src.length; i++) {
    const ch = src[i];
    if (ch === "\n") return -1;
    if (ch === "\\") {
      i++;
      continue;
    }
    if (ch === "$") {
      if (src[i + 1] === "$") return -1;
      return i;
    }
  }
  return -1;
}

const mathInlineExtension: TokenizerAndRendererExtension = {
  name: "mathInline",
  level: "inline",
  start(src: string) {
    const m = src.match(/\$|\\\(/);
    return m?.index;
  },
  tokenizer(src: string) {
    if (src.startsWith("$$")) {
      const m = /^\$\$([^\n]+?)\$\$/.exec(src);
      if (m && m[1]!.trim()) {
        return { type: "mathInline", raw: m[0], text: m[1]!.trim(), display: true } satisfies MathInlineToken;
      }
      return undefined;
    }
    if (src.startsWith("\\(")) {
      const m = /^\\\(([^\n]+?)\\\)/.exec(src);
      if (m && m[1]!.trim()) {
        return { type: "mathInline", raw: m[0], text: m[1]!.trim(), display: false } satisfies MathInlineToken;
      }
      return undefined;
    }
    if (src[0] === "$") {
      const close = findInlineDollarClose(src);
      if (close > 1) {
        const inner = src.slice(1, close);
        const after = src[close + 1];
        if (!/^\s|\s$/.test(inner) && !(after && after >= "0" && after <= "9")) {
          return {
            type: "mathInline",
            raw: src.slice(0, close + 1),
            text: inner,
            display: false,
          } satisfies MathInlineToken;
        }
      }
    }
    return undefined;
  },
  renderer(token) {
    const { text, display } = token as MathInlineToken;
    return `<span class="md-math" data-display="${display ? "true" : "false"}" data-math="${escapeHtml(text)}"></span>`;
  },
};

export const mathExtension: MarkedExtension = {
  extensions: [mathBlockExtension, mathInlineExtension],
};

const MATH_PLACEHOLDER = /<span\b[^>]*\bclass="md-math"[^>]*><\/span>/g;

function renderMathPlaceholders(sanitizedHtml: string): string {
  if (!sanitizedHtml.includes("md-math")) return sanitizedHtml;
  return sanitizedHtml.replace(MATH_PLACEHOLDER, (tag) => {
    const mathMatch = /\bdata-math="([^"]*)"/.exec(tag);
    if (!mathMatch) return tag;
    const displayMatch = /\bdata-display="(true|false)"/.exec(tag);
    const latex = unescapeHtml(mathMatch[1]!);
    const displayMode = displayMatch?.[1] === "true";
    try {
      return katex.renderToString(latex, {
        displayMode,
        throwOnError: false,
        strict: false,
        trust: false,
        output: "htmlAndMathml",
      });
    } catch {
      return escapeHtml(latex);
    }
  });
}

let hooked = false;
export function purify(html: string) {
  if (!hooked) {
    hooked = true;
    DOMPurify.addHook("afterSanitizeAttributes", (node) => {
      if (node.tagName === "A") {
        const href = node.getAttribute("href") ?? "";
        if (href.startsWith("zuse-secret:")) {
          node.removeAttribute("href");
          node.setAttribute("title", "In a private file for 24 hours.");
          node.setAttribute("data-key", "");
        } else if (/^https?:|^mailto:/i.test(href)) {
          node.setAttribute("target", "_blank");
          node.setAttribute("rel", "noopener noreferrer");
          node.setAttribute("data-web", "");
        } else {
          // Workspace paths and relative links have no web destination; keep the label and show the path on hover.
          node.removeAttribute("href");
          if (href) node.setAttribute("title", href);
          node.setAttribute("data-local", "");
        }
      }
      if (node.tagName === "INPUT") node.setAttribute("disabled", "");
    });
  }
  const clean = DOMPurify.sanitize(html, {
    // The default list plus zuse-file: and zuse-secret:, so file mentions and pasted keys reach the hook above.
    ALLOWED_URI_REGEXP: /^(?:(?:(?:f|ht)tps?|mailto|tel|callto|sms|cid|xmpp|matrix|zuse-file|zuse-secret):|[^a-z]|[a-z+.-]+(?:[^a-z+.\-:]|$))/i,
    FORBID_TAGS: ["style", "img", "form", "iframe", "svg", "math", "button", "textarea", "select"],
    FORBID_ATTR: ["style"],
  });
  return renderMathPlaceholders(clean);
}

const provider = new Marked({ gfm: true, breaks: true });
provider.use(untrustedRenderer, mathExtension);

/** Sanitized HTML for provider markdown, with GitHub's line breaks. */
export function providerMarkdownHtml(text: string): string {
  return purify(provider.parse(text, { async: false }) as string);
}
