import { expect, test } from "bun:test";
import { answerLabels, canAnswer, choose } from "./question-answer";

const options = ["Legacy CSV", "JSON API"];
// Every built-in agent's question is marked multiline; a plain one behaves the same.
for (const multiline of [true, false]) {
  const kind = multiline ? "multiline" : "plain";
  const one = { options, multiline };
  const many = { options, multiline, multiSelect: true };

  test(`${kind}: clicking an option answers with that option`, () => {
    const click = choose(one, "", [], 1);
    expect(click).toEqual({ picked: [1], answers: true });
    expect(answerLabels(one, "", click.picked)).toEqual(["JSON API"]);
  });

  test(`${kind}: several options are picked, unpicked and sent together`, () => {
    let picked = choose(many, "", [], 1).picked;
    picked = choose(many, "", picked, 0).picked;
    expect(answerLabels(many, "", picked)).toEqual(["JSON API", "Legacy CSV"]);
    const click = choose(many, "", picked, 1);
    expect(click).toEqual({ picked: [0], answers: false });
    expect(answerLabels(many, "", click.picked)).toEqual(["Legacy CSV"]);
  });

  test(`${kind}: typed text wins over the picked options, whitespace and all`, () => {
    for (const question of [one, many]) expect(answerLabels(question, "  both,\n in turn ", [0])).toEqual(["  both,\n in turn "]);
    expect(choose(one, "both", [], 0)).toEqual({ picked: [0], answers: false });
  });

  test(`${kind}: nothing typed and nothing picked cannot be sent`, () => {
    for (const question of [one, many, { options: [], multiline }]) for (const typed of ["", " \n"]) {
      expect(canAnswer(question, typed, [])).toBe(false);
      expect(answerLabels(question, typed, [])).toEqual([]);
    }
    expect(answerLabels(one, " \n", [0])).toEqual(["Legacy CSV"]);
    expect(canAnswer(one, "", [0])).toBe(true);
  });
}
