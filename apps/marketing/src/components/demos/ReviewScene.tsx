import type { Act } from "@/components/stageshow/kit/act";
import { States } from "@/components/stageshow/kit/motion/States";
import { Check } from "@/components/stageshow/kit/parts/Check";
import { Spinner } from "@/components/stageshow/kit/parts/Spinner";
import { Stage } from "@/components/stageshow/kit/stage";
import { Window } from "@/components/stageshow/kit/window";
import { AppIcon, ProviderLogo, STAGE_TOKENS, useSiteTheme } from "./zuse-ui";
import "./demos.css";

// Review before it ships, drawn like the app's Changes pane: the thread on the
// left, the branch's changes on the right with a checkbox per file and the
// first file's diff open. The cursor leaves a stray debug log out, commits
// the other three and pushes; the pull request opens with its checks passing.

type Push = "idle" | "committing" | "pushing" | "done";
type S = { excluded: boolean; push: Push; pr: boolean };

const initial: S = { excluded: false, push: "idle", pr: false };
const poster: S = { excluded: true, push: "done", pr: true };

// The stray log sits third, so its row is on screen; the open file's diff
// comes last and runs off the bottom like a scrolled pane.
const FILES = [
	{ name: "session.test.ts", dir: "auth", add: 38, del: 0 },
	{ name: "login.tsx", dir: "routes", add: 6, del: 2 },
	{ name: "debug.log", dir: "scratch", add: 120, del: 0 },
	{ name: "session.ts", dir: "auth", add: 12, del: 4 },
];
const STRAY = 2;
const OPEN = 3;

type Line = { a?: number; b?: number; kind?: "add" | "del"; code: string };
const DIFF: Line[] = [
	{ a: 14, b: 14, code: "export async function guard(req) {" },
	{ a: 15, b: 15, code: "  const session = await read(req);" },
	{ a: 16, kind: "del", code: '  if (!session) return redirect("/login");' },
	{ b: 16, kind: "add", code: "  if (!session || session.expired) {" },
	{ b: 17, kind: "add", code: "    await clearSession(req);" },
	{ b: 18, kind: "add", code: '    return redirect("/login?expired=1");' },
	{ b: 19, kind: "add", code: "  }" },
	{ a: 17, b: 20, code: "  return next();" },
];

async function script(a: Act<S>) {
	await a.wait(900);
	await a.move(`file-${STRAY}`);
	await a.wait(150);
	await a.click();
	a.put({ excluded: true });
	await a.wait(700);
	await a.move("commit");
	await a.click();
	a.put({ push: "committing" });
	await a.wait(800);
	a.put({ push: "pushing" });
	await a.wait(900);
	a.put({ push: "done" });
	await a.wait(300);
	a.put({ pr: true });
	await a.wait(2600);
}

