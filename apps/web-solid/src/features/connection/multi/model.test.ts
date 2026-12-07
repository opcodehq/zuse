import { test } from "node:test";
import assert from "node:assert/strict";
import { recipeKey, validRecipe, type Recipe } from "./model";

test("saved recipes fence controller depth and carry public metadata instead of pairing capabilities", () => {
  const paired: Recipe = { kind: "paired", pairId: "a".repeat(32) };
  const target = { environmentId: "server", expectedSubject: "account", label: "Server" };
  const account: Recipe = { kind: "account", target, controller: paired };
  assert.equal(validRecipe(account), true);
  assert.equal(recipeKey(account), "account:account:server");
  assert.equal(JSON.stringify(account).includes("#pair="), false);
  assert.equal(validRecipe({ kind: "paired", pairId: "bad" }), false);
  assert.equal(validRecipe({ ...account, target: { ...target, expectedSubject: "" } }), false);
  let chain: Recipe = account;
  for (let index = 0; index < 4; index++) chain = { kind: "account", target, controller: chain };
  assert.equal(validRecipe(chain), false);
});
