import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { BlogCtaSection } from "@/components/blogs/blog-cta-section";
import { BlogHeader } from "@/components/blogs/blog-header";
import { Content } from "@/components/blogs/content";
import { SuggestedBlogs } from "@/components/blogs/suggested-blogs";
import { ArticleStructuredData } from "@/components/seo/article-structured-data";
import { blogCopy } from "@/lib/blog-copy";
import { blogOgImagePath } from "@/lib/blog-og-image";
import { CHINESE_LOCALES, isChineseLocale } from "@/lib/chinese-locales";
import { getSEO } from "@/lib/seo";
import { translatedBlogPage, translatedBlogPages } from "@/lib/source";
import { openGraphLocale } from "@/lib/website-localization";

export const dynamicParams = false;

export function generateStaticParams(): { locale: string; id: string }[] {
	return CHINESE_LOCALES.flatMap((locale) =>
		translatedBlogPages(locale).map((page) => ({
			locale,
			id: page.slugs[0],
		})),
	);
}

type Params = Promise<{ locale: string; id: string }>;

async function resolve(params: Params) {
	const { locale, id } = await params;
	if (!isChineseLocale(locale)) notFound();
	const page = translatedBlogPage(locale, id);
	if (!page) notFound();
	return { locale, id, page, originalUrl: `/blog/${id}` };
}

export async function generateMetadata(props: {
	params: Params;
}): Promise<Metadata> {
	const { locale, page, originalUrl } = await resolve(props.params);
	const metadata = getSEO({
		title: page.data.seoTitle ?? page.data.title,
		description: page.data.description,
		path: page.url,
		alternatesOf: originalUrl,
		// The share card renders Latin fonts only, so reuse the English card.
		image: blogOgImagePath(originalUrl),
	});
	return {
		...metadata,
		openGraph: {
			...metadata.openGraph,
			type: "article",
			locale: openGraphLocale(locale),
			publishedTime: page.data.date.toISOString(),
			modifiedTime: (page.data.updated ?? page.data.date).toISOString(),
			authors: [page.data.authorName],
		},
	};
}

export default async function TranslatedBlogPostPage({
	params,
}: {
	params: Params;
}) {
	const { locale, page, originalUrl } = await resolve(params);
	return (
		<main className="journal-article w-full">
			<ArticleStructuredData
				title={page.data.title}
				description={page.data.description}
				url={page.url}
				image={blogOgImagePath(originalUrl)}
				date={page.data.date}
				updated={page.data.updated}
				author={page.data.authorName}
				faq={page.data.faq}
				inLanguage={locale}
				journalName={blogCopy(locale).journal}
				translationOf={originalUrl}
			/>
			<BlogHeader page={page} locale={locale} originalUrl={originalUrl} />
			<Content page={page} locale={locale} />
			<BlogCtaSection locale={locale} />
			<SuggestedBlogs
				currentUrl={page.url}
				locale={locale}
				pages={translatedBlogPages(locale)}
				basePath={`/${locale}/blog`}
			/>
		</main>
	);
}
