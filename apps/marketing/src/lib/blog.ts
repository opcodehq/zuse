import { type CollectionEntry, getCollection } from "astro:content";

export type Post = CollectionEntry<"blog">;

export const CATEGORY_LABELS: Record<Post["data"]["category"], string> = {
	Guide: "Guide",
	Note: "Engineering note",
	News: "News",
};

/** Every post, newest first. */
export async function getPosts(): Promise<Post[]> {
	const posts = await getCollection("blog");
	return posts.toSorted((a, b) => b.data.date.getTime() - a.data.date.getTime());
}

/**
 * "Keep reading": curated `related` slugs first, in order, then the newest
 * posts in the same category, so older posts never end up orphaned.
 */
export function relatedPosts(current: Post, posts: Post[], limit = 3): Post[] {
	const others = posts.filter((p) => p.id !== current.id);
	const curated = (current.data.related ?? []).flatMap((slug) => {
		const match = others.find((p) => p.id === slug);
		return match ? [match] : [];
	});
	const fallback = others
		.filter((p) => !curated.includes(p))
		.toSorted((a, b) => {
			const relevance =
				Number(b.data.category === current.data.category) -
				Number(a.data.category === current.data.category);
			return relevance || b.data.date.getTime() - a.data.date.getTime();
		});
	return [...curated, ...fallback].slice(0, limit);
}

export const formatDate = (date: Date) =>
	date.toLocaleDateString("en", { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" });
