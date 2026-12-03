import type { Page } from "fumadocs-core/source";
import { loader } from "fumadocs-core/source";
import { blogPosts, blogPostsZhHans, blogPostsZhHant } from "collections/server";
import type { DocCollectionEntry } from "fumadocs-mdx/runtime/server";
import { toFumadocsSource } from "fumadocs-mdx/runtime/server";
import type { BlogMetadata } from "@/source.config";

export const blog = loader({
  baseUrl: "/blog",
  source: toFumadocsSource(blogPosts, []),
});

/** A Journal post page, English or translated. */
export type BlogPage = Page<undefined, DocCollectionEntry<"blogPosts", BlogMetadata>>;

export type TranslatedBlogLocale = "zh-Hans" | "zh-Hant";

const translatedBlogs = {
  "zh-Hans": loader({
    baseUrl: "/zh-Hans/blog",
    source: toFumadocsSource(blogPostsZhHans, []),
  }),
  "zh-Hant": loader({
    baseUrl: "/zh-Hant/blog",
    source: toFumadocsSource(blogPostsZhHant, []),
  }),
};

/**
 * Translated posts for a locale. The collections share the English schema, so
 * their pages have the same shape as `blog` pages.
 */
export function translatedBlogPages(locale: TranslatedBlogLocale): BlogPage[] {
  return translatedBlogs[locale].getPages() as unknown as BlogPage[];
}

export function translatedBlogPage(
  locale: TranslatedBlogLocale,
  slug: string,
): BlogPage | undefined {
  return translatedBlogs[locale].getPage([slug]) as unknown as
    | BlogPage
    | undefined;
}
