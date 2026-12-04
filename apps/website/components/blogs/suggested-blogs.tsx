import Link from "next/link";
import { type BlogCopyLocale, blogCopy } from "@/lib/blog-copy";
import { getRelatedPosts } from "@/lib/blog-related";
import { type BlogPage, blog } from "@/lib/source";

export const SuggestedBlogs = ({
	currentUrl,
	locale = "en",
	pages = blog.getPages(),
	basePath = "/blog",
}: {
	currentUrl: string;
	locale?: BlogCopyLocale;
	/** Posts to choose from; translated pages pass their own language's posts. */
	pages?: BlogPage[];
	basePath?: string;
}) => {
	const copy = blogCopy(locale);
	const posts = getRelatedPosts(currentUrl, pages, undefined, basePath);

	return (
		<section aria-labelledby="related-heading" className="journal-related">
			<div className="mb-7 flex items-center justify-between gap-4">
				<h2 id="related-heading" className="text-2xl">
					{copy.keepReading}
				</h2>
				<Link
					href="/blog"
					className="text-xs text-muted-foreground hover:text-primary"
				>
					{copy.allStories} <span aria-hidden="true">↗</span>
				</Link>
			</div>
			<div className="journal-related-grid">
				{posts.map((post) => (
					<Link
						key={post.url}
						href={post.url}
						className="journal-related-link group"
					>
						<p className="editorial-label">
							{copy.categories[post.data.category]}
						</p>
						<h3 className="mt-3 text-2xl group-hover:text-primary">
							{post.data.title}
						</h3>
						<p className="mt-4 font-mono text-[11px] text-muted-foreground">
							{post.data.timeToRead}
						</p>
					</Link>
				))}
			</div>
		</section>
	);
};
