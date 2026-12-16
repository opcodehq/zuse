import assert from "node:assert/strict";
import { test } from "node:test";
import { checkIn, describeTriggers, formatTime, friendlyError, inOrder, lastRun, shortTriggers, type Trigger, type ZapperAutomation } from "./automations-model";

const schedule = (cron: string, timezone = "UTC", onceAt: string | null = null): Trigger => ({ _tag: "schedule", cron, timezone, onceAt });
const both = (cron: string) => [describeTriggers([schedule(cron)], "UTC"), shortTriggers([schedule(cron)], "UTC")];

test("says when an automation runs", () => {
  assert.deepEqual(both("5 * * * *"), ["Every hour at :05", "Hourly"]);
  assert.deepEqual(both("0 8 * * *"), ["Every day at 08:00", "Daily 08:00"]);
  assert.deepEqual(both("0 10 * * MON"), ["Every Monday at 10:00", "Mon 10:00"]);
  assert.deepEqual(both("0 10 * * 7"), ["Every Sunday at 10:00", "Sun 10:00"]);
  assert.deepEqual(both("0 9,15 * * MON-FRI"), ["Weekdays at 09:00 and 15:00", "Weekdays"]);
  assert.deepEqual(both("0 8,12,18 * * *"), ["Every day at 08:00, 12:00 and 18:00", "Daily"]);
  assert.deepEqual(both("*/5 * * * *"), ["Every 5 minutes", "Every 5 minutes"]);
  assert.deepEqual(both("* * * * *"), ["Every minute", "Every minute"]);
  assert.deepEqual(both("0 9 1 * *"), ["Cron 0 9 1 * *", "Cron 0 9 1 * *"]);
  assert.equal(describeTriggers([schedule("0 8 * * *", "Asia/Kolkata")], "UTC"), "Every day at 08:00 (Asia/Kolkata)");
});

test("names events and joins several triggers", () => {
  assert.equal(describeTriggers([{ _tag: "github", events: ["issues", "check_run"], repositories: ["acme/api"] }, { _tag: "slack", events: ["mention"], channelIds: ["C1"] }]), "GitHub issue, check run in acme/api or Slack mentions in 1 channel");
  assert.equal(describeTriggers([{ _tag: "manual" }]), "Manual runs only");
});

test("describes a run and what failed", () => {
  const at = new Date(2026, 10, 16, 9, 0).getTime();
  assert.equal(formatTime(at), "Nov 16, 9:00 AM");
  assert.equal(lastRun({ status: "failed", createdAt: 0, finishedAt: at, error: "Timed out" }), "Failed Nov 16, 9:00 AM. Timed out");
  assert.equal(friendlyError("rpc: zapper: The computer is asleep"), "The computer is asleep");
});

test("keeps approved check-ins first", () => {
  const row = (id: string, onlyWhenNew: boolean, needsApproval = false): ZapperAutomation => ({ id, revision: 1, needsApproval, config: { name: id, prompt: "", triggers: [], enabled: true, onlyWhenNew } });
  assert.deepEqual(inOrder([row("a", false), row("written", true, true), row("check", true)]).map(r => r.id), ["check", "a", "written"]);
  assert.equal(describeTriggers(checkIn("UTC").triggers, "UTC"), "Weekdays at 09:00 and 15:00");
});
