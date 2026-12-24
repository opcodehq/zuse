// What a question's answer is, and what choosing an option does. A question marked multiline follows the same rule as a plain one.

export interface Answerable { options: string[]; multiSelect?: boolean; multiline?: boolean }

/** The labels sent for one question. None means it is not answered yet. */
export function answerLabels(question: Answerable, typed: string, picked: number[]): string[] {
  const text = question.multiline ? typed : typed.trim();
  const selected = picked.map(ix => question.options[ix]!).filter(Boolean);
  if (question.multiSelect) return text ? (selected.includes(text) ? selected : [...selected, text]) : selected;
  return text || question.multiline ? [text] : selected;
}

export const canAnswer = (question: Answerable, typed: string, picked: number[]) => !!typed.trim() || picked.length > 0 || !!question.multiline;

/** Choosing an option: the new picks, and whether the choice alone answers the question. */
export function choose(question: Answerable, typed: string, picked: number[], ix: number): { picked: number[]; answers: boolean } {
  if (question.multiSelect) return { picked: picked.includes(ix) ? picked.filter(p => p !== ix) : [...picked, ix], answers: false };
  return { picked: [ix], answers: !typed.trim() && !question.multiline };
}
