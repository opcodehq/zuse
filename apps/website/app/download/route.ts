import { after, NextResponse } from "next/server";

import {
	resolveDownloadArchitecture,
	resolveDownloadTarget,
	selectReleaseAsset,
} from "@/lib/download";
import { captureDownloadResolution } from "@/lib/download-analytics";
import { GITHUB_API_URL, GITHUB_URL, RELEASES_URL } from "@/lib/site";

export async function GET(request: Request) {
	const url = new URL(request.url);
	const target = resolveDownloadTarget({
		platform: url.searchParams.get("platform"),
		format: url.searchParams.get("format"),
		userAgent: request.headers.get("user-agent"),
	});
	let destination = RELEASES_URL;
	let outcome: "installer" | "releases_fallback" | "releases_page" =
		"releases_page";

	if (target) {
		const architecture = resolveDownloadArchitecture({
			target,
			requestedArchitecture: url.searchParams.get("arch"),
			clientArchitecture: request.headers.get("sec-ch-ua-arch"),
			userAgent: request.headers.get("user-agent"),
		});
		outcome = "releases_fallback";
		try {
			const response = await fetch(`${GITHUB_API_URL}/releases/latest`, {
				headers: {
					Accept: "application/vnd.github+json",
					"User-Agent": "zuse-website",
				},
				next: { revalidate: 300 },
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

	if (process.env.NODE_ENV === "production")
		after(() =>
			captureDownloadResolution({
				request,
				key: process.env.NEXT_PUBLIC_POSTHOG_KEY?.trim() ?? "",
				host:
					process.env.NEXT_PUBLIC_POSTHOG_HOST || "https://us.i.posthog.com",
				target: target ?? "unsupported",
				outcome,
			}),
		);

	return NextResponse.redirect(destination, {
		headers: {
			"Cache-Control": "private, no-store",
			Vary: "User-Agent, Sec-CH-UA-Arch",
		},
	});
}
