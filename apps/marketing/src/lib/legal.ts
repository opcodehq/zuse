/** The legal and trust pages, in sidebar order. Each has a component in components/legal/<slug>.tsx. */
export const LEGAL_PAGES = [
	{ slug: "privacy", label: "Privacy" },
	{ slug: "terms", label: "Terms" },
	{ slug: "cookies", label: "Cookies" },
	{ slug: "acceptable-use", label: "Acceptable use" },
	{ slug: "security", label: "Security" },
	{ slug: "data-rights", label: "Data rights" },
	{ slug: "subprocessors", label: "Subprocessors" },
	{ slug: "accessibility", label: "Accessibility" },
] as const;
