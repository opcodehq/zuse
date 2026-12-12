import type { TableCopy } from "./table-copy";

/** The masthead's at-a-glance numbers for the directory. */
export function AgentsStats({
	copy,
	tools,
	hand,
	categories,
	checked,
}: {
	copy: TableCopy;
	tools: number;
	hand: number;
	categories: number;
	checked: string;
}) {
	const items = [
		{ label: copy.stats.tools, value: tools.toLocaleString("en-US") },
		{ label: copy.stats.hand, value: hand },
		{ label: copy.stats.categories, value: categories },
		{ label: copy.stats.checked, value: checked, small: true },
	];
	return (
		<dl className="agents-stats">
			{items.map((item) => (
				<div key={item.label} className="agents-stat">
					<dt>{item.label}</dt>
					<dd className={item.small ? "agents-stat-small" : undefined}>
						{item.value}
					</dd>
				</div>
			))}
		</dl>
	);
}
