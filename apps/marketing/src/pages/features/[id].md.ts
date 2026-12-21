import type { APIRoute, GetStaticPaths } from "astro";
import { type FeaturePost, getFeatures } from "@/lib/features";
import { markdownResponse } from "@/lib/machine-response";
import { postMarkdown } from "@/lib/post-markdown";

/** Prerendered to /features/<id>.md. */
export const getStaticPaths = (async () =>
	(await getFeatures())
		.filter((post) => !post.data.canonicalUrl)
		.map((post) => ({ params: { id: post.id }, props: { post } }))) satisfies GetStaticPaths;

export const GET: APIRoute<{ post: FeaturePost }> = ({ props }) =>
	markdownResponse(postMarkdown(props.post, "/features"));
