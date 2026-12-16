import { escapeXml } from "@/lib/sitemap";
import { siteConfig } from "@/lib/seo";

export interface RssPost {
	id: string;
	data: { title: string; description: string; date: Date; canonicalUrl?: string };
}

/** The Journal as RSS 2.0, in the order given. Posts whose canonical lives elsewhere are left out. */
export function rssXml(posts: readonly RssPost[]): string {
	const items = posts
		.filter((post) => !post.data.canonicalUrl)
		.map(({ id, data }) => {
			const url = escapeXml(`${siteConfig.url}/blog/${id}`);
			return `<item>
<title>${escapeXml(data.title)}</title>
<link>${url}</link>
<guid>${url}</guid>
<description>${escapeXml(data.description)}</description>
<pubDate>${data.date.toUTCString()}</pubDate>
</item>`;
		})
		.join("\n");
	return `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:atom="http://www.w3.org/2005/Atom">
<channel>
<title>Zuse blog</title>
<link>${siteConfig.url}/blog</link>
<description>Guides, comparisons and engineering notes on running coding agents.</description>
<language>en</language>
<atom:link href="${siteConfig.url}/rss.xml" rel="self" type="application/rss+xml" />
${items}
</channel>
</rss>
`;
}
