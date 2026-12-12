import type { Act } from "@/components/stageshow/kit/act";
import { Badge } from "@/components/stageshow/kit/controls/Badge";
import { States } from "@/components/stageshow/kit/motion/States";
import { Check } from "@/components/stageshow/kit/parts/Check";
import { Row } from "@/components/stageshow/kit/parts/Row";
import { Stage } from "@/components/stageshow/kit/stage";
import { Text, Window } from "@/components/stageshow/kit/window";
import { AppSidebar, type SidebarThread } from "./AppSidebar";
import { AppIcon, ProviderLogo, STAGE_TOKENS, useSiteTheme } from "./zuse-ui";
import "./demos.css";

// A row of windows: three agents on one repository, each in its own
// worktree. The middle Codex session is the story and the only one with
// words; the outer two keep working as filler, cut by the stage. Beats: the
// middle session ticks through its steps and lands on Ready for review.

type S = { done: number; ready: boolean };

const initial: S = { done: 0, ready: false };
const poster: S = { done: 4, ready: true };

const STEPS = [
	"Mapped 14 call sites to the v2 client",
	"Rewrote invoices and refunds",
	"Updated the webhook signatures",
	"Tests passing, 112 of 112",
];

async function script(a: Act<S>) {
	await a.wait(700);
	for (let i = 1; i <= STEPS.length; i++) {
		a.put({ done: i });
		await a.wait(i === STEPS.length ? 600 : 950);
	}
	a.put({ ready: true });
	await a.wait(2400);
}

const FILES = [
	{ path: "billing/client.ts", add: 142, del: 96 },
	{ path: "billing/invoices.ts", add: 88, del: 61 },
];

function threads(s: S): SidebarThread[] {
	return [
		{ title: "Migrate billing to v2 API", agent: "codex", status: s.ready ? "ready" : "working", active: true },
		{ title: "Dark mode tokens", agent: "claude", status: "working" },
		{ title: "Offline cache for the feed", agent: "antigravity", status: s.done >= 3 ? "ready" : "working" },
		{ title: "Bump dependencies", agent: "opencode", status: "pr", meta: "#251" },
	];
}

export default function ParallelScene() {
	const theme = useSiteTheme();
	return (
		<Stage
			width={720}
			height={420}
			compact={{ below: 600, width: 358, height: 400 }}
			initial={initial}
			poster={poster}
			script={script}
			play="once"
			theme={theme}
			tokens={STAGE_TOKENS[theme]}
			className="zp"
		>
			{(s, _rect, layout) => (
				<Window
					title={layout === "wide" ? "Migrate billing to v2 API" : undefined}
					className="zp-win"
					sidebar={layout === "wide" ? <AppSidebar threads={threads(s)} /> : undefined}
					sidebarWidth={206}
					toolbar={
						layout === "wide" ? (
							<span className="zd-chip">
								<AppIcon name="branch" size={11} />
								zuse/billing-v2
							</span>
						) : undefined
					}
				>
					<div className="zp-main">
						<div className="zp-bubble">Move billing to the v2 API. Keep refunds working.</div>
						<div className="zp-head">
							<ProviderLogo provider="codex" size={15} />
							<span className="zp-agent">Codex</span>
							<span className="zp-model">GPT-5.4 · High</span>
							<span className="zp-time">{s.ready ? "6m 48s" : `${2 + s.done}m`}</span>
						</div>
						<div className="zp-activity">Read 32 files · ran 9 commands · 3 agents on this repo</div>
						<div className="zp-body">
							{STEPS.map((step, i) => (
								<Row
									key={step}
									pad={0}
									className="zd-step"
									data-on={i < s.done || undefined}
									lead={<Check on={i < s.done} pending={i === s.done} />}
									title={<Text className="zd-step-label">{step}</Text>}
								/>
							))}
						</div>
						<div className="zp-files" data-show={s.done >= 2 || undefined}>
							{FILES.map((f) => (
								<div key={f.path} className="zp-file">
									<span className="zp-file-path">{f.path}</span>
									<span className="zp-bars" aria-hidden="true">
										{[0, 1, 2, 3, 4].map((n) => (
											<i key={n} data-kind={n < Math.round((f.add / (f.add + f.del)) * 5) ? "add" : "del"} />
										))}
									</span>
									<span className="zd-add">+{f.add}</span>
									<span className="zd-del">−{f.del}</span>
								</div>
							))}
						</div>
						<div className="zp-foot">
							<States
								value={s.ready ? "ready" : "working"}
								align="start"
								states={{
									working: <Badge tone="neutral">Working</Badge>,
									ready: <Badge tone="success">Ready for review</Badge>,
								}}
							/>
							<span className="zp-diffstat">
								<span className="zd-add">+318</span>
								<span className="zd-del">−204</span>
							</span>
							<span className="zp-open" data-ready={s.ready || undefined}>
								<AppIcon name="pullRequest" size={11} />
								Open PR
							</span>
						</div>
					</div>
				</Window>
			)}
		</Stage>
	);
}
