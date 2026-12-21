import { readdirSync, readFileSync } from "node:fs";

/**
 * The real Journal frontmatter, read without the Astro content layer so tests
 * can stand in for `getCollection("blog")`. Only the fields the machine routes
 * use; the posts write them as double-quoted YAML strings.
 */
export function readFeaturePosts() {
	const dir = new URL("../../content/features/", import.meta.url);
	return readdirSync(dir)
		.filter((file) => file.endsWith(".mdx"))
		.map((file) => {
			const source = readFileSync(new URL(file, dir), "utf8");
			const frontmatter = source.split(/^---$/m)[1] ?? "";
			const field = (name: string) => {
				const match = new RegExp(`^${name}:\\s*(".*")\\s*$`, "m").exec(frontmatter);
				return match ? (JSON.parse(match[1]) as string) : undefined;
			};
			const updated = field("updated");
			return {
				id: file.replace(/\.mdx$/, ""),
				body: source.slice(source.indexOf("\n---\n", 3) + 5),
				collection: "features" as const,
				data: {
					title: field("title") ?? "",
					description: field("description") ?? "",
					authorName: field("authorName") ?? "",
					date: new Date(field("date") ?? ""),
					updated: updated ? new Date(updated) : undefined,
					canonicalUrl: field("canonicalUrl"),
					category: (field("category") ?? "Feature") as "Feature" | "Release",
				},
			};
		});
}

export function readBlogPosts() {
	const dir = new URL("../../content/blog/", import.meta.url);
	return readdirSync(dir)
		.filter((file) => file.endsWith(".mdx"))
		.map((file) => {
			const source = readFileSync(new URL(file, dir), "utf8");
			const frontmatter = source.split(/^---$/m)[1] ?? "";
			const field = (name: string) => {
				const match = new RegExp(`^${name}:\\s*(".*")\\s*$`, "m").exec(frontmatter);
				return match ? (JSON.parse(match[1]) as string) : undefined;
			};
			const updated = field("updated");
			return {
				id: file.replace(/\.mdx$/, ""),
				body: source.slice(source.indexOf("\n---\n", 3) + 5),
				collection: "blog" as const,
				data: {
					title: field("title") ?? "",
					description: field("description") ?? "",
					authorName: field("authorName") ?? "",
					date: new Date(field("date") ?? ""),
					updated: updated ? new Date(updated) : undefined,
					canonicalUrl: field("canonicalUrl"),
					category: (field("category") ?? "Note") as "Guide" | "Note" | "News",
				},
			};
		});
}
