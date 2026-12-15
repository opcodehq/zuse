/// <reference types="astro/client" />

interface ImportMetaEnv {
	readonly NEXT_PUBLIC_SITE_URL?: string;
	readonly NEXT_PUBLIC_POSTHOG_KEY?: string;
	readonly NEXT_PUBLIC_POSTHOG_HOST?: string;
}

/** The latest release when the site was built; null in dev. See astro.config. */
declare module "virtual:latest-release" {
	const release: import("./lib/latest-release").KnownRelease | null;
	export default release;
}
