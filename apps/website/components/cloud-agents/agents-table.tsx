"use client";

import Link from "next/link";
import { createContext, memo, useContext, useMemo, useState } from "react";
import type {
	Category,
	FeatureKey,
	PlatformKey,
	TableRow,
	Tri,
} from "@/lib/cloud-agents";
import { TABLE_COPY, type TableCopy, type TableLocale } from "./table-copy";

const CopyContext = createContext<TableCopy>(TABLE_COPY.en);
const DateLocaleContext = createContext<TableLocale>("en");

const CATEGORY_ORDER: Category[] = [
	"Cloud agent",
	"Agent workspace",
	"Terminal agent",
	"IDE agent",
	"App builder",
	"Code review",
	"Task runner",
	"Multi-agent swarm",
];

const FEATURE_ORDER: FeatureKey[] = [
	"cloud",
	"remote",
	"orchestration",
	"byo",
	"mcp",
	"plugins",
];

const platformLabels = (copy: TableCopy): Record<PlatformKey, string> => ({
	macos: "macOS",
	windows: "Windows",
	linux: "Linux",
	web: copy.web,
	ios: "iOS",
	android: "Android",
});
const PLATFORM_ORDER: PlatformKey[] = [
	"macos",
	"windows",
	"linux",
	"web",
	"ios",
	"android",
];

type SortKey =
	| "default"
	| "name"
	| "category"
	| "agents"
	| "reputation"
	| "since"
	| "license"
	| "free"
	| FeatureKey
	| PlatformKey;

const SORT_KEYS = ["default", "reputation", "name", "agents", "since"] as const;

const triRank = (v: Tri) => (v === "yes" ? 2 : v === "unknown" ? 1 : 0);

type FilterKey = "openSource" | FeatureKey | PlatformKey;
const filtersFor = (copy: TableCopy): { key: FilterKey; label: string }[] => [
	{ key: "openSource", label: copy.openSourceFilter },
	...FEATURE_ORDER.map((k) => ({ key: k, label: copy.features[k].filter })),
	...PLATFORM_ORDER.map((k) => ({ key: k, label: platformLabels(copy)[k] })),
];

function rowValue(row: TableRow, key: FilterKey): Tri {
	if (key === "openSource") return row.openSource;
	if (key in row.features) return row.features[key as FeatureKey];
	return row.platforms[key as PlatformKey];
}

function TriCell({ value, label }: { value: Tri; label: string }) {
	const copy = useContext(CopyContext);
	const text = value === "yes" ? copy.yes : value === "no" ? copy.no : "—";
	return (
		<td className="agents-tri" data-value={value}>
			<span
				title={`${label}: ${value === "unknown" ? copy.notVerified : text}`}
			>
				{text}
			</span>
		</td>
	);
}

function compareRows(a: TableRow, b: TableRow, key: SortKey): number {
	switch (key) {
		case "name":
			return a.name.localeCompare(b.name);
		case "category":
			return (
				CATEGORY_ORDER.indexOf(a.category) - CATEGORY_ORDER.indexOf(b.category)
			);
		case "agents":
			return (
				b.agents.length + Number(b.acp) - (a.agents.length + Number(a.acp))
			);
		case "reputation":
			return (b.reputation ?? -1) - (a.reputation ?? -1);
		case "since":
			return (b.since ?? "").localeCompare(a.since ?? "");
		case "license":
			return triRank(b.openSource) - triRank(a.openSource);
		case "free":
			return triRank(b.freeCloud) - triRank(a.freeCloud);
		case "default":
			return (
				CATEGORY_ORDER.indexOf(a.category) -
					CATEGORY_ORDER.indexOf(b.category) ||
				Number(b.verification === "hand") - Number(a.verification === "hand") ||
				(b.reputation ?? -1) - (a.reputation ?? -1)
			);
		default:
			if (key in a.features)
				return (
					triRank(b.features[key as FeatureKey]) -
					triRank(a.features[key as FeatureKey])
				);
			return (
				triRank(b.platforms[key as PlatformKey]) -
				triRank(a.platforms[key as PlatformKey])
			);
	}
}

