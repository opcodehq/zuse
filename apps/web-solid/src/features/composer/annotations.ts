export interface DraftAnnotation { id: string; entryId: string; quote: string; note: string }

/** Quotes are separate from editable prompt text, but travel with it when sent. */
export function annotationPrompt(annotations: readonly DraftAnnotation[] = []): string {
  return annotations.map(item => `${item.quote.split("\n").map(line => `> ${line}`).join("\n")}\n\n${item.note}`).join("\n\n");
}
