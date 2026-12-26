// Shiki's CSS-variable theme colours a few things desktop's highlighter does not: names declared with `const` read as
// literals, and brackets and operators read as plain text or keywords.
const PUNCTUATION = "var(--shiki-token-punctuation)";
const LITERAL = /^(true|false|null|undefined|nil|none|nan|infinity)$/i;

export function tokenColor(text: string, color: string | undefined): string | undefined {
  if (!color) return color;
  const word = text.trim();
  if (color.includes("token-constant") && /^[A-Za-z_$][\w$]*$/.test(word) && !LITERAL.test(word)) return undefined;
  if (/^[^\w\s"'`#@$\\\u0080-\uffff]+(\s+[^\w\s"'`#@$\\\u0080-\uffff]+)*$/.test(word) && /shiki-foreground|token-keyword/.test(color)) return PUNCTUATION;
  return color;
}

/** Shiki joins neighbours of one colour, so "{ name" arrives whole: its punctuation is split out again. */
export function tokenPieces(text: string, color: string | undefined): [length: number, color: string | undefined][] {
  if (!color?.includes("shiki-foreground")) return [[text.length, tokenColor(text, color)]];
  return (text.match(/[(){}[\];,.:=<>+*/%&|!?^~-]+|[^(){}[\];,.:=<>+*/%&|!?^~-]+/g) ?? []).map((piece) => [piece.length, tokenColor(piece, color)]);
}
