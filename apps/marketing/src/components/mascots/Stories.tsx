import { type ReactNode, useRef } from "react";
import { Face, INTERNS, type InternId, Message, usePlay } from "./Message";
import "./stories.css";

// Three things an Intern does that a chat window doesn't, each told as one
// exchange: it keeps a routine, remembers a decision, and tests its own work.

type Copy = { title: string; body: string };

export default function Stories({ stories }: { stories: Copy[] }) {
	const scenes: ReactNode[] = [<Routine />, <Memory />, <Computer />];
	return (
		<div className="st">
			{scenes.map((scene, i) => (
				<article key={i} className="st-row">
					<div className="st-copy">
						<h3>{stories[i]!.title}</h3>
						<p>{stories[i]!.body}</p>
					</div>
					<div className="st-scene" aria-hidden="true">
						{scene}
					</div>
				</article>
			))}
		</div>
	);
}

/* ---------- Recurring work ---------- */

const ROUTINES: { intern: InternId; when: string; result: string }[] = [
	{ intern: "sleuth", when: "Weekdays, 9:00 AM", result: "Fixed 2 flaky specs. 1 needs your call." },
	{ intern: "hex", when: "Every hour", result: "Reviewed 4 pull requests. #482 has a race condition." },
	{ intern: "pebble", when: "Mondays, 8:00 AM", result: "Upgraded 14 packages. Held back 1 that breaks login." },
];

function Routine() {
	const root = useRef<HTMLDivElement>(null);
	const t = usePlay(root, 5000);
	return (
		<div ref={root} className="st-stack">
			<Message from="Maya" on={t > 300}>
				<p>Every Friday, tell #eng what shipped and what's stuck.</p>
			</Message>
			<Message from="comet" on={t > 1600} mood={t > 1600 ? "done" : "awake"}>
				<p>It's on, Fridays at 4:00 PM. I'll name who each stuck item is waiting for. If nothing changed, I won't post.</p>
			</Message>
			<ul className="rt" data-on={t > 2900 || undefined}>
				{ROUTINES.map(({ intern, when, result }) => (
					<li key={intern}>
						<Face intern={intern} size={34} />
						<span className="rt-copy">
							<span>
								<b>{INTERNS[intern].name}</b> {when}
							</span>
							<span>{result}</span>
						</span>
					</li>
				))}
			</ul>
		</div>
	);
}

/* ---------- Memory ---------- */

function Memory() {
	const root = useRef<HTMLDivElement>(null);
	const t = usePlay(root, 6500);
	return (
		<div ref={root} className="st-stack">
			<Message from="Dev" time="Monday" on={t > 300}>
				<p>New services use Postgres from now on. No more MySQL.</p>
			</Message>
			<div className="mm" data-on={t > 1700 || undefined}>
				<span className="mm-path">decisions/database.md</span>
				<p>New services use Postgres.</p>
				<p className="mm-old">New services use MySQL.</p>
				<span className="mm-meta">Decided by Dev. Earlier version kept.</span>
			</div>
			<Message from="hex" time="Thursday" on={t > 3800} mood={t > 3800 ? "needsYou" : "awake"}>
				<p>
					<a>#518</a> adds a MySQL client to the billing service. Dev moved new services to Postgres on Monday. Should I switch it before you review?
				</p>
			</Message>
		</div>
	);
}

/* ---------- Its own computer ---------- */

const CHECKS = [
	{ at: 1200, text: "Opened checkout" },
	{ at: 3000, text: "Applied SPRING, 20% off" },
	{ at: 5000, text: "Paid the discounted total" },
];

function Computer() {
	const root = useRef<HTMLDivElement>(null);
	const t = usePlay(root, 6500);
	const applied = t > 3000;
	const paid = t > 5000;
	return (
		<div ref={root} className="pc">
			<div className="pc-window">
				<div className="pc-bar">
					<i />
					<i />
					<i />
					<span>localhost:3000/checkout</span>
				</div>
				<div className="pc-page">
					<span className="pc-title">{paid ? "Order confirmed" : "Checkout"}</span>
					<span className="pc-line">
						Canvas tote <em>$48.00</em>
					</span>
					<span className="pc-line">
						<span className="pc-code">{t > 2200 ? "SPRING" : "Discount code"}</span>
						<em>{applied ? "−$9.60" : ""}</em>
					</span>
					<span className="pc-line pc-total">
						Total <em>{applied ? "$38.40" : "$48.00"}</em>
					</span>
					<span className="pc-pay">{paid ? "Paid" : "Pay now"}</span>
				</div>
				<svg className="pc-cursor" data-at={t > 4000 ? "pay" : t > 1400 ? "code" : "start"} viewBox="0 0 16 16" width="20" height="20">
					<path d="M2 1.5 13.5 7 8.4 8.6 6 13.5Z" fill="#0d0d0e" stroke="#fff" strokeWidth="1.2" strokeLinejoin="round" />
				</svg>
			</div>
			<div className="pc-report">
				<Face intern="pebble" size={64} mood={paid ? "done" : "working"} />
				<ul>
					{CHECKS.map((check) => (
						<li key={check.text} data-on={t > check.at || undefined}>
							<svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
								<path d="m3.5 8.5 3 3 6-7" />
							</svg>
							{check.text}
						</li>
					))}
				</ul>
			</div>
		</div>
	);
}
