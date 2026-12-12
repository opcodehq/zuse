import type { APIRoute, GetStaticPaths } from "astro";
import { ogPosts, pngResponse, renderOgPng } from "@/lib/og/render";
import type { OgPost } from "@/lib/og/template";

/** 1200×630 share card per post, prerendered to /blog/<id>/og.png. */
export const getStaticPaths = (async () =>
	(await ogPosts()).map((post) => ({ params: { id: post.id }, props: { post } }))) satisfies GetStaticPaths;

export const GET: APIRoute<{ post: OgPost }> = async ({ props }) => pngResponse(await renderOgPng(props.post, "og"));
