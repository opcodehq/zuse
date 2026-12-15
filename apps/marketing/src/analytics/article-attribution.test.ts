import { describe, expect, it } from "vitest";
import {
	articleAttribution,
	blogArticleSlug,
	readPostHogCookie,
	rememberBlogArticle,
} from "./article-attribution";
import { classifyPublicLink } from "./public-site";

describe("blogArticleSlug", () => {
	it("reads English and localized article paths", () => {
		expect(blogArticleSlug("/blog/paradev-vs-zuse")).toBe("paradev-vs-zuse");
		expect(blogArticleSlug("/blog/paradev-vs-zuse/")).toBe("paradev-vs-zuse");
		expect(blogArticleSlug("/zh-Hans/blog/free-codex-alternatives")).toBe(
			"free-codex-alternatives",
		);
	});
	it("ignores the blog index and other pages", () => {
		for (const path of ["/", "/blog", "/blog/", "/download", "/blog/a/b", "/pricing"])
			expect(blogArticleSlug(path)).toBeNull();
	});
});

describe("rememberBlogArticle", () => {
	const fakeSdk = () => {
		const store: Record<string, unknown> = {};
		return {
			store,
			register(props: Record<string, unknown>) {
				Object.assign(store, props);
			},
			register_once(props: Record<string, unknown>) {
				for (const [k, v] of Object.entries(props)) if (!(k in store)) store[k] = v;
			},
			get_property(key: string) {
				return store[key];
			},
		};
	};
	it("keeps the first article and updates the last one read", () => {
		const sdk = fakeSdk();
		expect(rememberBlogArticle(sdk, "/blog/parallel-code-vs-zuse")).toBe(
			"parallel-code-vs-zuse",
		);
		rememberBlogArticle(sdk, "/pricing");
		rememberBlogArticle(sdk, "/blog/paradev-vs-zuse");
		rememberBlogArticle(sdk, "/blog/paradev-vs-zuse");
		expect(sdk.store).toEqual({
			first_blog_article: "parallel-code-vs-zuse",
			last_blog_article: "paradev-vs-zuse",
			blog_articles_seen: "parallel-code-vs-zuse,paradev-vs-zuse",
		});
	});
});

describe("articleAttribution", () => {
	it("maps stored values to download properties and drops junk", () => {
		expect(
			articleAttribution({
				first_blog_article: "a-post",
				last_blog_article: "b-post",
				blog_articles_seen: "a-post,b-post",
			}),
		).toEqual({
			source_article: "b-post",
			first_blog_article: "a-post",
			blog_articles_seen: "a-post,b-post",
		});
		expect(articleAttribution({ last_blog_article: "<script>" })).toEqual({});
		expect(articleAttribution(null)).toEqual({});
	});
	it("reads the PostHog cookie", () => {
		const cookie =
			"other=1; ph_k1_posthog=" +
			encodeURIComponent(
				JSON.stringify({ distinct_id: "x", last_blog_article: "b-post" }),
			);
		expect(readPostHogCookie(cookie, "k1")?.last_blog_article).toBe("b-post");
		expect(readPostHogCookie(cookie, "other-key")).toBeNull();
		expect(readPostHogCookie("ph_k1_posthog=%bad", "k1")).toBeNull();
	});
});

describe("download link classification", () => {
	const origin = "https://zuse.sh";
	it("counts Zuse App Store clicks as iOS downloads", () => {
		expect(
			classifyPublicLink("https://apps.apple.com/app/id6810182019", origin, "website"),
		).toEqual({
			event: "website_download_clicked",
			properties: { destination: "app_store", download_target: "ios" },
		});
		expect(
			classifyPublicLink(
				"https://apps.apple.com/us/app/claude-by-anthropic/id6473753684",
				origin,
				"website",
			),
		).toBeNull();
	});
	it("still counts /download links", () => {
		expect(
			classifyPublicLink("/download?platform=windows", origin, "website"),
		).toMatchObject({
			event: "website_download_clicked",
			properties: { download_target: "windows" },
		});
	});
});
