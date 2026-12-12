import { test } from "node:test";
import assert from "node:assert/strict";
import { phoneErrorText, phoneRateLine, phoneReason, phoneRunningLine, phonesMissing, readPhoneSettings } from "./phones";

test("rate reads per hour from the per-minute price", () => {
  assert.equal(phoneRateLine({ billing: "credits", ownKeyHint: null, rateMicrosPerMinute: 90_000 }), "$5.40 an hour per phone, billed per minute from your Zuse credit");
  assert.equal(phoneRateLine({ billing: "credits", ownKeyHint: null, rateMicrosPerMinute: 100_000 }), "$6 an hour per phone, billed per minute from your Zuse credit");
});

test("own Revyl key shows only its hint", () => {
  assert.equal(phoneRateLine({ billing: "own-key", ownKeyHint: "…ab12", rateMicrosPerMinute: 90_000 }), "Billed to your Revyl account (key …ab12)");
  assert.equal(phoneRateLine({ billing: "own-key", ownKeyHint: null, rateMicrosPerMinute: 90_000 }), "Billed to your Revyl account");
});

test("running count", () => {
  assert.equal(phoneRunningLine({ running: 1, maxPhones: 3 }), "1 of 3 phones running");
  assert.equal(phoneRunningLine({ running: 0, maxPhones: 1 }), "0 of 1 phone running");
});

test("codes map to plain language", () => {
  assert.equal(phoneReason("cloud_entitlement_required"), "Cloud phones need a paid Zuse cloud plan.");
  assert.equal(phoneReason("cloud_billing_hold"), "Paused: this workspace is out of credit or reached its spending cap.");
  assert.equal(phoneReason("something_new"), "Cloud phones aren't available right now.");
  assert.equal(phoneErrorText("Cloud didn't allow this (cloud_phones_admin_required)."), "Only workspace admins can change this.");
  assert.equal(phoneErrorText("cloud_phones_key_rejected"), "Revyl didn't accept that API key.");
  assert.equal(phoneErrorText("Cloud service is unavailable. Try again."), "Cloud service is unavailable. Try again.");
});

test("only a bare not_found hides the card", () => {
  assert.equal(phonesMissing("not_found"), true);
  assert.equal(phonesMissing("cloud_phones_missing"), true);
  assert.equal(phonesMissing("Cloud didn't allow this (not_found)."), true);
  assert.equal(phonesMissing("cloud_phone_not_found"), false);
});

test("settings replies are validated", () => {
  assert.equal(readPhoneSettings(null), null);
  assert.equal(readPhoneSettings({ enabled: true, available: true, rateMicrosPerMinute: 90_000, billing: "other" }), null);
  assert.deepEqual(readPhoneSettings({ enabled: true, canManage: true, available: false, reason: "cloud_phones_disabled", billing: "credits", ownKeyHint: "", rateMicrosPerMinute: 90_000, maxPhones: 3, running: 0 }), {
    enabled: true,
    canManage: true,
    available: false,
    reason: "cloud_phones_disabled",
    billing: "credits",
    ownKeyHint: null,
    rateMicrosPerMinute: 90_000,
    maxPhones: 3,
    running: 0,
  });
});
