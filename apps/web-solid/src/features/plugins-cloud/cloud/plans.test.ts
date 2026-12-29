import { test } from "node:test";
import assert from "node:assert/strict";
import { CLOUD_OFFER, CLOUD_TRIAL_OFFER, cloudSubscribed } from "./money";
import { holdNotice, tierOf, allowanceLine, cloudErrorText, extraLine, meterLine, offerAllowance, offerMachines, planRoute, readCatalog, trialCopy, trialLine, unlimitedCard, unlimitedState, vcpuHoursLabel } from "./plans";

test("all plans support Large and show vCPU-hour allowances", () => {
  const catalog = readCatalog(null);
  assert.deepEqual(catalog.plans.map(plan => [plan.priceMicros, offerAllowance(plan), offerMachines(plan)]), [
    [20_000_000, "160 vCPU-hours", "Computers up to 8 vCPU / 32 GB"],
    [50_000_000, "400 vCPU-hours", "Computers up to 8 vCPU / 32 GB"],
    [100_000_000, "800 vCPU-hours", "Computers up to 8 vCPU / 32 GB"],
    [200_000_000, "1,600 vCPU-hours", "Computers up to 8 vCPU / 32 GB"],
  ]);
  assert.equal(catalog.trialAvailable, false);
  assert.match(trialCopy(catalog), /\$1 for a week — 8 vCPU-hours on Standard or Large, then \$20\/month for 160 vCPU-hours/);
});

test("higher Max subscriptions are distinct and never offered a lower Max tier as an upgrade", () => {
  for (const multiplier of [2, 4]) {
    const id = `cloud-max-${multiplier}x`;
    const plan = readCatalog(null).plans.find(p => p.planId === id)!;
    assert.equal(plan.name, `Cloud Max ${multiplier}x`);
    assert.equal(plan.offerId, `${id}-v1`);
    assert.equal(plan.priceMicros * 60 / plan.includedMachineMinutes, 125_000);
    assert.equal(plan.payAsYouGo, true);
    assert.equal(tierOf(plan.planId), id);
    assert.equal(cloudSubscribed({ entitlements: [{ offerId: plan.offerId, status: "active" }] }, 0), true);
    assert.deepEqual(holdNotice({ planId: plan.planId, usageHold: true, holdReason: "cap-reached", overageCapMicros: 25_000_000, renewsAt: 0 })?.actions, ["raise-cap"]);
  }
});

test("paid tier changes use the portal, but first purchases and paying during the first week use checkout", () => {
  for (const { offerId } of readCatalog(null).plans) {
    assert.equal(planRoute(true, false, offerId), "portal");
    assert.equal(planRoute(false, false, offerId), "checkout");
    assert.equal(planRoute(true, true, offerId), offerId === CLOUD_OFFER ? "checkout" : "portal");
  }
  assert.equal(planRoute(false, false, CLOUD_TRIAL_OFFER), "checkout");
});

test("existing period still displays the allowance returned by billing", () => {
  assert.equal(allowanceLine({ includedMachineMinutes: 33_600 }), "560 vCPU-hours included");
});

test("usage and overage amounts convert from machine minutes only for display", () => {
  assert.equal(meterLine({ usedMachineMinutes: 30, includedMachineMinutes: 9600, remainingMachineMinutes: 9570 }), "0.5 of 160 vCPU-hours used · 159.5 left");
  assert.equal(trialLine({ remainingMachineMinutes: 240, includedMachineMinutes: 480, trialEndsAt: null, usageHold: false }), "Paid. Your first week is on · 4 of 8 vCPU-hours left");
  assert.equal(trialLine({ remainingMachineMinutes: 0, includedMachineMinutes: 480, trialEndsAt: null, usageHold: true }), "First week · 0 of 8 vCPU-hours left");
  assert.equal(extraLine({ extraMachineMinutes: 2880, extraChargeMicros: 6_000_000, payAsYouGo: true, overageCapMicros: 25_000_000 }), "48 vCPU-hours extra this month ($6) · cap $25");
  for (const minutes of [59.9, 60, 60.1]) assert.equal(vcpuHoursLabel(minutes), "1 vCPU-hour");
  assert.equal(vcpuHoursLabel(60.6), "1.01 vCPU-hours");
  assert.equal(vcpuHoursLabel(1), "0.02 vCPU-hours");
  assert.equal(vcpuHoursLabel(0.1), "<0.01 vCPU-hours");
});

test("both size error codes show a generic unavailable message", () => {
  for (const code of ["cloud_size_not_available", "cloud_size_requires_cloud_max"]) {
    assert.equal(cloudErrorText(`Error: ${code}`), "This computer size is unavailable. Check your Cloud subscription in Billing.");
  }
});

test("the unlimited add-on card shows only what the server offers", () => {
  const base = { plans: [], trialAvailable: false, trialDays: 7, trialPriceMicros: 1_000_000, trialMachineMinutes: 480, enterpriseContactUrl: "mailto:a@example.invalid" };
  const offered = readCatalog({ catalog: { ...base, unlimited: { offerId: "boundless-max-v1", priceMicros: 209_000_000, available: true } } });
  assert.deepEqual(unlimitedCard(offered, true), { kind: "offer", offerId: "boundless-max-v1", priceMicros: 209_000_000 });
  assert.equal(unlimitedCard(offered, false), null, "no cloud plan, no add-on");
  assert.equal(unlimitedCard(offered, null), null);
  const unsold = readCatalog({ catalog: { ...base, unlimited: { offerId: "boundless-max-v1", priceMicros: 209_000_000, available: false } } });
  assert.equal(unlimitedCard(unsold, true), null);
  // The current production server sends no `unlimited`.
  assert.equal(unlimitedCard(readCatalog({ catalog: base }), true), null);
  assert.equal(unlimitedCard(readCatalog(null), true), null);
});

test("a subscribed add-on shows its state and Manage", () => {
  const base = { plans: [], trialAvailable: false, trialDays: 7, trialPriceMicros: 1_000_000, trialMachineMinutes: 480, enterpriseContactUrl: "mailto:a@example.invalid" };
  const read = (status: string) =>
    readCatalog({ catalog: { ...base, unlimited: { offerId: "boundless-max-v1", priceMicros: 209_000_000, available: false, subscription: { status, until: Date.UTC(2027, 0, 20, 12) } } } });
  assert.deepEqual(unlimitedCard(read("canceling"), false), { kind: "subscribed", status: "canceling", until: Date.UTC(2027, 0, 20, 12) });
  assert.deepEqual(unlimitedState("canceling", Date.UTC(2027, 0, 20, 12), "en-US"), { label: "Canceling", tone: "warn", line: "Ends Jan 20" });
  assert.deepEqual(unlimitedState("active", Date.UTC(2027, 0, 20, 12), "en-US"), { label: "Active", tone: "ok", line: "Renews Jan 20" });
  assert.equal(unlimitedState("suspended", 0).label, "Suspended");
  assert.equal(unlimitedCard(read("paused-for-lunch"), true), null, "an unknown state hides the card");
});
