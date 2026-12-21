import { glob } from "astro/loaders";
import { defineCollection } from "astro:content";
import { z } from "astro/zod";

const postSchema = z.object({
	title: z.string(),
	description: z.string(),
	seoTitle: z.string().max(53).optional(),
	date: z.coerce.date(),
	updated: z.coerce.date().optional(),
	category: z.enum(["Guide", "Note", "News"]).default("Note"),
	timeToRead: z.string(),
	authorName: z.string(),
	authorRole: z.string(),
	authorAvatar: z.string(),
	/** The canonical copy of this post, when it lives elsewhere (docs.zuse.sh). */
	canonicalUrl: z.url().optional(),
	related: z.array(z.string()).max(3).optional(),
	labels: z.array(z.object({ name: z.string(), hex: z.string() })).optional(),
	faq: z
		.array(z.object({ q: z.string().min(1), a: z.string().min(1) }))
		.max(12)
		.optional(),
});

const featureSchema = postSchema.extend({
	category: z.enum(["Feature", "Release"]).default("Feature"),
});

const blog = defineCollection({
	loader: glob({ pattern: "*.mdx", base: "./src/content/blog" }),
	schema: postSchema,
});

const features = defineCollection({
	loader: glob({ pattern: "*.mdx", base: "./src/content/features" }),
	schema: featureSchema,
});

/** Translations of English posts; same schema, same slugs (see CHINESE_BLOG_SLUGS). */
const blogZhHans = defineCollection({
	loader: glob({ pattern: "*.mdx", base: "./src/content/blog-zh-Hans" }),
	schema: postSchema,
});

const blogZhHant = defineCollection({
	loader: glob({ pattern: "*.mdx", base: "./src/content/blog-zh-Hant" }),
	schema: postSchema,
});

export const collections = { blog, blogZhHans, blogZhHant, features };
