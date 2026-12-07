import type { Act } from "@/components/stageshow/kit/act";
import { Badge } from "@/components/stageshow/kit/controls/Badge";
import { Segmented } from "@/components/stageshow/kit/controls/Segmented";
import { Collapse } from "@/components/stageshow/kit/motion/Collapse";
import { States } from "@/components/stageshow/kit/motion/States";
import { Check } from "@/components/stageshow/kit/parts/Check";
import { Row } from "@/components/stageshow/kit/parts/Row";
import { Spinner } from "@/components/stageshow/kit/parts/Spinner";
import { LockScreen, Notification, Phone, WALLPAPER } from "@/components/stageshow/kit/phone";
import { Stage } from "@/components/stageshow/kit/stage";
import { Text, Window } from "@/components/stageshow/kit/window";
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

const STEPS = ["Upgraded React to 19.3", "Fixed 9 type errors", "Build and tests passing"];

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
							<div className="zd-agent">
								<ProviderLogo provider="codex" size={16} />
								<span className="zd-agent-name">Codex</span>
								<span className="zd-agent-model">GPT-5.4</span>
							</div>
							<div className="za-status">
								<States
									value={s.env}
									align="start"
									states={{
										local: (
											<span className="za-status-row">
												<AppIcon name="monitor" size={14} />
												Running on this Mac
											</span>
										),
										booting: (
											<span className="za-status-row">
												<Spinner size={14} />
												Starting a cloud computer
											</span>
										),
										cloud: (
											<span className="za-status-row">
												<AppIcon name="cloud" size={14} />
												Running in Zuse Cloud
											</span>
										),
									}}
								/>
							</div>
							<div className="zd-steps">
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
							<Collapse open={s.done >= 3}>
								<div className="za-foot">
									<Badge tone="success">Ready for review</Badge>
								</div>
							</Collapse>
						</div>
					</Window>

					<Phone width={240} frame="pro" dark wallpaper={WALLPAPER} className="za-phone">
						<LockScreen size="satellite" stack="top">
							<div className="za-note" data-show={s.notify || undefined}>
								<Notification
									icon={<img src="/app-icon.png" alt="" className="za-note-icon" />}
									title="Ready for review"
									body="Upgrade to React 19 · Build and tests passing"
								/>
							</div>
						</LockScreen>
					</Phone>
				</>
			)}
		</Stage>
	);
}
