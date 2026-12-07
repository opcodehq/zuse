import { createContext, type ReactNode, useCallback, useContext } from "react";

// The demo was written against the old site's i18next hook. This is the same
// surface over a plain catalog: `{{name}}` placeholders, no plural rules (the
// demo's strings don't use them).

export type WebsiteMessageKey = string;
export type WebsiteMessage = (key: WebsiteMessageKey, values?: Readonly<Record<string, string | number>>) => string;

const MessagesContext = createContext<{ locale: string; messages: Record<string, string> }>({ locale: "en", messages: {} });

export function MessagesProvider({
	locale,
	messages,
	children,
}: {
	locale: string;
	messages: Record<string, string>;
	children: ReactNode;
}) {
	return <MessagesContext.Provider value={{ locale, messages }}>{children}</MessagesContext.Provider>;
}

export function useWebsiteMessages() {
	const { locale, messages } = useContext(MessagesContext);
	const message: WebsiteMessage = useCallback(
		(key, values) => {
			const template = messages[key] ?? key;
			return values ? template.replace(/\{\{\s*(\w+)\s*\}\}/g, (_, name) => String(values[name] ?? "")) : template;
		},
		[messages],
	);
	return { message, locale };
}
