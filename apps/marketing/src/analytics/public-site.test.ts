import { afterEach, expect, it, vi } from "vitest";
import { installPublicSiteTracking, publicSiteAnalyticsConfig } from "./public-site";

afterEach(() => {
	vi.unstubAllGlobals();
	vi.useRealTimers();
});

class FakeElement {
	constructor(readonly href: string) {}
	closest(selector: string) {
		return selector === "a[href]" ? this : null;
	}
}

/**
 * Installs tracking on a stub page and returns a way to click a link. Like a
 * browser tab, each page copies the shared `stored` cookie when it opens and
 * writes its whole copy back on save.
 */
function openPage(pathname: string, stored: Record<string, unknown> | Error) {
	vi.useFakeTimers();
	const listeners: Record<string, (event: unknown) => void> = {};
	const target = {
		addEventListener: (name: string, fn: (event: unknown) => void) => {
			listeners[name] = fn;
		},
		removeEventListener: () => {},
	};
	vi.stubGlobal("Element", FakeElement);
	vi.stubGlobal("location", { pathname, origin: "https://zuse.sh" });
	vi.stubGlobal("document", {
		...target,
		hidden: false,
		hasFocus: () => true,
		// Another PostHog project's cookie must not be mistaken for ours.
		cookie: `ph_other_posthog=${encodeURIComponent('{"last_blog_article":"wrong"}')}`,
	});
	vi.stubGlobal("window", { ...target, setInterval, clearInterval });
	let props: Record<string, unknown> = {};
	const load = () => {
		if (stored instanceof Error) throw stored;
		props = { ...stored };
	};
	const save = (next: Record<string, unknown>) => {
		if (stored instanceof Error) throw stored;
		props = next;
		for (const key of Object.keys(stored)) delete stored[key];
		Object.assign(stored, props);
	};
	if (!(stored instanceof Error)) load();
	const capture = vi.fn();
	const stop = installPublicSiteTracking(
		{
			capture,
			register: (next) => save({ ...props, ...next }),
			register_once: (next) => save({ ...next, ...props }),
			get_property: (key) => props[key] as string | undefined,
			persistence: { load },
		},
		"website",
	);
	return {
		capture,
		stop,
		click: (href: string) => {
			vi.stubGlobal("location", { pathname, origin: "https://zuse.sh" });
			listeners.click({ target: new FakeElement(href) });
		},
	};
}

it("credits the last article read when the download is clicked elsewhere", () => {
	const stored = {};
	openPage("/blog/first-post", stored).stop();
	openPage("/blog/second-post", stored).stop();
	const page = openPage("/", stored);
	page.click("https://zuse.sh/download?platform=macos");
	page.stop();
	expect(page.capture).toHaveBeenCalledExactlyOnceWith(
		"website_download_clicked",
		{
			destination: "/download",
			download_target: "macos",
			source_article: "second-post",
			first_blog_article: "first-post",
			blog_articles_seen: "first-post,second-post",
			download_from_article: false,
			page_path: "/",
			placement: "content",
		},
		{ transport: "sendBeacon" },
	);
});

it("sends no article for a visitor who never read the blog", () => {
	const page = openPage("/", {});
	page.click("https://zuse.sh/download");
	page.stop();
	const properties = page.capture.mock.calls[0][1];
	expect(properties).not.toHaveProperty("source_article");
	expect(properties.download_from_article).toBe(false);
});

it("still counts the click when PostHog storage is unavailable", () => {
	const page = openPage("/blog/a-post", new Error("blocked"));
	page.click("https://zuse.sh/download");
	page.stop();
	expect(page.capture.mock.calls[0][1]).toMatchObject({
		source_article: "a-post",
		download_from_article: true,
	});
});

it("credits an article read in another tab while this page was open", () => {
	const stored = {};
	const home = openPage("/", stored);
	openPage("/blog/a-post", stored).stop();
	home.click("https://zuse.sh/download");
	home.stop();
	expect(home.capture.mock.calls[0][1]).toMatchObject({
		source_article: "a-post",
		first_blog_article: "a-post",
		download_from_article: false,
	});
});

it("sends through the proxy and keeps app links on PostHog", () => {
	expect(publicSiteAnalyticsConfig("https://j.zuse.sh")).toMatchObject({
		api_host: "https://j.zuse.sh",
		ui_host: "https://us.posthog.com",
	});
});
