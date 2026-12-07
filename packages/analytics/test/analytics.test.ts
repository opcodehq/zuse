import { describe, expect, test } from "bun:test";
import { sanitizeAnalyticsEnvelope } from "../src/envelope";

describe("analytics privacy boundary", () => {
  test("strips SDK URLs, referrers, content, profiles, and unknown events", () => {
    const id = "anonymous_00000000-0000-4000-8000-000000000000";
    const result = sanitizeAnalyticsEnvelope({ event: "screen viewed", properties: {
      token: "public-ingest-key", distinct_id: id, screen: "settings",
      $current_url: "https://private.example/repo?token=secret", $referrer: "private",
      title: "private", prompt: "private", $set: { email: "private@example.com" },
    } });
    expect(result?.properties).toEqual({ token: "public-ingest-key", distinct_id: id,
      screen: "settings", analytics_schema_version: 2, $process_person_profile: false });
    expect(sanitizeAnalyticsEnvelope({ event: "$identify", properties: {} })).toBeNull();
    expect(sanitizeAnalyticsEnvelope({ event: "$autocapture", properties: {} })).toBeNull();
    expect(sanitizeAnalyticsEnvelope({ event: "screen viewed", properties: { distinct_id: "private-account" } })).toBeNull();
  });
});
