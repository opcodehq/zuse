import { Plus } from "lucide-react";
import { Fragment, type ReactNode, useMemo } from "react";

/* A small unified-diff renderer for the guided review demo: line numbers,
   hunk separators, a gutter "+" that starts a comment, selected lines and
   annotations under a line. */

export type Side = "additions" | "deletions";
export type SelectedLineRange = {
	start: number;
	end: number;
	side?: Side;
	endSide?: Side;
};
export type DiffLineAnnotation<T> = { side: Side; lineNumber: number; metadata: T };

type Line = { kind: "context" | "add" | "remove"; text: string; oldLine: number; newLine: number };
type Hunk = { header: string; context: string; oldStart: number; newStart: number; hidden: number; lines: Line[] };
type ParsedPatch = { path: string; hunks: Hunk[] };

const HUNK = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@ ?(.*)$/;

export function parsePatch(patch: string): ParsedPatch {
	let path = "";
	const hunks: Hunk[] = [];
	let hunk: Hunk | null = null;
	let oldLine = 0;
	let newLine = 0;
	let nextNew = 1;
	for (const raw of patch.split("\n")) {
		const match = raw.match(HUNK);
		if (match) {
			oldLine = Number(match[1]);
			newLine = Number(match[3]);
			hunk = {
				header: raw,
				context: match[5] ?? "",
				oldStart: oldLine,
				newStart: newLine,
				hidden: Math.max(0, newLine - nextNew),
				lines: [],
			};
			hunks.push(hunk);
			continue;
		}
		if (!hunk) {
			if (raw.startsWith("+++ ") && raw !== "+++ /dev/null") path = raw.slice(4).replace(/^b\//, "");
			else if (raw.startsWith("--- ") && !path && raw !== "--- /dev/null") path = raw.slice(4).replace(/^a\//, "");
			continue;
		}
		if (raw.startsWith("\\")) continue;
		const sign = raw[0];
		const text = raw.slice(1);
		if (sign === "+") hunk.lines.push({ kind: "add", text, oldLine: 0, newLine: newLine++ });
		else if (sign === "-") hunk.lines.push({ kind: "remove", text, oldLine: oldLine++, newLine: 0 });
		else if (sign === " " || raw === "")
			hunk.lines.push({ kind: "context", text, oldLine: oldLine++, newLine: newLine++ });
		nextNew = newLine;
	}
	// A trailing empty line from the final newline is not part of the diff.
	const last = hunks.at(-1)?.lines;
	if (last?.at(-1)?.kind === "context" && last.at(-1)?.text === "") last.pop();
	return { path, hunks };
}

const lineKey = (side: Side, lineNumber: number) => `${side}:${lineNumber}`;

export function PatchView<T>({
	patch,
	options,
	lineAnnotations = [],
	selectedLines = null,
	renderAnnotation,
	renderHeaderMetadata,
}: {
	patch: string;
	options?: { onGutterUtilityClick?: (range: SelectedLineRange) => void };
	lineAnnotations?: DiffLineAnnotation<T>[];
	selectedLines?: SelectedLineRange | null;
	renderAnnotation?: (annotation: DiffLineAnnotation<T>) => ReactNode;
	renderHeaderMetadata?: () => ReactNode;
}) {
	const parsed = useMemo(() => parsePatch(patch), [patch]);
	const annotationsByLine = useMemo(() => {
		const map = new Map<string, DiffLineAnnotation<T>[]>();
		for (const annotation of lineAnnotations) {
			const key = lineKey(annotation.side, annotation.lineNumber);
			map.set(key, [...(map.get(key) ?? []), annotation]);
		}
		return map;
	}, [lineAnnotations]);
	const onGutter = options?.onGutterUtilityClick;
	const selectedSide = selectedLines?.side ?? selectedLines?.endSide ?? "additions";

	return (
		<div className="grd-patch">
			<div className="grd-patch-head">
				<span className="grd-patch-path">{parsed.path}</span>
				{renderHeaderMetadata?.()}
			</div>
			{parsed.hunks.length === 0 ? (
				<p className="grd-patch-empty">No line changes to show.</p>
			) : (
				parsed.hunks.map((hunk) => (
					<Fragment key={hunk.header}>
						<div className="grd-patch-sep">
							<span>{hunk.hidden > 0 ? `${hunk.hidden} unmodified lines` : "⋯"}</span>
							{hunk.context ? <code>{hunk.context}</code> : null}
						</div>
						{hunk.lines.map((line) => {
							const side: Side = line.kind === "remove" ? "deletions" : "additions";
							const number = side === "deletions" ? line.oldLine : line.newLine;
							const annotations = [
								...(annotationsByLine.get(lineKey(side, number)) ?? []),
								...(line.kind === "context" ? (annotationsByLine.get(lineKey("deletions", line.oldLine)) ?? []) : []),
							];
							const selected =
								selectedLines !== null &&
								selectedSide === side &&
								number >= selectedLines.start &&
								number <= selectedLines.end;
							return (
								<Fragment key={`${line.kind}-${line.oldLine}-${line.newLine}`}>
									<div className="grd-patch-line" data-kind={line.kind} data-selected={selected || undefined}>
										<span className="grd-patch-num">
											{onGutter ? (
												<button
													type="button"
													className="grd-patch-add"
													aria-label={`Comment on line ${number}`}
													onClick={() => onGutter({ start: number, end: number, side, endSide: side })}
												>
													<Plus aria-hidden />
												</button>
											) : null}
											{number}
										</span>
										<span className="grd-patch-code">{line.text || " "}</span>
									</div>
									{annotations.map((annotation) => (
										<div
											key={`${annotation.side}-${annotation.lineNumber}-${annotations.indexOf(annotation)}`}
											className="grd-patch-annotation"
										>
											{renderAnnotation?.(annotation)}
										</div>
									))}
								</Fragment>
							);
						})}
					</Fragment>
				))
			)}
		</div>
	);
}
