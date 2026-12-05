import { describe, expect, test } from "vitest";

import {
	resolveDownloadArchitecture,
	resolveDownloadTarget,
	selectReleaseAsset,
} from "./download";

describe("resolveDownloadTarget", () => {
	test("selects the macOS installer for a desktop Mac browser", () => {
		expect(
			resolveDownloadTarget({
				platform: null,
				format: null,
				userAgent:
					"Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36",
			}),
		).toBe("macos");
	});

	test("selects the DEB for a desktop Linux browser", () => {
		expect(
			resolveDownloadTarget({
				platform: null,
				format: null,
				userAgent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36",
			}),
		).toBe("linux-deb");
	});

	test("supports an explicit Linux deb request", () => {
		expect(
			resolveDownloadTarget({
				platform: "linux",
				format: "deb",
				userAgent: null,
			}),
		).toBe("linux-deb");
	});

	test("selects the Windows installer for a desktop Windows browser", () => {
		expect(
			resolveDownloadTarget({
				platform: null,
				format: null,
				userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
			}),
		).toBe("windows");
	});

	test("supports an explicit Windows request", () => {
		expect(
			resolveDownloadTarget({
				platform: "windows",
				format: null,
				userAgent: null,
			}),
		).toBe("windows");
	});

	test("does not send mobile clients a desktop installer", () => {
		expect(
			resolveDownloadTarget({
				platform: null,
				format: null,
				userAgent: "Mozilla/5.0 (Linux; Android 16; Pixel 10)",
			}),
		).toBeNull();
	});
});

describe("resolveDownloadArchitecture", () => {
	const resolveMac = (overrides: {
		requestedArchitecture?: string | null;
		clientArchitecture?: string | null;
		userAgent?: string | null;
	} = {}) =>
		resolveDownloadArchitecture({
			target: "macos",
			requestedArchitecture: null,
			clientArchitecture: null,
			userAgent: null,
			...overrides,
		});

	test("defaults macOS to arm64 when its frozen user agent says x86", () => {
		expect(
			resolveMac({
				userAgent:
					"Mozilla/5.0 (Macintosh; x86_64 Mac OS X 10_15_7) AppleWebKit/605.1.15",
			}),
		).toBe("aarch64");
	});

	test("honors an explicit x86 download", () => {
		expect(resolveMac({ requestedArchitecture: "x86_64" })).toBe("x86_64");
	});

	test("uses a browser architecture hint before the macOS default", () => {
		expect(resolveMac({ clientArchitecture: '"x86"' })).toBe("x86_64");
		expect(resolveMac({ clientArchitecture: '"arm"' })).toBe("aarch64");
	});

	test("keeps x64 as the fallback for Linux", () => {
		expect(
			resolveDownloadArchitecture({
				target: "linux-deb",
				requestedArchitecture: null,
				clientArchitecture: null,
				userAgent: "Mozilla/5.0 (X11; Linux x86_64)",
			}),
		).toBe("x86_64");
	});
});

describe("selectReleaseAsset", () => {
	const assets = [
		{
			name: "Zuse-0.16.0-universal.dmg.blockmap",
			browser_download_url: "https://example.com/mac.blockmap",
		},
		{
			name: "Zuse-0.16.0-universal.dmg",
			browser_download_url: "https://example.com/mac.dmg",
		},
		{
			name: "Zuse-0.16.0-linux-x86_64.AppImage",
			browser_download_url: "https://example.com/linux.AppImage",
		},
		{
			name: "Zuse-0.16.0-linux-amd64.deb",
			browser_download_url: "https://example.com/linux.deb",
		},
		{
			name: "zuse-0.27.14-windows-x86_64.zip",
			browser_download_url: "https://example.com/windows.zip",
		},
		{
			name: "zuse-cli-0.27.14-windows-x86_64.zip",
			browser_download_url: "https://example.com/windows-cli.zip",
		},
		{
			name: "zuse-0.27.14-windows-x86_64-setup.exe",
			browser_download_url: "https://example.com/windows-setup.exe",
		},
	];

	test("selects the requested installer format", () => {
		expect(selectReleaseAsset(assets, "macos")?.name).toMatch(/\.dmg$/);
		expect(selectReleaseAsset(assets, "linux-appimage")?.name).toMatch(
			/\.AppImage$/,
		);
		expect(selectReleaseAsset(assets, "linux-deb")?.name).toMatch(/\.deb$/);
		expect(selectReleaseAsset(assets, "windows")?.name).toBe(
			"zuse-0.27.14-windows-x86_64-setup.exe",
		);
	});

	test("does not select the Windows portable zip or CLI zip", () => {
		expect(
			selectReleaseAsset(
				assets.filter((asset) => !asset.name.endsWith("-setup.exe")),
				"windows",
			),
		).toBeNull();
	});

	test("returns null when the release does not contain the requested format", () => {
		expect(selectReleaseAsset([], "linux-appimage")).toBeNull();
	});
});

describe("release architectures", () => {
	const assets = [
		"linux-aarch64.deb",
		"macos-aarch64.dmg",
		"macos-x86_64.dmg",
		"linux-x86_64.deb",
	].map((suffix) => ({
		name: `zuse-0.27.14-${suffix}`,
		browser_download_url: `https://example.com/${suffix}`,
	}));
	test("matches the requested CPU rather than taking the first installer", () => {
		expect(selectReleaseAsset(assets, "macos")?.name).toContain("macos-x86_64");
		expect(selectReleaseAsset(assets, "macos", "aarch64")?.name).toContain(
			"macos-aarch64",
		);
		expect(selectReleaseAsset(assets, "linux-deb")?.name).toContain(
			"linux-x86_64",
		);
		expect(selectReleaseAsset(assets, "linux-deb", "aarch64")?.name).toContain(
			"linux-aarch64",
		);
	});
	test("does not substitute a different CPU build", () => {
		expect(
			selectReleaseAsset(
				assets.filter((asset) => asset.name.includes("aarch64")),
				"macos",
			),
		).toBeNull();
	});
});
