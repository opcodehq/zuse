import type { Act } from "@/components/stageshow/kit/act";
import { Badge } from "@/components/stageshow/kit/controls/Badge";
import { Button } from "@/components/stageshow/kit/controls/Button";
import { Collapse } from "@/components/stageshow/kit/motion/Collapse";
import { States } from "@/components/stageshow/kit/motion/States";
import { Check } from "@/components/stageshow/kit/parts/Check";
import { Row } from "@/components/stageshow/kit/parts/Row";
import { Spinner } from "@/components/stageshow/kit/parts/Spinner";
import { Stage } from "@/components/stageshow/kit/stage";
import { Text, Window } from "@/components/stageshow/kit/window";
import { AppIcon, STAGE_TOKENS, useSiteTheme } from "./zuse-ui";
import "./demos.css";

// Review before it ships: the branch's changed files beside the diff. The
// cursor leaves a stray debug log out of the commit, commits the other three
// and pushes; the pull request opens with its checks passing.
// Real strings: the file names, the diff, the commit button, the result.

type Push = "idle" | "pushing" | "done";
type S = { excluded: boolean; push: Push; pr: boolean };

const initial: S = { excluded: false, push: "idle", pr: false };
const poster: S = { excluded: true, push: "done", pr: true };

const FILES = [
	{ name: "auth/session.ts", add: 12, del: 4 },
	{ name: "auth/session.test.ts", add: 38, del: 0 },
	{ name: "routes/login.tsx", add: 6, del: 2 },
	{ name: "scratch/debug.log", add: 120, del: 0 },
];

async function script(a: Act<S>) {
	await a.wait(800);
	await a.move("file-3");
	await a.wait(150);
	await a.click();
	a.put({ excluded: true });
	await a.wait(600);
	await a.move("commit");
	await a.click();
	a.put({ push: "pushing" });
	await a.wait(1100);
	a.put({ push: "done" });
	await a.wait(400);
	a.put({ pr: true });
	await a.wait(2600);
}

function Files({ s }: { s: S }) {
	return (
		<div className="zr-files">
			<div className="zd-section">
				<AppIcon name="branch" size={12} />
				<span>Changed files</span>
			</div>
			{FILES.map((f, i) => {
				const on = !(i === 3 && s.excluded);
				return (
					<Row
						key={f.name}
						pad={0}
						className="zr-file"
						selected={i === 0}
						data-off={on ? undefined : true}
						data-target={`file-${i}`}
						data-cursor="pointer"
						lead={<Check on={on} size={14} />}
						title={<Text className="zr-file-name">{f.name}</Text>}
						meta={
							<span className="zr-stat">
								<span className="zd-add">+{f.add}</span>
								{f.del > 0 && <span className="zd-del">−{f.del}</span>}
							</span>
						}
					/>
				);
			})}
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
				<Window
					className="zr-win"
					sidebar={layout === "wide" ? <Files s={s} /> : undefined}
					sidebarWidth={250}
					title="Review"
				>
					<div className="zr-main">
						{layout === "compact" && <Files s={s} />}
						{layout === "wide" && (
							<div className="zd-diff">
								<div className="zd-diff-head">
									<span className="zd-diff-file">auth/session.ts</span>
									<span className="zd-add">+12</span>
									<span className="zd-del">−4</span>
								</div>
								<div className="zd-diff-lines">
									<div className="zd-line">export async function guard(req) {"{"}</div>
									<div className="zd-line">{"  "}const session = await read(req);</div>
									<div className="zd-line" data-kind="del">
										{"  "}if (!session) return redirect("/login");
									</div>
									<div className="zd-line" data-kind="add">
										{"  "}if (!session || session.expired) {"{"}
									</div>
									<div className="zd-line" data-kind="add">
										{"    "}await clearSession(req);
									</div>
									<div className="zd-line" data-kind="add">
										{"    "}return redirect("/login?expired=1");
									</div>
									<div className="zd-line" data-kind="add">
										{"  }"}
									</div>
									<div className="zd-line">{"  "}return next();</div>
								</div>
							</div>
						)}
						<div className="zr-commit">
							<span className="zr-message">Fix redirect loop on expired sessions</span>
							<Button
								variant="primary"
								size="small"
								data-target="commit"
								data-cursor="pointer"
								icon={
									<States
										value={s.push}
										states={{
											idle: <AppIcon name="arrowUp" size={12} />,
											pushing: <Spinner size={12} />,
											done: <AppIcon name="pullRequest" size={12} />,
										}}
									/>
								}
							>
								{s.excluded ? "Commit 3 files & push" : "Commit 4 files & push"}
							</Button>
						</div>
						<Collapse open={s.pr}>
							<div className="zr-pr">
								<AppIcon name="pullRequest" size={14} />
								<span className="zr-pr-title">Pull request #482 opened</span>
								<Badge tone="success">Checks passing</Badge>
							</div>
						</Collapse>
					</div>
				</Window>
			)}
		</Stage>
	);
}
