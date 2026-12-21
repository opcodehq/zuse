import { type CollectionEntry, getCollection } from "astro:content";

export type FeaturePost = CollectionEntry<"features">;

export const FEATURE_CATEGORY_LABELS: Record<FeaturePost["data"]["category"], string> = {
	Feature: "Feature",
	Release: "Release",
};

/** Every feature or release post, newest first. */
export async function getFeatures(): Promise<FeaturePost[]> {
	const posts = await getCollection("features");
	return posts.toSorted((a, b) => b.data.date.getTime() - a.data.date.getTime());
}
