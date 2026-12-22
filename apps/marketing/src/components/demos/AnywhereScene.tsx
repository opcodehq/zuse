import type { Act } from "@/components/stageshow/kit/act";
import { Badge } from "@/components/stageshow/kit/controls/Badge";
import { Segmented } from "@/components/stageshow/kit/controls/Segmented";
import { States } from "@/components/stageshow/kit/motion/States";
import { Check } from "@/components/stageshow/kit/parts/Check";
import { Row } from "@/components/stageshow/kit/parts/Row";
import { Spinner } from "@/components/stageshow/kit/parts/Spinner";
import { LockScreen, Notification, Phone, WALLPAPER } from "@/components/stageshow/kit/phone";
import { Stage } from "@/components/stageshow/kit/stage";
import { Text, Window } from "@/components/stageshow/kit/window";
import { Brand } from "./brands";
import { AppIcon, ProviderLogo, STAGE_TOKENS, useSiteTheme } from "./zuse-ui";
import "./demos.css";

// Local, cloud or your phone: the cursor moves a thread from this computer
// to Zuse Cloud, the cloud computer boots and the agent keeps going; when it
// finishes, the phone beside the window gets the notification.
// Real strings: the environment switch, the status, the notification.

type Env = "local" | "booting" | "cloud";
type S = { env: Env; done: number; notify: boolean };

const initial: S = { env: "local", done: 1, notify: false };
const poster: S = { env: "cloud", done: 3, notify: true };

const STEPS = [
	{ label: "Upgraded React to 19.3", where: "this Mac" },
	{ label: "Fixed 9 type errors", where: "cloud" },
	{ label: "Build and tests passing", where: "cloud" },
];

async function script(a: Act<S>) {
	await a.wait(800);
	await a.move("env-cloud");
	await a.click();
	a.put({ env: "booting" });
	await a.wait(1200);
	a.put({ env: "cloud" });
	await a.wait(700);
	a.put({ done: 2 });
	await a.wait(900);
	a.put({ done: 3 });
	await a.wait(600);
	a.put({ notify: true });
	await a.wait(2800);
}

export default function AnywhereScene() {
	const theme = useSiteTheme();
	return (
		<Stage
			width={720}
			height={420}
			compact={{ below: 600, width: 358, height: 440 }}
			initial={initial}
			poster={poster}
			script={script}
			play="once"
			theme={theme}
			tokens={STAGE_TOKENS[theme]}
			cursor={{ at: { wide: { x: 300, y: 330 }, compact: { x: 200, y: 330 } } }}
			className="za"
		>
			{(s, _rect, layout) => (
				<>
					<Window
						title={layout === "wide" ? "Upgrade to React 19" : undefined}
						className="za-win"
						toolbar={
							<Segmented
								className="za-env"
								value={s.env === "local" ? 0 : 1}
								targets={["env-local", "env-cloud"]}
								items={[
									<span key="l" className="za-env-item">
										<AppIcon name="monitor" size={12} />
										Local
									</span>,
									<span key="c" className="za-env-item">
										<AppIcon name="cloud" size={12} />
										Cloud
									</span>,
								]}
							/>
						}
					>
						<div className="za-body">
							<div className="za-prompt">Upgrade to React 19 and fix whatever breaks.</div>
							<div className="zd-agent">
								<ProviderLogo provider="codex" size={16} />
								<span className="zd-agent-name">Codex</span>
								<span className="zd-agent-model">GPT-5.4 · High</span>
							</div>
							<div className="za-status">
								<States
									value={s.env}
									align="start"
									states={{
										local: (
											<span className="za-status-row">
												<span className="za-env-icon">
													<AppIcon name="monitor" size={14} />
												</span>
												<span className="za-env-text">
													Running on this Mac
													<span className="za-spec">acme/web · worktree</span>
												</span>
											</span>
										),
										booting: (
											<span className="za-status-row">
												<span className="za-env-icon">
													<Spinner size={14} />
												</span>
												<span className="za-env-text">
													Starting a cloud computer
													<span className="za-spec">moving 3 changes</span>
												</span>
											</span>
										),
										cloud: (
											<span className="za-status-row" data-cloud>
												<span className="za-env-icon">
													<AppIcon name="cloud" size={14} />
												</span>
												<span className="za-env-text">
													Running in Zuse Cloud
													<span className="za-spec">Ubuntu 24.04 · 8 vCPU · 16 GB</span>
												</span>
												<span className="za-live">live</span>
											</span>
										),
									}}
								/>
							</div>
							<div className="zd-steps">
								{STEPS.map((step, i) => (
									<Row
										key={step.label}
										pad={0}
										className="zd-step"
										data-on={i < s.done || undefined}
										lead={<Check on={i < s.done} pending={i === s.done} />}
										title={<Text className="zd-step-label">{step.label}</Text>}
									>
										<span className="za-step-where">{i < s.done ? step.where : ""}</span>
									</Row>
								))}
							</div>
							<div className="za-done" data-show={s.done >= 3 || undefined}>
								<div className="za-files">
									<span className="za-files-head">
										<AppIcon name="note" size={12} />
										11 files changed
									</span>
									<span className="zd-add">+186</span>
									<span className="zd-del">−142</span>
								</div>
								<div className="za-foot">
									<Badge tone="success">Ready for review</Badge>
									<span className="za-time">Worked for 7m 32s</span>
								</div>
							</div>
						</div>
					</Window>

					<Phone width={240} frame="pro" dark wallpaper={WALLPAPER} className="za-phone">
						<LockScreen size="satellite" stack="top">
							<div className="za-note" data-show={s.notify || undefined}>
								<Notification
									icon={<img src="/app-icon-72.webp" alt="" width={24} height={24} loading="lazy" decoding="async" className="za-note-icon" />}
									title="Ready for review"
									body="Upgrade to React 19 · Build and tests passing"
								/>
							</div>
							<div className="za-note-old">
								<Notification
									icon={
										<span className="za-note-slack">
											<Brand name="slack" size={18} />
										</span>
									}
									title="#eng-web"
									time="8m ago"
									body="Maya: @zuse can you take the React 19 upgrade?"
								/>
							</div>
						</LockScreen>
					</Phone>
				</>
			)}
		</Stage>
	);
}
