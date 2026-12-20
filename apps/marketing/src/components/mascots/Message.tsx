import type { ReactNode, RefObject } from "react";
import { useLoop } from "@/components/demos/use-loop";
import { Blob, type BlobColor } from "./Blob";
import type { Mood } from "./engine/mascot-motion";

// The pieces the Intern scenes share: who is speaking, and a message from them.

export const INTERNS = {
	pebble: { name: "Pebble", mascot: "bolt", color: "lime" },
	hex: { name: "Hex", mascot: "hex", color: "violet" },
	bean: { name: "Bean", mascot: "squire", color: "yellow" },
	comet: { name: "Comet", mascot: "ace", color: "coral" },
	sleuth: { name: "Sleuth", mascot: "sleuth", color: "teal" },
} satisfies Record<string, { name: string; mascot: string; color: BlobColor }>;
export type InternId = keyof typeof INTERNS;

/** Milliseconds into a scene that plays once when it comes into view, then holds its last frame. */
export function usePlay(ref: RefObject<HTMLElement | null>, duration: number) {
	const { t, loop } = useLoop(ref, duration, 100);
	return loop > 0 ? duration : t;
}

export function Face({ intern, size = 40, mood }: { intern: InternId; size?: number; mood?: Mood }) {
	const { mascot, color } = INTERNS[intern];
	return <Blob className="im-face" mascot={mascot} color={color} size={size} mood={mood} />;
}

export function Message({ from, time, on = true, mood, children }: { from: InternId | (string & {}); time?: string; on?: boolean; mood?: Mood; children: ReactNode }) {
	const intern = from in INTERNS ? (from as InternId) : null;
	return (
		<div className="im-msg" data-on={on || undefined}>
			{intern ? <Face intern={intern} mood={mood} /> : <span className="im-person">{from[0]}</span>}
			<div className="im-body">
				<div className="im-who">
					{intern ? INTERNS[intern].name : from}
					{intern && <span className="im-tag">Intern</span>}
					{time && <span className="im-time">{time}</span>}
				</div>
				{children}
			</div>
		</div>
	);
}
