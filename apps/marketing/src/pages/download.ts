import type { APIRoute } from "astro";
import {
	resolveDownloadArchitecture,
	resolveDownloadTarget,
	selectReleaseAsset,
} from "@/lib/download";
import { captureDownloadResolution } from "@/lib/download-analytics";
import { GITHUB_API_URL, GITHUB_URL, RELEASES_URL } from "@/lib/site";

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
		outcome = "releases_fallback";
		try {
			const response = await fetch(`${GITHUB_API_URL}/releases/latest`, {
				headers: {
					Accept: "application/vnd.github+json",
					"User-Agent": "zuse-website",
				},
				signal: AbortSignal.timeout(5_000),
			});
			if (response.ok) {
				const release = await response.json();
				const asset = selectReleaseAsset(
					Array.isArray(release?.assets) ? release.assets : [],
					target,
					architecture,
				);
				if (
					asset?.browser_download_url.startsWith(
						`${GITHUB_URL}/releases/download/`,
					)
				) {
					destination = asset.browser_download_url;
					outcome = "installer";
				}
			}
		} catch {
			// Keep the release inventory available if GitHub cannot resolve an installer.
		}
	}

	// Record which installer the visitor got, after the redirect is sent.
	const key = import.meta.env.NEXT_PUBLIC_POSTHOG_KEY?.trim() ?? "";
	if (import.meta.env.PROD && key) {
		locals.cfContext?.waitUntil(
			captureDownloadResolution({
				request,
				key,
				host: import.meta.env.NEXT_PUBLIC_POSTHOG_HOST || "https://us.i.posthog.com",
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
