import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { describeTriggers } from "@/features/interns/automations-model";
import { mayNameIssue } from "@/features/composer/issue-reference";
import { addTrigger, attention, connectTarget, scheduleOf, setSchedule, formErrors, fromTemplate, newConfig, newTrigger, statusText, type Automation, type IssueTrigger } from "./model";

const agent = { harness: "claude-code", sandbox: "workspace-write" };
const row = (patch: Partial<Automation>): Automation => ({ id: "a", revision: 1, config: { ...newConfig("p", agent), name: "A", prompt: "B" }, ...patch });

describe("issue triggers", () => {
  test("read as a sentence", () => {
    assert.equal(describeTriggers([{ ...(newTrigger("jira") as IssueTrigger), events: ["assigned", "status"], statuses: ["To Do"], projects: ["WEB"] }]), "Jira issue assigned to me or moved to To Do in WEB");
    assert.equal(describeTriggers([{ ...(newTrigger("linear") as IssueTrigger), events: ["labeled", "status"], labels: [], statuses: [] }]), "Linear issue labeled or moved to a status");
    assert.equal(describeTriggers([{ ...(newTrigger("linear") as IssueTrigger), events: ["labeled"], labels: ["bug", "agent"] }]), "Linear issue labeled bug or agent");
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
  const broken = row({ problem: "Any words.", problemAccount: "jira" });
  broken.config.enabled = true;
  assert.equal(attention(broken), "Any words.");
  assert.equal(statusText(broken), "Needs attention");
  assert.equal(connectTarget(broken), "Jira");
  assert.equal(connectTarget({ ...broken, problem: "Jira isn't connected.", problemAccount: null }), null);
  assert.equal(connectTarget({ ...broken, config: { ...broken.config, enabled: false } }), null);
});
test("prose is never sent to the engine as an issue", () => {
  for (const text of ["WEB-7", " https://linear.app/acme/issue/ENG-1/slow-page ", "https://acme.atlassian.net/browse/WEB-7"]) assert.equal(mayNameIssue(text), true);
  for (const text of ["fix WEB-7", "web-7", "https://example.com/pricing", ""]) assert.equal(mayNameIssue(text), false);
});
test("the Add menu makes a trigger that waits for what was picked", () => {
  assert.deepEqual((addTrigger("linear", "status") as IssueTrigger).events, ["status"]);
  const weekly = addTrigger("schedule", "weekly") as Extract<ReturnType<typeof addTrigger>, { _tag: "schedule" }>;
  assert.equal(weekly.cron, "0 9 * * 1");
  setSchedule(weekly, "weekly", { day: 5, hour: 14, minute: 30 });
  assert.equal(weekly.cron, "30 14 * * 5");
  setSchedule(weekly, "once");
  assert.equal(scheduleOf(weekly).kind, "once");
  setSchedule(weekly, "daily");
  assert.deepEqual([weekly.cron, weekly.onceAt], ["30 14 * * *", null]);
});
test("limits have to be numbers the engine takes", () => {
  const config = { ...newConfig("p", agent), name: "A", prompt: "B" };
  assert.match(formErrors({ ...config, rateLimit: { count: 0, windowSeconds: 60 } }).rateLimit!, /10,000/);
  assert.match(formErrors({ ...config, queue: { enabled: true, maxConcurrency: NaN } }).queue!, /20/);
});
