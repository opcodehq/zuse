import { test } from "node:test";
import assert from "node:assert/strict";
import { answerLabels, canAnswer, choose } from "./question-answer";

const options = ["Legacy CSV", "JSON API"];
// Every built-in agent's question is marked multiline; a plain one behaves the same.
for (const multiline of [true, false]) {
  const kind = multiline ? "multiline" : "plain";
  const one = { options, multiline };
  const many = { options, multiline, multiSelect: true };

  test(`${kind}: clicking an option answers with that option`, () => {
    const click = choose(one, "", [], 1);
    assert.deepEqual(click, { picked: [1], answers: true });
    assert.deepEqual(answerLabels(one, "", click.picked), ["JSON API"]);
  });

  test(`${kind}: several options are picked, unpicked and sent together`, () => {
    let picked = choose(many, "", [], 1).picked;
    picked = choose(many, "", picked, 0).picked;
    assert.deepEqual(answerLabels(many, "", picked), ["JSON API", "Legacy CSV"]);
    const click = choose(many, "", picked, 1);
    assert.deepEqual(click, { picked: [0], answers: false });
    assert.deepEqual(answerLabels(many, "", click.picked), ["Legacy CSV"]);
  });

  test(`${kind}: typed text joins the ticked options of a choose-all question, exactly as typed`, () => {
    assert.deepEqual(answerLabels(many, " and XML ", [1, 0]), ["JSON API", "Legacy CSV", " and XML "]);
    assert.deepEqual(answerLabels(many, " and XML ", []), [" and XML "]);
    assert.deepEqual(answerLabels(many, "JSON API", [1]), ["JSON API"]);
  });

  test(`${kind}: typed text wins over a single choice, exactly as typed`, () => {
    assert.deepEqual(answerLabels(one, "  both,\n in turn ", [0]), ["  both,\n in turn "]);
    assert.deepEqual(choose(one, "both", [], 0), { picked: [0], answers: false });
  });

  test(`${kind}: nothing typed and nothing picked cannot be sent`, () => {
    for (const question of [one, many, { options: [], multiline }]) for (const typed of ["", " \n"]) {
      assert.deepEqual(canAnswer(question, typed, []), false);
      assert.deepEqual(answerLabels(question, typed, []), []);
    }
    assert.deepEqual(answerLabels(one, " \n", [0]), ["Legacy CSV"]);
    assert.deepEqual(canAnswer(one, "", [0]), true);
  });

  test(`${kind}: a file alone is an answer`, () => {
    for (const question of [one, many, { options: [], multiline }]) assert.deepEqual(canAnswer(question, "", [], 1), true);
  });
}
