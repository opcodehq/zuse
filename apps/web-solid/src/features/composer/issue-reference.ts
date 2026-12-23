/** Whether a paste could be an issue link or key on its own. The engine decides whether it is one. */
export function mayNameIssue(text: string): boolean {
  const word = text.trim();
  return word.length <= 2000 && !/\s/.test(word) && /[A-Za-z]\w*-\d/.test(word) && (word.startsWith("https://") || /^[A-Z]/.test(word));
}
