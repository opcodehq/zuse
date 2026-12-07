import type { Act } from "@/components/stageshow/kit/act";
import { Badge } from "@/components/stageshow/kit/controls/Badge";
import { States } from "@/components/stageshow/kit/motion/States";
import { Check } from "@/components/stageshow/kit/parts/Check";
import { Row } from "@/components/stageshow/kit/parts/Row";
import { Stage } from "@/components/stageshow/kit/stage";
import { Bar, Text, Window } from "@/components/stageshow/kit/window";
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

function Busy({ rows }: { rows: number[] }) {
	return (
		<div className="zp-body">
			{rows.map((w, i) => (
				<Row
					key={w}
					pad={0}
					lead={<Check on={i < rows.length - 1} pending={i === rows.length - 1} />}
					title={<Bar w={w} h={7} r={3.5} tone={i < rows.length - 1 ? 3 : 2} />}
				/>
			))}
		</div>
	);
}

export default function ParallelScene() {
	const theme = useSiteTheme();
	return (
		<Stage
			width={720}
			height={420}
			compact={{ below: 600, width: 358, height: 330 }}
			initial={initial}
			poster={poster}
			script={script}
			play="once"
			theme={theme}
			tokens={STAGE_TOKENS[theme]}
			className="zp"
		>
			{(s) => (
				<>
					<Window lights="grey" className="zp-win zp-win--left">
						<div className="zp-head">
							<ProviderLogo provider="claude" />
							<Bar w={110} h={7} tone={3} />
						</div>
						<Busy rows={[150, 120, 170]} />
					</Window>
					<Window title="Migrate billing to v2 API" className="zp-win zp-win--hero">
						<div className="zp-head">
							<ProviderLogo provider="codex" size={16} />
							<span className="zp-agent">Codex</span>
							<span className="zd-chip">
								<AppIcon name="branch" size={12} />
								zuse/billing-v2
							</span>
						</div>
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
							</div>
						</div>
					</Window>
					<Window lights="grey" className="zp-win zp-win--right">
						<div className="zp-head">
							<ProviderLogo provider="gemini" />
							<Bar w={96} h={7} tone={3} />
						</div>
						<Busy rows={[130, 160, 110, 140]} />
					</Window>
				</>
			)}
		</Stage>
	);
}
