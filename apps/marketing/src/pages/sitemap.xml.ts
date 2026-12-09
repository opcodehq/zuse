import type { APIRoute } from "astro";
import { getPosts } from "@/lib/blog";
import { getReleases } from "@/lib/changelog";
import { sitemapEntries, sitemapXml } from "@/lib/sitemap";

/** Prerendered to /sitemap.xml. */
export const GET: APIRoute = async () =>
	new Response(sitemapXml(sitemapEntries(await getPosts(), getReleases())), {
		headers: { "Content-Type": "application/xml" },
	});
