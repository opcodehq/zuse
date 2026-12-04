import { AnchorProvider } from "fumadocs-core/toc";
import { TocLink } from "@/components/blogs/toc-link";
import { type BlogCopyLocale, blogCopy } from "@/lib/blog-copy";
import type { BlogPage } from "@/lib/source";
import { getMDXComponents } from "@/mdx-components";
import { isValidElement, type ReactNode } from "react";

/** Plain text of a heading, keeping the original casing and punctuation. */
function nodeText(node: ReactNode): string {
	if (typeof node === "string" || typeof node === "number") return String(node);
	if (Array.isArray(node)) return node.map(nodeText).join("");
	if (isValidElement<{ children?: ReactNode }>(node))
		return nodeText(node.props.children);
	return "";
}

export const Content = ({
	page,
	locale = "en",
}: {
	page: BlogPage;
	locale?: BlogCopyLocale;
}) => {
	const copy = blogCopy(locale);
	const Mdx = page.data.body;
	const faq = page.data.faq ?? [];
	const tocItems = page.data.toc.map((item) => ({
		url: item.url,
		depth: item.depth,
		title:
			nodeText(item.title as ReactNode).trim() ||
			item.url
						.replace(/^#/, "")
						.split("-")
						.join(" ")
						.replace(/^./, (letter) => letter.toUpperCase()),
	}));
	if (faq.length > 0)
		tocItems.push({ url: "#faq", depth: 2, title: copy.faq });
	const links = tocItems.map((item) => (
		<TocLink key={item.url} url={item.url}>
			{item.title}
		</TocLink>
	));
	return (
		<AnchorProvider toc={tocItems} single>
			<section className="article-layout">
				<div className="min-w-0">
					{tocItems.length > 0 && (
						<details className="mb-8 border-y border-dotted border-border py-4 text-xs lg:hidden">
							<summary className="cursor-pointer font-mono text-primary">
								{copy.onThisPage}
							</summary>
							<nav
								aria-label={copy.articleContents}
								className="mt-4 flex flex-col gap-3"
							>
								{links}
							</nav>
						</details>
					)}
					<article className="prose article-body min-w-0 max-w-none">
						<Mdx components={getMDXComponents()} />
						{faq.length > 0 && (
							<section aria-labelledby="faq">
								<h2 id="faq">{copy.faq}</h2>
								{faq.map((item) => (
									<div key={item.q}>
										<h3>{item.q}</h3>
										<p>{item.a}</p>
									</div>
								))}
							</section>
						)}
					</article>
				</div>
				{tocItems.length > 0 && (
					<aside className="article-sidebar hidden lg:block">
						<nav
							aria-label={copy.articleContents}
							className="sticky top-24 flex max-h-[calc(100dvh-7rem)] flex-col gap-4 overflow-y-auto text-xs leading-5"
						>
							<p className="editorial-label mb-2">{copy.onThisPage}</p>
							{links}
						</nav>
					</aside>
				)}
			</section>
		</AnchorProvider>
	);
};
