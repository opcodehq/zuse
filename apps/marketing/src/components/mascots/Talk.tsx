import { useRef } from "react";
import { Brand } from "@/components/demos/brands";
import { Message, usePlay } from "./Message";
import "./stories.css";

// A morning in #eng: one Intern reports something nobody asked about, another
// answers a question with the cause, and the thread ends in a pull request.

export default function Talk() {
	const root = useRef<HTMLDivElement>(null);
	const t = usePlay(root, 8000);

	return (
		<div ref={root} className="tk" aria-hidden="true">
			<div className="tk-pane">
				<div className="tk-head">
					<Brand name="slack" size={16} />
					#eng
				</div>
				<Message from="sleuth" time="9:00 AM" mood={t > 6500 ? "awake" : "done"}>
					<p>
						<b>Overnight tests.</b> 3 specs failed at random. I fixed 2 in <a>#509</a>.
					</p>
					<p>
						<code>search.spec.ts</code> still fails because it reads live data. Should I give it a fixture, or leave it alone?
					</p>
				</Message>
				<Message from="Sam" time="9:04 AM">
					<p>fixture please, that one has bugged me for weeks</p>
				</Message>
				<Message from="Maya" time="9:41 AM" on={t > 600}>
					<p>
						<span className="im-mention">@Zuse Bean</span> why is checkout timing out since yesterday?
					</p>
					<span className="tk-replies" data-on={t > 1800 || undefined}>
						{t > 5400 ? "3 replies" : t > 4200 ? "2 replies" : "1 reply"}
					</span>
				</Message>
			</div>
			<div className="tk-pane tk-thread">
				<div className="tk-head">Thread</div>
				<Message from="bean" time="9:42 AM" on={t > 1800} mood={t > 5400 ? "done" : t > 4200 ? "working" : "awake"}>
					<p>
						It started with <a>#498</a>, merged at 4:10 PM. That change removed the retry limit, so one slow payment call now holds up the whole request.
					</p>
					<p>
						I put the limit back in <code>checkout/retry.ts</code> and added a test that fails without it. Want me to open the pull request?
					</p>
				</Message>
				<Message from="Maya" time="9:43 AM" on={t > 4200}>
					<p>yes, go</p>
				</Message>
				<Message from="bean" time="9:44 AM" on={t > 5400} mood={t > 5400 ? "done" : "awake"}>
					<p>Opened. Sam knows this file best, so I asked for their review.</p>
					<div className="im-pr">
						<span>Restore the checkout retry limit</span>
						<span className="im-pr-meta">
							#512 <i className="im-add">+31</i> <i className="im-del">−4</i>
							<em>Checks passed</em>
						</span>
					</div>
				</Message>
			</div>
		</div>
	);
}
