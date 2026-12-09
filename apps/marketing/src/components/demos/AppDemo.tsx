import { ZuseInteractiveDemo } from "@/components/app-demo/zuse-interactive-demo";
import { MessagesProvider } from "@/components/app-demo/messages";

/** The desktop app demo carried over from the previous site, with its catalog strings for this locale. */
export default function AppDemo({ locale, messages }: { locale: string; messages: Record<string, string> }) {
	return (
		<MessagesProvider locale={locale} messages={messages}>
			<ZuseInteractiveDemo embedded />
		</MessagesProvider>
	);
}
