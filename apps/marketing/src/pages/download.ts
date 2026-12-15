import type { APIRoute } from "astro";
import releaseAtBuild from "virtual:latest-release";
import {
	resolveDownloadArchitecture,
	resolveDownloadTarget,
} from "@/lib/download";
import { captureDownloadResolution } from "@/lib/download-analytics";
import { findInstaller, type ReleaseCache } from "@/lib/latest-release";
import { RELEASES_URL } from "@/lib/site";

export const prerender = false;

/** Redirects to the latest installer for the visitor's OS and CPU, or to the releases page. */
export const GET: APIRoute = async ({ request, locals }) => {
	const url = new URL(request.url);
	const userAgent = request.headers.get("user-agent");
	const target = resolveDownloadTarget({
		platform: url.searchParams.get("platform"),
		format: url.searchParams.get("format"),
		userAgent,
	});
	let destination = RELEASES_URL;
	let outcome: "installer" | "releases_fallback" | "releases_page" = "releases_page";

	if (target) {
		const architecture = resolveDownloadArchitecture({
			target,
			requestedArchitecture: url.searchParams.get("arch"),
			clientArchitecture: request.headers.get("sec-ch-ua-arch"),
			userAgent,
		});
		const installer = await findInstaller({
			target,
			architecture,
			builtWith: releaseAtBuild,
			// Cloudflare's shared cache; its type is missing from the DOM's CacheStorage.
			cache: (globalThis.caches as unknown as { default?: ReleaseCache } | undefined)?.default,
			waitUntil: (work) => locals.cfContext?.waitUntil(work),
		});
		outcome = installer ? "installer" : "releases_fallback";
		destination = installer ?? RELEASES_URL;
	}

	// Record which installer the visitor got, after the redirect is sent.
	const key = import.meta.env.NEXT_PUBLIC_POSTHOG_KEY?.trim() ?? "";
	if (import.meta.env.PROD && key) {
		locals.cfContext?.waitUntil(
			captureDownloadResolution({
				request,
				key,
				host: import.meta.env.NEXT_PUBLIC_POSTHOG_HOST || "https://j.zuse.sh",
				target: target ?? "unsupported",
				outcome,
			}),
		);
	}

	return new Response(null, {
		status: 307,
		headers: {
			Location: destination,
			"Cache-Control": "private, no-store",
			Vary: "User-Agent, Sec-CH-UA-Arch",
		},
	});
};
