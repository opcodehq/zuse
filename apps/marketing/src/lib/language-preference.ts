import { detectLocale, parseLanguagePreferences } from "@/i18n/detection";
import {
	isWebsiteLocale,
	type WebsiteLocale,
	websiteLocales,
} from "@/i18n/registry";

export const LANGUAGE_COOKIE = "zuse-language";
export const LANGUAGE_COOKIE_MAX_AGE = 60 * 60 * 24 * 365;

/**
 * The non-English website language a visitor's browser prefers, if any.
 * Used only to offer a link on `/`; it never changes the page that is served.
 */
export function suggestWebsiteLanguage(
	browserLanguages: readonly string[],
): WebsiteLocale | null {
	const detected = detectLocale(browserLanguages, websiteLocales, null);
	return isWebsiteLocale(detected) && detected !== "en" ? detected : null;
}

export function readSavedWebsiteLanguage(
	cookieHeader: string,
): WebsiteLocale | null {
	for (const part of cookieHeader.split(";")) {
		const [name, value] = part.trim().split("=");
		if (name === LANGUAGE_COOKIE && value && isWebsiteLocale(value))
			return value;
	}
	return null;
}

export function hasSavedWebsiteLanguage(cookieHeader: string): boolean {
	return readSavedWebsiteLanguage(cookieHeader) !== null;
}

/** Resolves a saved cookie, otherwise the browser or country hint. Used by `/en`. */
export function resolveWebsiteLanguage(
	preference: string | undefined,
	acceptLanguage: string | null,
	country: string | null,
): WebsiteLocale {
	if (preference && isWebsiteLocale(preference)) return preference;
	const detected = detectLocale(
		parseLanguagePreferences(acceptLanguage),
		websiteLocales,
		country,
	);
	return isWebsiteLocale(detected) ? detected : "en";
}

export function rememberWebsiteLanguage(locale: WebsiteLocale) {
	try {
		// biome-ignore lint/suspicious/noDocumentCookie: synchronous persistence must finish before navigation; supported by all target browsers.
		document.cookie = `${LANGUAGE_COOKIE}=${locale}; Path=/; Max-Age=${LANGUAGE_COOKIE_MAX_AGE}; SameSite=Lax${location.protocol === "https:" ? "; Secure" : ""}`;
	} catch {}
}
