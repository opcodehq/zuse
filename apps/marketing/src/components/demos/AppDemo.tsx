import { useEffect, useState } from "react";
import { ZuseInteractiveDemo } from "@/components/app-demo/zuse-interactive-demo";
import { MessagesProvider } from "@/components/app-demo/messages";

/** The desktop app demo carried over from the previous site, with its catalog strings for this locale. */
export default function AppDemo({ locale, messages }: { locale: string; messages: Record<string, string> }) {
	const [mounted, setMounted] = useState(false);
	useEffect(() => setMounted(true), []);
	if (!mounted) return null;
	return (
		<MessagesProvider locale={locale} messages={messages}>
			<ZuseInteractiveDemo embedded />
		</MessagesProvider>
	);
}
