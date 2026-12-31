import { expect, it } from "vitest";
import type { CaptureResult } from "posthog-js";
import { campaignCookie } from "./campaign";
import { sanitizePublicSiteEvent } from "./public-site";

const TAGGED =
	"https://www.zuse.sh/pricing?utm_source=Google&utm_medium=cpc&utm_campaign=Cloud%20Launch&utm_content=me%40example.com&utm_term=secret&gclid=abc123&twclid=abc123&rdt_cid=abc123";

// The API reads exactly this (crates/cloud/src/billing/campaigns.rs).
it("keeps plain campaign labels, never click ids, search terms or addresses", () => {
	expect(campaignCookie(TAGGED, 1_800_000_000_000)).toBe(
		"zuse_campaign=source=google&medium=cpc&campaign=cloud-launch&at=1800000000000; Path=/; Max-Age=7776000; SameSite=Lax; Domain=zuse.sh; Secure",
	);
	expect(campaignCookie("https://www.zuse.sh/?gclid=abc123", 1)).toBeNull();

	const properties = Object.fromEntries(new URL(TAGGED).searchParams);
	const event = { event: "$pageview", properties } as unknown as CaptureResult;
	expect(sanitizePublicSiteEvent(event)?.properties).toEqual({
		utm_source: "google",
		utm_medium: "cpc",
		utm_campaign: "cloud-launch",
		surface: "website",
		analytics_schema_version: 2,
	});
});
