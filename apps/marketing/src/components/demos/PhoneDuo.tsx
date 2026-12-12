import type { Act } from "@/components/stageshow/kit/act";
import { Phone } from "@/components/stageshow/kit/phone";
import { Stage } from "@/components/stageshow/kit/stage";
import { Brand } from "./brands";
import { AppIcon, ProviderLogo, STAGE_TOKENS, useSiteTheme } from "./zuse-ui";
import "./hero-phone.css";

// The same run on both phones. iPhone follows the SwiftUI app (apps/ios/App:
// ChatHeaderTitle, TranscriptItems, the floating composer); Android follows the
// Compose app (apps/android: Material 3 top bar, the 16/4/16/16 user bubble,
// the pill composer) and asks for an approval that gets tapped.

const time = (s: number) => (s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`);

const Chevron = () => (
	<svg viewBox="0 0 8 12" width="6" height="9" aria-hidden="true">
		<path d="m2 2 4 4-4 4" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
	</svg>
);

/* ---------- iPhone ---------- */

type I = { finished: boolean; seconds: number };
const iInitial: I = { finished: false, seconds: 64 };
const iPoster: I = { finished: true, seconds: 78 };

async function iScript(a: Act<I>) {
	for (let s = 65; s <= 78; s++) {
		await a.wait(200);
		a.put({ seconds: s });
	}
	await a.wait(250);
	a.put({ finished: true });
	await a.wait(4200);
	a.put({ finished: false, seconds: 64 });
	await a.wait(300);
}

export function IosRun() {
	const theme = useSiteTheme();
	return (
		<Stage width={300} height={610} initial={iInitial} poster={iPoster} script={iScript} play="loop" theme={theme} tokens={STAGE_TOKENS[theme]} unframed className="zip">
			{(s) => (
				<Phone width={280} frame="pro" dark={theme === "dark"} className="zip-phone">
					<div className="zip-screen">
						<header className="zip-nav">
							<span className="zip-back" aria-hidden="true">
								<svg viewBox="0 0 12 20" width="11" height="19">
									<path d="M10 2 2 10l8 8" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round" />
								</svg>
							</span>
							<div className="zip-title">
								<span className="zip-title-main">Fix the flaky checkout test</span>
								<span className="zip-title-sub">
									acme/web · fix-checkout ·{" "}
									<span className="zip-pr">
										<AppIcon name="pullRequest" size={10} className="zip-pr-icon" />
										#482
									</span>
								</span>
								<span className="zip-dots" aria-hidden="true">
									<i data-on />
									<i />
								</span>
							</div>
							<span className="zip-more" aria-hidden="true">
								<i />
								<i />
								<i />
							</span>
						</header>
						<div className="zip-transcript">
							<div className="zip-user">The checkout test fails about one run in five. Can you fix it?</div>
							<div className="zip-activity">
								Ran 4 commands · read 6 files
								<Chevron />
							</div>
							{s.finished ? (
								<div className="zip-reply">
									<p>
										Found it: the retry fired before <code>saveCart()</code> resolved. I awaited the save and added a regression
										test; 50 runs in a row pass.
									</p>
									<div className="zip-changes">
										<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
											<path d="M4 1.5h5.5L13 5v9.5H4z M9.5 1.5V5H13" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
										</svg>
										<span className="zip-file">3 files changed</span>
										<span className="zip-add">+38</span>
										<span className="zip-del">−12</span>
										<Chevron />
									</div>
									<p className="zip-meta">Worked for {time(s.seconds)} · 9:41 AM</p>
								</div>
							) : (
								<div className="zip-live">
									<span className="zip-spinner" />
									<span className="zip-shimmer">Running pnpm test checkout</span>
									<span className="zip-timer">{time(s.seconds)}</span>
								</div>
							)}
						</div>
						<div className="zip-fade" />
						<div className="zip-composer">
							<span className="zip-plus" aria-hidden="true">
								<svg viewBox="0 0 16 16" width="15" height="15">
									<path d="M8 2v12M2 8h12" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
								</svg>
							</span>
							<span className="zip-placeholder">{s.finished ? "Ask Zuse" : "Send a follow-up…"}</span>
							<span className="zip-model">
								<ProviderLogo provider="claude" size={13} />
								Opus
							</span>
							<span className="zip-send" data-running={!s.finished || undefined} aria-hidden="true">
								{s.finished ? (
									<svg viewBox="0 0 16 16" width="13" height="13">
										<path d="M8 13V3M3.5 7.5 8 3l4.5 4.5" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" />
									</svg>
								) : (
									<i />
								)}
							</span>
						</div>
					</div>
				</Phone>
			)}
		</Stage>
	);
}

/* ---------- Android ---------- */

type A = { step: 0 | 1 | 2 | 3 };
const aInitial: A = { step: 0 };
const aPoster: A = { step: 3 };

async function aScript(a: Act<A>) {
	await a.wait(1600);
	a.put({ step: 1 }); // pressed
	await a.wait(350);
	a.put({ step: 2 }); // running
	await a.wait(1800);
	a.put({ step: 3 }); // done
	await a.wait(3800);
	a.put({ step: 0 });
	await a.wait(300);
}

export function AndroidRun() {
	const theme = useSiteTheme();
	return (
		<Stage width={300} height={650} initial={aInitial} poster={aPoster} script={aScript} play="loop" theme={theme} tokens={STAGE_TOKENS[theme]} unframed className="zan">
			{(s) => (
				<Phone width={280} frame="android" dark={theme === "dark"} status={false} className="zan-phone">
					<div className="zan-screen">
						{/* Android's own status bar: time and notification icons left, battery percentage right */}
						<div className="zan-status">
							<span className="zan-status-left">
								9:41
								<span className="zan-notif">
									<Brand name="zuse" size={11} />
								</span>
								<span className="zan-notif">
									<Brand name="slack" size={11} />
								</span>
							</span>
							<span className="zan-status-right">
								<svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true">
									<path d="M8 13.5 1 6a10 10 0 0 1 14 0z" fill="currentColor" />
								</svg>
								<svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true">
									<path d="M15 2v12H1z" fill="currentColor" />
								</svg>
								<span className="zan-battery">
									<i />
								</span>
								87%
							</span>
						</div>
						<header className="zan-bar">
							<svg viewBox="0 0 24 24" width="24" height="24" aria-hidden="true">
								<path d="M20 11H7.8l5.6-5.6L12 4l-8 8 8 8 1.4-1.4L7.8 13H20z" fill="currentColor" />
							</svg>
							<div className="zan-title">
								<span className="zan-title-main">Add notification settings</span>
								<span className="zan-title-sub">
									<Brand name="codex" size={12} /> Codex · acme/web
								</span>
							</div>
							<svg viewBox="0 0 24 24" width="24" height="24" aria-hidden="true">
								<circle cx="12" cy="5" r="2" fill="currentColor" />
								<circle cx="12" cy="12" r="2" fill="currentColor" />
								<circle cx="12" cy="19" r="2" fill="currentColor" />
							</svg>
						</header>
						<div className="zan-transcript">
							<div className="zan-user">Add the notification preferences from ENG-142, then migrate staging.</div>
							<div className="zan-tool">
								<span className="zan-tool-dot" />
								Edited 4 files · ran 2 commands
							</div>
							<div className="zan-card" data-step={s.step}>
								<div className="zan-card-head">
									<span className="zan-card-icon">
										<svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true">
											<path d="M12 2 4 5v6c0 5 3.4 9.7 8 11 4.6-1.3 8-6 8-11V5l-8-3Z" fill="none" stroke="currentColor" strokeWidth="2" strokeLinejoin="round" />
										</svg>
									</span>
									{s.step >= 2 ? "Approved" : "Approval needed"}
								</div>
								<p className="zan-card-text">Run database migrations on staging?</p>
								<code className="zan-code">pnpm db:migrate --env staging</code>
								{s.step < 2 ? (
									<div className="zan-actions">
										<span className="zan-btn zan-btn-tonal">Deny</span>
										<span className="zan-btn zan-btn-filled" data-pressed={s.step === 1 || undefined}>
											Approve
										</span>
									</div>
								) : (
									<div className="zan-result">
										{s.step === 2 ? <span className="zan-spinner" /> : <span className="zan-check">✓</span>}
										{s.step === 2 ? "Migrating…" : "3 migrations applied"}
									</div>
								)}
							</div>
							{s.step === 3 && <p className="zan-reply">Done. The settings panel is live on the preview, and staging is migrated.</p>}
						</div>
						<div className="zan-composer">
							<span className="zan-icon-btn">
								<svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
									<path d="M19 13h-6v6h-2v-6H5v-2h6V5h2v6h6z" fill="currentColor" />
								</svg>
							</span>
							<span className="zan-placeholder">Message</span>
							<span className="zan-chip">
								<Brand name="codex" size={12} /> GPT-5.4
							</span>
							<span className="zan-send">
								<svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
									<path d="M4 12l1.4 1.4L11 7.8V20h2V7.8l5.6 5.6L20 12l-8-8z" fill="currentColor" />
								</svg>
							</span>
						</div>
					</div>
				</Phone>
			)}
		</Stage>
	);
}
