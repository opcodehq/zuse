import { test } from "node:test";
import assert from "node:assert/strict";
import { addedNotice, appendCommand, environmentFields, environmentRecipe, needsSecret, parseEnv, recipeSummary, serviceProblem, skippedLabel, variableProblem } from "./environment-model";

const empty = { version: 1, scripts: {}, startup: [], environment: {}, secretBindings: [], setupTimeoutSeconds: 900 };

test("parses a pasted .env", () => {
  const parsed = parseEnv("# comment\n\nexport DATABASE_URL=\"postgres://a=b\"\nnope\n1BAD=x\nA=1\r\nB='two'\nA=3\nEMPTY=");
  assert.deepEqual(parsed, { rows: [["DATABASE_URL", "postgres://a=b"], ["B", "two"], ["A", "3"], ["EMPTY", ""]], skipped: [4, 5] });
  assert.equal(skippedLabel(parsed.skipped), "Skipping lines 4, 5 (not NAME=value)");
  assert.deepEqual(parseEnv("A=\""), { rows: [["A", "\""]], skipped: [] });
});
test("saves only what the server takes and keeps what this page doesn't edit", () => {
  const saved = { ...empty, setupTimeoutSeconds: 600, scripts: { initialize: "npm ci", refresh: "x" } };
  assert.deepEqual(environmentRecipe(saved, { ...environmentFields(saved), refresh: "  " }), { ...saved, scripts: { initialize: "npm ci" } });
  assert.equal(variableProblem("NODE_ENV", "production"), null);
  assert.ok(variableProblem("node_env", "x"));
  assert.ok(variableProblem("NPM_TOKEN", "x"));
  assert.ok(needsSecret("MY_API_KEY") && !needsSecret("KEYBOARD"));
});
test("services", () => {
  assert.equal(serviceProblem({ name: "web", port: "3000", command: "pnpm dev" }, []), null);
  assert.equal(serviceProblem({ name: "web", port: "", command: "pnpm dev" }, []), null);
  assert.match(serviceProblem({ name: "web", port: "70000", command: "x" }, [])!, /port/);
  assert.match(serviceProblem({ name: "web", port: "", command: "x" }, [{ name: "web", command: "y" }])!, /unique/);
});
test("copy", () => {
  assert.equal(appendCommand("npm ci\n", " apt install jq "), "npm ci\napt install jq");
  assert.equal(appendCommand("npm ci", "  "), null);
  assert.equal(recipeSummary(empty), "Empty");
  assert.equal(recipeSummary({ ...empty, scripts: { initialize: "a" }, startup: [{ name: "a", command: "b" }], environment: { A: "1", B: "2" } }), "Install · 1 service · 2 variables");
  assert.equal(addedNotice(1), "Added 1 variable. Save changes to use them on new computers.");
});
