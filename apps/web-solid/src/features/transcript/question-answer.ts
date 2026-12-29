// What a question's answer is, and what choosing an option does. Questions that take several lines follow the same rule.

export interface Answerable { options: string[]; multiSelect?: boolean }

/**
 * The labels sent for one question. Typed text goes exactly as typed: in place of a single choice, or as one more
 * entry after the ticked options of a choose-all question. None means it is not answered yet.
 */
export function answerLabels(question: Answerable, typed: string, picked: number[]): string[] {
  const selected = picked.map(ix => question.options[ix]!).filter(Boolean);
  if (!typed.trim()) return selected;
  return question.multiSelect ? [...selected.filter(label => label !== typed), typed] : [typed];
}

/** Text, a pick or a file: any of them is an answer. */
export const canAnswer = (question: Answerable, typed: string, picked: number[], files = 0) => files > 0 || answerLabels(question, typed, picked).length > 0;

/** Choosing an option: the new picks, and whether the choice alone answers the question. */
export function choose(question: Answerable, typed: string, picked: number[], ix: number): { picked: number[]; answers: boolean } {
  if (question.multiSelect) return { picked: picked.includes(ix) ? picked.filter(p => p !== ix) : [...picked, ix], answers: false };
  return { picked: [ix], answers: !typed.trim() };
}
