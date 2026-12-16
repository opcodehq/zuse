import type { APIRoute } from "astro";
import { getPosts } from "@/lib/blog";
import { rssXml } from "@/lib/rss";

/** Prerendered to /rss.xml. */
export const GET: APIRoute = async () =>
	new Response(rssXml(await getPosts()), { headers: { "Content-Type": "application/rss+xml; charset=utf-8" } });