function Changes({ s }: { s: S }) {
	const kept = FILES.filter((_, i) => !(i === STRAY && s.excluded));
	const count = kept.length;
	const add = kept.reduce((n, f) => n + f.add, 0);
	const del = kept.reduce((n, f) => n + f.del, 0);
	return (
		<div className="zr-pane">
			<div className="zr-pane-top">
				<span className="zr-scope">
					Branch changes
					<svg viewBox="0 0 16 16" width="9" height="9" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" aria-hidden="true">
						<path d="m4 6 4 4 4-4" />
					</svg>
				</span>
				<span className="zr-tools">
					<AppIcon name="search" size={12} />
					<AppIcon name="note" size={12} />
				</span>
			</div>
			<div className="zr-branch">
				<AppIcon name="branch" size={11} />
				zuse/fix-login
			</div>
			<div className="zr-summary">
				<span>
					Branch · {count} files <span className="zd-add">+{add}</span> <span className="zd-del">−{del}</span>
				</span>
				<span className="zr-link">Deselect all</span>
			</div>
			<div className="zr-actions">
				<span className="zr-btn zr-btn-primary" data-target="commit" data-cursor="pointer" data-busy={s.push === "committing" || undefined}>
					<States
						value={s.push === "idle" ? "idle" : s.push === "committing" ? "busy" : "done"}
						align="start"
						states={{
							idle: <span>Commit {count} files</span>,
							busy: (
								<span className="zr-btn-row">
									<Spinner size={10} /> Committing
								</span>
							),
							done: (
								<span className="zr-btn-row">
									<svg viewBox="0 0 16 16" width="10" height="10" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
										<path d="m3.5 8.5 3 3 6-7" />
									</svg>
									Committed
								</span>
							),
						}}
					/>
				</span>
				<span className="zr-btn" data-busy={s.push === "pushing" || undefined}>
					{s.push === "pushing" ? (
						<span className="zr-btn-row">
							<Spinner size={10} /> Pushing
						</span>
					) : s.push === "done" ? (
						"Pushed"
					) : (
						"Push"
					)}
				</span>
			</div>
			<div className="zr-list">
				{FILES.map((f, i) => {
					const on = !(i === STRAY && s.excluded);
					return (
						<div key={f.name} className="zr-file" data-open={i === OPEN || undefined} data-off={on ? undefined : true} data-target={`file-${i}`} data-cursor="pointer">
							<Check on={on} size={13} />
							<span className="zr-file-name">{f.name}</span>
							<span className="zr-file-dir">{f.dir}</span>
							<span className="zr-stat">
								<span className="zd-add">+{f.add}</span>
								{f.del > 0 && <span className="zd-del">−{f.del}</span>}
							</span>
							<svg className="zr-chev" viewBox="0 0 16 16" width="9" height="9" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" aria-hidden="true">
								<path d={i === OPEN ? "m4 6 4 4 4-4" : "m6 4 4 4-4 4"} />
							</svg>
						</div>
					);
				}).flatMap((row, i) =>
					i === OPEN
						? [
								row,
								<div key="diff" className="zr-diff">
									<div className="zr-hunk">@@ -14,4 +14,7 @@ guard</div>
									{DIFF.map((l) => (
										<div key={`${l.a}-${l.b}`} className="zr-line" data-kind={l.kind}>
											<span className="zr-ln">{l.a ?? ""}</span>
											<span className="zr-ln">{l.b ?? ""}</span>
											<span className="zr-sign">{l.kind === "add" ? "+" : l.kind === "del" ? "−" : ""}</span>
											<span className="zr-code">{l.code}</span>
										</div>
									))}
								</div>,
							]
						: [row],
				)}
			</div>
		</div>
	);
}

export default function ReviewScene() {
	const theme = useSiteTheme();
	return (
		<Stage
			width={720}
			height={420}
			compact={{ below: 600, width: 358, height: 420 }}
			initial={initial}
			poster={poster}
			script={script}
			play="once"
			theme={theme}
			tokens={STAGE_TOKENS[theme]}
			cursor={{ at: { wide: { x: 470, y: 120 }, compact: { x: 260, y: 90 } } }}
			className="zr"
		>
			{(s, _rect, layout) => (
				<Window className="zr-win" title={layout === "wide" ? "Fix redirect loop" : undefined}>
					<div className="zr-body">
						{layout === "wide" && (
							<div className="zr-chat">
								<div className="zr-bubble">Sessions that expire send people into a redirect loop. Fix it?</div>
								<div className="zr-agent">
									<ProviderLogo provider="claude" size={14} />
									<span>Claude Code</span>
								</div>
								<p className="zr-reply">
									The guard only checked for a missing session. Expired ones now clear the cookie and land on the login page with a notice.
								</p>
								<span className="zr-edited">Edited 4 files · ran 3 commands</span>
								<div className="zr-pr" data-show={s.pr || undefined}>
									<span className="zr-pr-icon">
										<AppIcon name="pullRequest" size={12} />
									</span>
									<span className="zr-pr-text">
										<b>#482 Fix redirect loop</b>
										<span>Checks passing · ready to merge</span>
									</span>
								</div>
							</div>
						)}
						<Changes s={s} />
					</div>
				</Window>
			)}
		</Stage>
	);
}
