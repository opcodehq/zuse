export type DownloadTarget =
	| "macos"
	| "windows"
	| "linux-appimage"
	| "linux-deb";

export type ReleaseAsset = {
	name: string;
	browser_download_url: string;
};

const isMobileUserAgent = (userAgent: string) =>
	/android|iphone|ipad|ipod|mobile/i.test(userAgent);

export const resolveDownloadTarget = ({
	platform,
	format,
	userAgent,
}: {
	platform: string | null;
	format: string | null;
	userAgent: string | null;
}): DownloadTarget | null => {
	const requestedPlatform = platform?.toLowerCase();
	const requestedFormat = format?.toLowerCase();

	if (["mac", "macos", "darwin"].includes(requestedPlatform ?? "")) {
		return "macos";
	}

	if (["windows", "win", "win32"].includes(requestedPlatform ?? "")) {
		return "windows";
	}

	if (requestedPlatform === "linux") {
		return requestedFormat === "appimage" ? "linux-appimage" : "linux-deb";
	}

	if (isMobileUserAgent(userAgent ?? "")) return null;
	if (/linux|x11/i.test(userAgent ?? "")) return "linux-deb";
	if (/macintosh|mac os x/i.test(userAgent ?? "")) return "macos";
	if (/windows|win32|win64/i.test(userAgent ?? "")) return "windows";

	return null;
};

const extensionForTarget: Record<Exclude<DownloadTarget, "windows">, string> = {
	macos: ".dmg",
	"linux-appimage": ".appimage",
	"linux-deb": ".deb",
};

const isWindowsSetupExe = (name: string) =>
	/windows/i.test(name) && /-setup\.exe$/i.test(name) && !/cli/i.test(name);

const asReleaseAsset = (asset: unknown): ReleaseAsset | null => {
	if (asset === null || typeof asset !== "object") return null;

	const { name, browser_download_url } = asset as {
		name?: unknown;
		browser_download_url?: unknown;
	};

	if (typeof name !== "string" || typeof browser_download_url !== "string") {
		return null;
	}

	return { name, browser_download_url };
};

export const selectReleaseAsset = (
	assets: unknown[],
	target: DownloadTarget,
	architecture: "aarch64" | "x86_64" = "x86_64",
): ReleaseAsset | null => {
	if (target === "windows") {
		for (const asset of assets) {
			const release = asReleaseAsset(asset);
			if (release && isWindowsSetupExe(release.name)) return release;
		}
		return null;
	}

	const extension = extensionForTarget[target];

	for (const asset of assets) {
		const release = asReleaseAsset(asset);
		if (
			release?.name.toLowerCase().endsWith(extension) &&
			!/^zuse-cli-/i.test(release.name) &&
			(/universal/i.test(release.name) ||
				(architecture === "aarch64"
					? /(?:aarch64|arm64)/i.test(release.name)
					: /(?:x86_64|amd64|x64)/i.test(release.name)))
		)
			return release;
	}

	return null;
};
