import type { Act } from "@/components/stageshow/kit/act";
import { Badge } from "@/components/stageshow/kit/controls/Badge";
import { Button } from "@/components/stageshow/kit/controls/Button";
import { Popover } from "@/components/stageshow/kit/motion/Popover";
import { States } from "@/components/stageshow/kit/motion/States";
import { Check } from "@/components/stageshow/kit/parts/Check";
import { Menu } from "@/components/stageshow/kit/parts/Menu";
import { Row } from "@/components/stageshow/kit/parts/Row";
import { Stage } from "@/components/stageshow/kit/stage";
import { Text, Window } from "@/components/stageshow/kit/window";
import {
	AppIcon,
	PROVIDERS,
	type Provider,
	ProviderLogo,
	STAGE_TOKENS,
	useSiteTheme,
} from "./zuse-ui";
import { AppSidebar } from "./AppSidebar";
import "./demos.css";

// Agent handoff: a Claude Code thread hits its usage limit. The cursor opens
// Continue with, picks Codex, the plan, transcript and changed files attach
// one by one, and Codex picks the work up on the same branch.
// Real strings: the limit notice, the menu, the attached context, the result.

type S = { menu: boolean; picked: boolean; attached: number; started: boolean };

const initial: S = { menu: false, picked: false, attached: 0, started: false };
const poster: S = { menu: false, picked: true, attached: 3, started: true };

const CONTEXT = ["Plan", "Transcript", "3 changed files"];
const TARGETS: Provider[] = ["codex", "gemini", "opencode"];

async function script(a: Act<S>) {
	await a.wait(800);
	await a.move("continue");
	await a.click();
	a.put({ menu: true });
	await a.wait(500);
	await a.move("pick-codex");
	await a.wait(200);
	await a.click();
	a.put({ menu: false, picked: true });
	await a.wait(500);
	for (let i = 1; i <= CONTEXT.length; i++) {
		a.put({ attached: i });
		await a.wait(380);
	}
	await a.wait(300);
	await a.move("start");
	await a.click();
	a.put({ started: true });
	await a.wait(2600);
}

export default function HandoffScene() {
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
			cursor={{ at: { wide: { x: 560, y: 360 }, compact: { x: 300, y: 380 } } }}
			className="zh"
		>
			{(s, rect, layout) => (
				<>
					<Window
						title={layout === "wide" ? "Fix login redirect loop" : undefined}
						className="zh-win"
						sidebar={
							layout === "wide" ? (
								<AppSidebar
									threads={[
										{
											title: "Fix login redirect loop",
											agent: s.started ? "codex" : "claude",
											status: s.started ? "working" : "limit",
											active: true,
										},
										{ title: "Polish the chat landing", agent: "codex", status: "pr", meta: "#248" },
										{ title: "Add deployment status", agent: "antigravity", status: "ready" },
										{ title: "Server health checks", agent: "opencode", status: "idle", meta: "2h ago" },
									]}
								/>
							) : undefined
						}
						sidebarWidth={206}
						toolbar={
							layout === "wide" ? (
								<span className="zd-chip">
									<AppIcon name="branch" size={11} />
									zuse/fix-login
								</span>
							) : undefined
						}
					>
						<div className="zh-body">
							<div className="zh-bubble">Expired sessions loop on /login. Find the cause.</div>
							<div className="zd-agent">
								<ProviderLogo provider="claude" size={16} />
								<span className="zd-agent-name">Claude Code</span>
								<span className="zd-agent-model">Opus</span>
								<span className="zh-activity">Read 12 files · ran 4 commands</span>
							</div>
							<div className="zd-steps">
								<Row
									pad={0}
									className="zd-step"
									data-on
									lead={<Check on />}
									title={<Text className="zd-step-label">Wrote the plan</Text>}
								/>
								<Row
									pad={0}
									className="zd-step"
									data-on
									lead={<Check on />}
									title={
										<Text className="zd-step-label">Patched session.ts and two tests</Text>
									}
								/>
							</div>
							<div className="zh-limit">
								<div className="zh-limit-text">
									<span className="zh-limit-title">Usage limit reached</span>
									<span className="zh-limit-sub">Claude Code resets in 3 hours</span>
								</div>
								<Button
									variant="secondary"
									size="small"
									data-target="continue"
									data-cursor="pointer"
									data-open={s.menu || undefined}
								>
									Continue with…
								</Button>
							</div>

							<div className="zh-handoff" data-show={s.picked || undefined}>
								<div className="zh-card">
									<div className="zh-card-head">
										<ProviderLogo provider="codex" size={16} />
										<span className="zd-agent-name">Continue in Codex</span>
										<States
											value={s.started ? "started" : "ready"}
											align="end"
											states={{
												ready: (
													<Button
														variant="primary"
														size="small"
														data-target="start"
														data-cursor="pointer"
													>
														Start session
													</Button>
												),
												started: <Badge tone="success">Codex is on it</Badge>,
											}}
										/>
									</div>
									<div className="zh-context">
										{CONTEXT.map((item, i) => (
											<span key={item} className="zh-ctx" data-on={i < s.attached || undefined}>
												<Check on={i < s.attached} size={14} />
												{item}
											</span>
										))}
									</div>
									
								</div>
							</div>
						</div>
					</Window>

					<Popover
						show={s.menu}
						origin="top right"
						className="zh-menu"
						style={{
							left: rect("continue").x + rect("continue").width - 220,
							top: rect("continue").y + rect("continue").height + 6,
						}}
					>
						<Menu
							targets={TARGETS.map((p) => `pick-${p}`)}
							items={TARGETS.map((p) => (
								<span key={p} className="zh-menu-item">
									<ProviderLogo provider={p} />
									<span>{PROVIDERS[p].label}</span>
									<span className="zh-menu-model">{PROVIDERS[p].models[0]}</span>
								</span>
							))}
						/>
					</Popover>
				</>
			)}
		</Stage>
	);
}
