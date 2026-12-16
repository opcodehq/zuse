import type { APIRoute, GetStaticPaths } from "astro";
import { getPosts, type Post } from "@/lib/blog";
import { markdownResponse } from "@/lib/machine-response";
import { postMarkdown } from "@/lib/post-markdown";

/** Prerendered to /blog/<id>.md. Posts whose canonical lives elsewhere have none. */
export const getStaticPaths = (async () =>
	(await getPosts())
		.filter((post) => !post.data.canonicalUrl)
		.map((post) => ({ params: { id: post.id }, props: { post } }))) satisfies GetStaticPaths;

export const GET: APIRoute<{ post: Post }> = ({ props }) => markdownResponse(postMarkdown(props.post));
