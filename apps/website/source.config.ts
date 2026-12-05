import { pageSchema } from "fumadocs-core/source/schema";
import { defineCollections, defineConfig } from "fumadocs-mdx/config";
import { z } from "zod";

const blogMetadataSchema = pageSchema.extend({
	seoTitle: z.string().max(53).optional(),
	date: z.coerce.date(),
	updated: z.coerce.date().optional(),
	category: z.enum(["Guide", "Note", "News"]).default("Note"),
	timeToRead: z.string(),
	authorName: z.string(),
	authorRole: z.string(),
	authorAvatar: z.string(),
	previewImage: z.string().optional(),
	/**
	 * Absolute URL of the page that holds the canonical version of this post
	 * (for example its guide on docs.zuse.sh). Search engines are told to index
	 * that URL; the post stays readable here but leaves the sitemap.
	 */
	canonicalUrl: z.url().optional(),
	related: z.array(z.string()).max(3).optional(),
	labels: z.array(z.object({ name: z.string(), hex: z.string() })).optional(),
	faq: z
		.array(z.object({ q: z.string().min(1), a: z.string().min(1) }))
		.max(12)
		.optional(),
});

export type BlogMetadata = z.infer<typeof blogMetadataSchema>;

export const blogPosts = defineCollections({
	type: "doc",
	dir: "content/blog",
	schema: blogMetadataSchema,
});

/** Chinese translations of selected posts; same slugs and schema as content/blog. */
export const blogPostsZhHans = defineCollections({
	type: "doc",
	dir: "content/blog-zh-Hans",
	schema: blogMetadataSchema,
});

export const blogPostsZhHant = defineCollections({
	type: "doc",
	dir: "content/blog-zh-Hant",
	schema: blogMetadataSchema,
});

export default defineConfig();