const formatSince = (since: string | null, locale: TableLocale = "en") => {
	if (!since) return "—";
	const [y, m] = since.split("-");
	if (!m) return y;
	if (locale !== "en") return `${y}年${Number(m)}月`;
	const month = new Date(Date.UTC(Number(y), Number(m) - 1, 1)).toLocaleString(
		"en-US",
		{
			month: "short",
			timeZone: "UTC",
		},
	);
	return `${month} ${y}`;
};

const hostOf = (url: string) => {
	try {
		const u = new URL(url);
		return (
			u.hostname.replace(/^www\./, "") +
			(u.pathname.length > 1 ? u.pathname.replace(/\/$/, "") : "")
		);
	} catch {
		return url;
	}
};

interface SortState {
	key: SortKey;
	reverse: boolean;
}

/** Keys whose comparator puts A before Z (or the first category first) when not reversed. */
const ASCENDING_KEYS = new Set<SortKey>(["name", "category", "default"]);

export function sortDirection(sort: SortState): "ascending" | "descending" {
	return ASCENDING_KEYS.has(sort.key) !== sort.reverse
		? "ascending"
		: "descending";
}

function SortHeader({
	k,
	sort,
	onSort,
	children,
	title,
	className,
}: {
	k: SortKey;
	sort: SortState;
	onSort: (key: SortKey) => void;
	children: React.ReactNode;
	title?: string;
	className?: string;
}) {
	const active = sort.key === k;
	const direction = sortDirection(sort);
	return (
		<th
			scope="col"
			aria-sort={active ? direction : undefined}
			className={className}
			title={title}
		>
			<button type="button" onClick={() => onSort(k)} className="agents-sort">
				{children}
				<span aria-hidden className="agents-sort-mark">
					{active ? (direction === "ascending" ? "↑" : "↓") : "↕"}
				</span>
			</button>
		</th>
	);
}

/** One table row. Memoized so filtering and sorting only mount or unmount rows. */
const AgentRowView = memo(function AgentRowView({ row }: { row: TableRow }) {
	const copy = useContext(CopyContext);
	const locale = useContext(DateLocaleContext);
	const platforms = platformLabels(copy);
	return (
		<tr id={row.id}>
			<th scope="row" className="agents-sticky">
				<a
					href={row.url}
					rel="nofollow noopener"
					target="_blank"
					className="agents-name"
				>
					{row.name}
				</a>
				{row.status && <span className="agents-status">{row.status}</span>}
				{row.verification === "hand" && (
					<span className="agents-hand" title={copy.handTitle}>
						{copy.hand}
					</span>
				)}
			</th>
			<td className="agents-muted">{copy.categories[row.category]}</td>
			<td className="agents-agents">
				{row.agents.length === 0 && !row.acp ? (
					"—"
				) : (
					<details>
						<summary>
							<span className="agents-num">{row.agents.length}</span>
							{row.acp && <span className="agents-plus">+ACP</span>}
						</summary>
						<span className="agents-list">
							{row.agents.join(", ")}
							{row.acp &&
								(row.agents.length ? copy.anyAcpSuffix : copy.anyAcp)}
							{row.agentsNote && (
								<span className="agents-muted"> {row.agentsNote}</span>
							)}
						</span>
					</details>
				)}
			</td>
			{FEATURE_ORDER.map((k) => (
				<TriCell
					key={k}
					value={row.features[k]}
					label={copy.features[k].long}
				/>
			))}
			<td className="agents-tri" data-value={row.openSource}>
				{row.openSource === "yes"
					? row.license
					: row.openSource === "no"
						? copy.no
						: "—"}
			</td>
			{PLATFORM_ORDER.map((k) => (
				<TriCell key={k} value={row.platforms[k]} label={platforms[k]} />
			))}
			<td className="agents-price">{row.pricing ?? "—"}</td>
			<TriCell value={row.freeCloud} label={copy.freeCloudTier} />
			<td className="agents-num-cell">{row.reputation ?? "—"}</td>
			<td className="agents-muted agents-nowrap">{formatSince(row.since, locale)}</td>
			<td className="agents-notes">
				<details>
					<summary>{row.description ?? copy.details}</summary>
					<div className="agents-more">
						{row.pricingDetail && <p>{row.pricingDetail}</p>}
						{row.notes && <p>{row.notes}</p>}
						{row.integrations.length > 0 && (
							<p>
								{copy.integrations} {row.integrations.join(", ")}
								{copy.period}
							</p>
						)}
						<p className="agents-muted">
							{row.stars !== null && (
								<>
									{copy.githubStars} {row.stars.toLocaleString("en-US")}
									{copy.period}{" "}
								</>
							)}
							{row.hnStories !== null && (
								<>
									{copy.hnStories} {row.hnStories}
									{copy.period}{" "}
								</>
							)}
							{row.pushedAt && (
								<>
									{copy.lastPush} {row.pushedAt}
									{copy.period}{" "}
								</>
							)}
							{row.sinceNote && (
								<>
									{copy.sinceNote} {row.sinceNote.toLowerCase()}
									{copy.period}{" "}
								</>
							)}
						</p>
						{row.compare && (
							<p>
								<Link
									href={row.compare.href}
									className="text-primary underline underline-offset-4"
								>
									{row.compare.label}
								</Link>
							</p>
						)}
						<p className="agents-sources">
							{copy.sources}{" "}
							{row.sources.map((src, i) => (
								<span key={src}>
									{i > 0 && ", "}
									<a href={src} rel="nofollow noopener" target="_blank">
										{hostOf(src)}
									</a>
								</span>
							))}
						</p>
					</div>
				</details>
			</td>
		</tr>
	);
});

