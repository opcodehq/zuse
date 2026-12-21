import type { APIRoute, GetStaticPaths } from "astro";
import { ogFeatures, pngResponse, renderOgPng } from "@/lib/og/render";
import type { OgPost } from "@/lib/og/template";

/** 1200×630 share card per feature post, prerendered to /features/<id>/og.png. */
export const getStaticPaths = (async () =>
	(await ogFeatures()).map((post) => ({ params: { id: post.id }, props: { post } }))) satisfies GetStaticPaths;

export const GET: APIRoute<{ post: OgPost }> = async ({ props }) => pngResponse(await renderOgPng(props.post, "og"));
