export type DownloadTarget =
	| "macos"
	| "windows"
	| "linux-appimage"
	| "linux-deb";

export type ReleaseAsset = {
	name: string;
	browser_download_url: string;
};

export type DownloadArchitecture = "aarch64" | "x86_64";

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

const architectureFromHint = (
	hint: string | null,
): DownloadArchitecture | null => {
	if (!hint) return null;
	if (/(?:^|[^a-z0-9])(?:aarch64|arm64|armv8l?|arm)(?:$|[^a-z0-9])/i.test(hint)) {
		return "aarch64";
	}
	if (/(?:^|[^a-z0-9])(?:x86_64|amd64|x64|x86)(?:$|[^a-z0-9])/i.test(hint)) {
		return "x86_64";
	}
	return null;
};

export const resolveDownloadArchitecture = ({
	target,
	requestedArchitecture,
	clientArchitecture,
	userAgent,
}: {
	target: DownloadTarget;
	requestedArchitecture: string | null;
	clientArchitecture: string | null;
	userAgent: string | null;
}): DownloadArchitecture => {
	const explicitArchitecture = architectureFromHint(requestedArchitecture);
	if (explicitArchitecture) return explicitArchitecture;

	const hintedArchitecture = architectureFromHint(clientArchitecture);
	if (hintedArchitecture) return hintedArchitecture;

	// macOS freezes its user-agent architecture token, including on newer CPUs.
	// Only trust an ARM token from a legacy user agent; otherwise prefer the
	// native build used by current Macs. x86 callers can request
	// `arch=x86_64`, while supporting browsers send Sec-CH-UA-Arch.
	const userAgentArchitecture = architectureFromHint(userAgent);
	if (userAgentArchitecture === "aarch64") return "aarch64";
	if (target === "macos") return "aarch64";

	return userAgentArchitecture ?? "x86_64";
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
	architecture: DownloadArchitecture = "x86_64",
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
