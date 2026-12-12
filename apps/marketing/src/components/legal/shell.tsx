import type { ReactNode } from "react";

/** Content wrapper for a legal page; the Astro route supplies the site chrome. */
export function LegalPageShell({ children }: { readonly children: ReactNode }) {
	return <div className="legal-doc">{children}</div>;
}

export function LegalSectionNav({
	label,
	links,
}: {
	readonly label: string;
	readonly links: ReadonlyArray<{ readonly href: string; readonly label: string }>;
}) {
	return (
		<nav aria-label={label} className="legal-nav">
			{links.map((link) => (
				<a key={link.href} href={link.href}>
					{link.label}
				</a>
			))}
		</nav>
	);
}
