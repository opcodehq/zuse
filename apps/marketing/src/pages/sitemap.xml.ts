import type { APIRoute } from "astro";
import { getPosts } from "@/lib/blog";
import { getReleases } from "@/lib/changelog";
import { getFeatures } from "@/lib/features";
import { sitemapEntries, sitemapXml } from "@/lib/sitemap";

/** Prerendered to /sitemap.xml. */
export const GET: APIRoute = async () =>
	new Response(sitemapXml(sitemapEntries(await getPosts(), getReleases(), await getFeatures())), {
		headers: { "Content-Type": "application/xml" },
	});
