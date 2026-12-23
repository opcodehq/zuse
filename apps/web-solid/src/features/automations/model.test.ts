import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { describeTriggers } from "@/features/interns/automations-model";
import { namesIssue } from "@/features/composer/issue-reference";
import { connectTarget, formErrors, fromTemplate, newConfig, newTrigger, statusText, type Automation, type IssueTrigger } from "./model";

const agent = { harness: "claude-code", sandbox: "workspace-write" };
const row = (patch: Partial<Automation>): Automation => ({ id: "a", revision: 1, config: { ...newConfig("p", agent), name: "A", prompt: "B" }, ...patch });

describe("issue triggers", () => {
  test("read as a sentence", () => {
    assert.equal(describeTriggers([{ ...(newTrigger("jira") as IssueTrigger), events: ["assigned", "status"], statuses: ["To Do"], projects: ["WEB"] }]), "Jira issue assigned to me or moved to To Do in WEB");
    assert.equal(describeTriggers([{ ...(newTrigger("linear") as IssueTrigger), events: ["labeled"], labels: ["bug", "agent"] }]), "Linear issue labelled bug or agent");
  });
  test("comment on the issue unless turned off", () => {
    assert.equal((newTrigger("jira") as IssueTrigger).comment, true);
  });
  test("need the labels or statuses they wait for", () => {
    const config = { ...newConfig("p", agent), name: "A", prompt: "B" };
    const trigger = newTrigger("linear") as IssueTrigger;
    assert.deepEqual(formErrors({ ...config, triggers: [trigger] }), {});
    assert.match(formErrors({ ...config, triggers: [{ ...trigger, events: ["labeled"] }] })["trigger-0"]!, /labels/);
    assert.match(formErrors({ ...config, triggers: [{ ...trigger, events: ["status"] }] })["trigger-0"]!, /statuses/);
    assert.match(formErrors({ ...config, triggers: [{ ...trigger, events: [] }] })["trigger-0"]!, /event/);
  });
  test("a template keeps its trigger and copies it", () => {
    const template = { id: "t", name: "N", description: "D", category: "C", integrations: ["Jira"], trigger: newTrigger("jira"), prompt: "P", action: "new_session" };
    const config = fromTemplate(template, "p", agent);
    assert.deepEqual(config.triggers, [template.trigger]);
    assert.notEqual(config.triggers[0], template.trigger);
  });
});
test("a signed-out tracker asks for attention and names what to connect", () => {
  const broken = row({ problem: "Jira needs you to sign in again. Ask for it in a chat to reconnect it." });
  assert.equal(statusText(broken), "Needs attention");
  assert.equal(connectTarget(broken), "Jira");
  assert.equal(connectTarget(row({ problem: "Couldn't reach Jira." })), null);
  assert.equal(connectTarget({ ...broken, config: { ...broken.config, enabled: false } }), null);
});
test("only a pasted issue link or key attaches an issue", () => {
  for (const text of ["WEB-7", " https://linear.app/acme/issue/ENG-1/slow-page ", "https://acme.atlassian.net/browse/WEB-7", "https://acme.atlassian.net/jira/boards/1?selectedIssue=WEB-7"]) assert.equal(namesIssue(text), true);
  for (const text of ["fix WEB-7", "web-7", "https://example.com/browse/WEB-7", "https://acme.atlassian.net/wiki/home", ""]) assert.equal(namesIssue(text), false);
});
