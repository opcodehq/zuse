// What a question's answer is, and what choosing an option does. Questions that take several lines follow the same rule.

export interface Answerable { options: string[]; multiSelect?: boolean }

/** The labels sent for one question: the typed text exactly as typed, else the picked options. None means it is not answered yet. */
export function answerLabels(question: Answerable, typed: string, picked: number[]): string[] {
  return typed.trim() ? [typed] : picked.map(ix => question.options[ix]!).filter(Boolean);
}

export const canAnswer = (question: Answerable, typed: string, picked: number[]) => answerLabels(question, typed, picked).length > 0;

/** Choosing an option: the new picks, and whether the choice alone answers the question. */
export function choose(question: Answerable, typed: string, picked: number[], ix: number): { picked: number[]; answers: boolean } {
  if (question.multiSelect) return { picked: picked.includes(ix) ? picked.filter(p => p !== ix) : [...picked, ix], answers: false };
  return { picked: [ix], answers: !typed.trim() };
}
