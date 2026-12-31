/**
 * Remembers which tagged link (`?utm_source=…`) brought a visitor, so a paid
 * plan can be credited to it. Checkout returns to Zuse's API on another
 * `zuse.sh` host, which reads this cookie
 * (`crates/cloud/src/billing/campaigns.rs`).
 */
const COOKIE = "zuse_campaign";
const MAX_AGE_SECONDS = 90 * 24 * 60 * 60;
const LABELS = ["source", "medium", "campaign", "content"] as const;

/**
 * A campaign label in the one form that is kept: short, lower case and plain.
 * Anything else, such as an email address a mailing tool put there, is dropped.
 */
export function campaignLabel(value: unknown): string | null {
	if (typeof value !== "string") return null;
	const label = value.trim().toLowerCase().replace(/\s+/g, "-");
	return /^[a-z0-9._-]{1,64}$/.test(label) ? label : null;
}

/** The cookie to set for a page address, or null when it isn't a tagged link. */
export function campaignCookie(href: string, now: number): string | null {
	const url = new URL(href);
	const labels = LABELS.flatMap((name) => {
		const label = campaignLabel(url.searchParams.get(`utm_${name}`));
		return label ? [`${name}=${label}`] : [];
	});
	if (!labels[0]?.startsWith("source=")) return null;
	const ours = url.hostname === "zuse.sh" || url.hostname.endsWith(".zuse.sh");
	return [
		`${COOKIE}=${[...labels, `at=${now}`].join("&")}`,
		"Path=/",
		`Max-Age=${MAX_AGE_SECONDS}`,
		"SameSite=Lax",
		...(ours ? ["Domain=zuse.sh", "Secure"] : []),
	].join("; ");
}

export function rememberCampaign(): void {
	const cookie = campaignCookie(location.href, Date.now());
	if (cookie) document.cookie = cookie;
}
