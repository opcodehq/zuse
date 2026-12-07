import type { AnchorHTMLAttributes } from "react";

/** The legal pages were written against next/link; on this site a plain anchor does the job. */
export default function Link(props: AnchorHTMLAttributes<HTMLAnchorElement> & { href: string }) {
	return <a {...props} />;
}