export function AgentsTable({
	rows,
	locale = "en",
}: {
	rows: TableRow[];
	locale?: TableLocale;
}) {
	const copy = TABLE_COPY[locale];
	const platforms = platformLabels(copy);
	const filterOptions = filtersFor(copy);
	const [category, setCategory] = useState<Category | "All">("All");
	const [query, setQuery] = useState("");
	const [filters, setFilters] = useState<Set<FilterKey>>(new Set());
	const [hideStale, setHideStale] = useState(false);
	const [sort, setSort] = useState<SortState>({
		key: "default",
		reverse: false,
	});

	const counts = useMemo(() => {
		const map = new Map<string, number>();
		for (const row of rows)
			map.set(row.category, (map.get(row.category) ?? 0) + 1);
		return map;
	}, [rows]);

	const visible = useMemo(() => {
		const q = query.trim().toLowerCase();
		const out = rows.filter((row) => {
			if (category !== "All" && row.category !== category) return false;
			if (
				hideStale &&
				row.status &&
				/archived|inactive|shut down/i.test(row.status)
			)
				return false;
			for (const key of filters) if (rowValue(row, key) !== "yes") return false;
			if (q) {
				const hay =
					`${row.name} ${row.description ?? ""} ${row.agents.join(" ")} ${row.category}`.toLowerCase();
				if (!hay.includes(q)) return false;
			}
			return true;
		});
		out.sort((a, b) => {
			const d = compareRows(a, b, sort.key) || a.name.localeCompare(b.name);
			return sort.reverse ? -d : d;
		});
		return out;
	}, [rows, category, query, filters, hideStale, sort]);

	const toggleFilter = (key: FilterKey) =>
		setFilters((prev) => {
			const next = new Set(prev);
			if (next.has(key)) next.delete(key);
			else next.add(key);
			return next;
		});

	const sortBy = (key: SortKey) =>
		setSort((prev) => ({
			key,
			reverse: prev.key === key ? !prev.reverse : false,
		}));

	return (
		<CopyContext.Provider value={copy}>
			<DateLocaleContext.Provider value={locale}>
				<div className="agents-directory">
					<nav
						aria-label={copy.categoriesAria}
						className="journal-tabs agents-tabs"
					>
						{(["All", ...CATEGORY_ORDER] as const).map((c) => (
							<button
								key={c}
								type="button"
								className="journal-tab"
								aria-pressed={category === c}
								onClick={() => setCategory(c)}
							>
								{c === "All" ? copy.all : copy.categories[c]}
								<span className="journal-tab-count">
									{c === "All" ? rows.length : (counts.get(c) ?? 0)}
								</span>
							</button>
						))}
					</nav>

					<div className="agents-toolbar">
						<label className="agents-search">
							<span className="sr-only">{copy.searchLabel}</span>
							<input
								type="search"
								placeholder={copy.searchPlaceholder}
								value={query}
								onChange={(e) => setQuery(e.target.value)}
							/>
						</label>
						<label className="agents-select">
							<span>{copy.sortLabel}</span>
							<select
								value={
									(SORT_KEYS as readonly SortKey[]).includes(sort.key)
										? sort.key
										: ""
								}
								onChange={(e) =>
									setSort({ key: e.target.value as SortKey, reverse: false })
								}
							>
								{!(SORT_KEYS as readonly SortKey[]).includes(sort.key) && (
									<option value="">{copy.column}</option>
								)}
								{SORT_KEYS.map((value) => (
									<option key={value} value={value}>
										{copy.sort[value]}
									</option>
								))}
							</select>
						</label>
						<label className="agents-check">
							<input
								type="checkbox"
								checked={hideStale}
								onChange={(e) => setHideStale(e.target.checked)}
							/>
							{copy.hideStale}
						</label>
					</div>
					<fieldset className="agents-filters">
						<legend className="agents-filters-label">{copy.onlyShow}</legend>
						{filterOptions.map((f) => (
							<button
								key={f.key}
								type="button"
								className="agents-chip"
								aria-pressed={filters.has(f.key)}
								onClick={() => toggleFilter(f.key)}
							>
								{f.label}
							</button>
						))}
						{filters.size > 0 && (
							<button
								type="button"
								className="agents-chip agents-chip-clear"
								onClick={() => setFilters(new Set())}
							>
								{copy.clear}
							</button>
						)}
					</fieldset>
					<p className="agents-count" aria-live="polite">
						{copy.showing
							.replace("{shown}", String(visible.length))
							.replace("{total}", String(rows.length))}
					</p>

					<section
						className="agents-scroll"
						aria-label={copy.tableAria}
					>
						<table className="agents-table">
							<thead>
								<tr>
									<SortHeader
										sort={sort}
										onSort={sortBy}
										k="name"
										className="agents-sticky"
									>
										{copy.headers.product}
									</SortHeader>
									<SortHeader sort={sort} onSort={sortBy} k="category">
										{copy.headers.category}
									</SortHeader>
									<SortHeader
										sort={sort}
										onSort={sortBy}
										k="agents"
										title={copy.headers.agentsTitle}
									>
										{copy.headers.agents}
									</SortHeader>
									{FEATURE_ORDER.map((k) => (
										<SortHeader
											sort={sort}
											onSort={sortBy}
											key={k}
											k={k}
											title={copy.features[k].long}
										>
											{copy.features[k].short}
										</SortHeader>
									))}
									<SortHeader
										sort={sort}
										onSort={sortBy}
										k="license"
										title={copy.headers.licenseTitle}
									>
										{copy.headers.license}
									</SortHeader>
									{PLATFORM_ORDER.map((k) => (
										<SortHeader sort={sort} onSort={sortBy} key={k} k={k}>
											{platforms[k]}
										</SortHeader>
									))}
									<th scope="col">{copy.headers.price}</th>
									<SortHeader
										sort={sort}
										onSort={sortBy}
										k="free"
										title={copy.headers.freeCloudTitle}
									>
										{copy.headers.freeCloud}
									</SortHeader>
									<SortHeader
										sort={sort}
										onSort={sortBy}
										k="reputation"
										title={copy.headers.reputationTitle}
									>
										{copy.headers.reputation}
									</SortHeader>
									<SortHeader sort={sort} onSort={sortBy} k="since">
										{copy.headers.since}
									</SortHeader>
									<th scope="col" className="agents-notes-col">
										{copy.headers.notes}
									</th>
								</tr>
							</thead>
							<tbody>
								{visible.map((row) => (
									<AgentRowView key={row.id} row={row} />
								))}
							</tbody>
						</table>
					</section>
				</div>
			</DateLocaleContext.Provider>
		</CopyContext.Provider>
	);
}
