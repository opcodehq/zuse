import { siteConfig } from "@/lib/seo";

/** The parts of an English Journal post its Markdown copy needs. */
export interface MarkdownPost {
	id: string;
	/** The MDX source below the frontmatter. */
	body?: string;
	data: {
		title: string;
		description: string;
		date: Date;
		updated?: Date;
		authorName: string;
		faq?: readonly { q: string; a: string }[];
	};
}

type Cell = "yes" | "no" | { state: "yes" | "no" | "part"; note: string };
const CELL_TEXT = { yes: "Yes", no: "No", part: "Partly" };
const cellText = (cell: Cell) =>
	typeof cell === "string" ? CELL_TEXT[cell] : `${CELL_TEXT[cell.state]} (${cell.note})`;

const row = (cells: string[]) => `| ${cells.map((cell) => cell.replaceAll("|", "\\|")).join(" | ")} |`;
const table = (head: string[], rows: string[][]) => [row(head), row(head.map(() => "---")), ...rows.map(row)].join("\n");

/** The blog kit components that carry facts, as the Markdown that says the same thing. */
const KIT: Record<string, (props: any) => string> = {
	AnswerTiles: ({ label, tiles }) =>
		`**${label}**\n\n${tiles.map((t: any) => `- ${t.when}: **${t.pick}**${t.note ? ` (${t.note})` : ""}`).join("\n")}`,
	BarList: ({ title, bars, caption }) =>
		`**${title}**\n\n${bars.map((b: any) => `- ${b.label}: ${b.display}`).join("\n")}${caption ? `\n\n${caption}` : ""}`,
	StepFlow: ({ label, steps }) =>
		`**${label}**\n\n${steps.map((s: any, i: number) => `${i + 1}. ${s.title}${s.text ? `: ${s.text}` : ""}`).join("\n")}`,
	TickGrid: ({ label, columns, rows }) =>
		table(
			[label, ...columns],
			rows.map((r: { name: string; cells: Cell[] }) => [r.name, ...r.cells.map(cellText)]),
		),
};

/**
 * Reads the literal props of a component tag. Posts are rendered where `eval`
 * is not allowed, so JavaScript literals are rewritten as JSON: keys quoted,
 * trailing commas dropped, text inside strings left alone.
 */
function readProps(source: string): Record<string, unknown> {
	const STRING = /"(?:[^"\\]|\\.)*"/.source;
	const json = source
		.replace(new RegExp(`(${STRING})|([A-Za-z_]\\w*)\\s*:`, "g"), (_, text, key) => text ?? `"${key}":`)
		.replace(new RegExp(`(${STRING})|,(\\s*[\\]}])`, "g"), (_, text, close) => text ?? close);
	const props: Record<string, unknown> = {};
	for (const [, name, text, literal] of json.matchAll(/^\s*(\w+)=(?:("(?:[^"\\]|\\.)*")|\{([\s\S]*?)\}(?=\s*(?:\w+=|(?![\s\S]))))/gm)) {
		props[name] = JSON.parse(text ?? literal);
	}
	return props;
}

/** Turns the prose between code fences into plain Markdown. */
function plainProse(prose: string, pageUrl: string): string {
	return prose
		.replace(/^import .*$\n?/gm, "")
		.replace(/^<Callout title="([^"]*)">$/gm, "**$1**")
		.replace(/^<\/Callout>$\n?/gm, "")
		.replace(/^<([A-Z]\w*)((?:\s[\s\S]*?)?)\/>$/gm, (_, name: string, props: string) =>
			KIT[name] ? KIT[name](readProps(props)) : `*(Figure: see ${pageUrl})*`,
		)
		.replace(/\]\(\/(?!\/)/g, `](${siteConfig.url}/`);
}

const day = (date: Date) => date.toISOString().slice(0, 10);

/** A post as Markdown, for readers that want the text without the page. */
export function postMarkdown({ id, body = "", data }: MarkdownPost, basePath: "/blog" | "/features" = "/blog"): string {
	const pageUrl = `${siteConfig.url}${basePath}/${id}`;
	const text = body
		// Odd parts are fenced code, which stays exactly as written.
		.split(/(^(?:```|~~~)[\s\S]*?^(?:```|~~~)[ \t]*$)/m)
		.map((part, index) => (index % 2 ? part : plainProse(part, pageUrl)))
		.join("")
		.replace(/\n{3,}/g, "\n\n")
		.trim();
	const updated = data.updated && day(data.updated) !== day(data.date) ? `, updated ${day(data.updated)}` : "";
	const faq = data.faq?.length
		? `\n\n## Questions\n\n${data.faq.map(({ q, a }) => `### ${q}\n\n${a}`).join("\n\n")}`
		: "";
	return `# ${data.title}\n\n> ${data.description}\n\nBy ${data.authorName}. Published ${day(data.date)}${updated}. Web page: ${pageUrl}\n\n${text}${faq}\n`;
}
