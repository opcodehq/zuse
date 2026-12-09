import type { Act } from "@/components/stageshow/kit/act";
import { Phone } from "@/components/stageshow/kit/phone";
import { Stage } from "@/components/stageshow/kit/stage";
import { AppIcon, ProviderLogo, STAGE_TOKENS, useSiteTheme } from "./zuse-ui";
import "./hero-phone.css";

// The hero's satellite: a chat on Zuse for iPhone, drawn from the SwiftUI app
// (apps/ios/App: ChatHeaderTitle, TranscriptItems, the floating composer).
// The agent finishes its turn while you watch: the live line ticks, then the
// reply, the changes card and the meta line land.

type S = { finished: boolean; seconds: number };

const initial: S = { finished: false, seconds: 58 };
const poster: S = { finished: true, seconds: 72 };

async function script(a: Act<S>) {
	for (let s = 59; s <= 72; s++) {
		await a.wait(220);
		a.put({ seconds: s });
	}
	await a.wait(300);
	a.put({ finished: true });
	await a.wait(3000);
}

const time = (s: number) => (s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`);

const Chevron = () => (
	<svg viewBox="0 0 8 12" width="6" height="9" aria-hidden="true">
		<path d="m2 2 4 4-4 4" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
	</svg>
);

export default function HeroPhone() {
	const theme = useSiteTheme();
	return (
		<Stage
			width={300}
			height={610}
			initial={initial}
			poster={poster}
			script={script}
			play="once"
			theme={theme}
			tokens={STAGE_TOKENS[theme]}
			unframed
			className="zip"
		>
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
								<span className="zip-title-main">Review current changes</span>
								<span className="zip-title-sub">
									forkzero · review-current ·{" "}
									<span className="zip-pr">
										<AppIcon name="pullRequest" size={10} className="zip-pr-icon" />
										#251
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
							<div className="zip-user">Review my branch before I open the PR.</div>
							<div className="zip-activity">
								Ran 3 commands · read 9 files
								<Chevron />
							</div>
							{s.finished ? (
								<div className="zip-reply">
									<p>
										Two things before the PR: <code>retry_upload</code> retries on 4xx responses, and the new settings row has
										no focus style. Fixed both; tests pass.
									</p>
									<div className="zip-changes">
										<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
											<path d="M4 1.5h5.5L13 5v9.5H4z M9.5 1.5V5H13" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinejoin="round" />
										</svg>
										<span className="zip-file">2 files changed</span>
										<span className="zip-add">+14</span>
										<span className="zip-del">−3</span>
										<Chevron />
									</div>
									<p className="zip-meta">Worked for {time(s.seconds)} · 9:41 AM</p>
								</div>
							) : (
								<div className="zip-live">
									<span className="zip-spinner" />
									<span className="zip-shimmer">Running cargo clippy</span>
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
								<ProviderLogo provider="codex" size={13} />
								GPT-5.4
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
