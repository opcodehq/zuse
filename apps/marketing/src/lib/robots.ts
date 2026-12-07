import { siteConfig } from "@/lib/seo";

/** robots.txt, in the format the previous site generated. */
export function robotsText(origin: string = siteConfig.url): string {
	return `User-Agent: *\nAllow: /\nDisallow: /api/\n\nHost: ${origin}\nSitemap: ${origin}/sitemap.xml\n`;
}
