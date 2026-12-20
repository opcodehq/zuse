import { Blob, type BlobColor } from "./Blob";
import type { Mood } from "./engine/mascot-motion";
import "./mascots.css";

// A few Interns sitting on top of something (the hero window, the final call),
// watching the pointer. Positions are percentages of the row's width.

type Seat = { mascot: string; color: BlobColor; size: number; left: number; mood?: Mood; hideSmall?: boolean };

const SEATS: Record<"hero" | "crowd", Seat[]> = {
	hero: [
		{ mascot: "squire", color: "yellow", size: 76, left: 8, hideSmall: true },
		{ mascot: "bolt", color: "lime", size: 96, left: 22 },
		{ mascot: "hex", color: "violet", size: 70, left: 48 },
		{ mascot: "ace", color: "coral", size: 84, left: 74 },
		{ mascot: "viking", color: "blue", size: 66, left: 90, mood: "resting", hideSmall: true },
	],
	crowd: [
		{ mascot: "shade", color: "teal", size: 70, left: 4, hideSmall: true },
		{ mascot: "bones", color: "pink", size: 78, left: 15 },
		{ mascot: "squire", color: "yellow", size: 66, left: 27, hideSmall: true },
		{ mascot: "bolt", color: "lime", size: 104, left: 39 },
		{ mascot: "rogue", color: "orange", size: 72, left: 53 },
		{ mascot: "hex", color: "violet", size: 80, left: 65, hideSmall: true },
		{ mascot: "ace", color: "coral", size: 74, left: 77 },
		{ mascot: "viking", color: "blue", size: 64, left: 89, mood: "resting", hideSmall: true },
	],
};

export default function Perch({ seats }: { seats: keyof typeof SEATS }) {
	return (
		<div className="perch" data-seats={seats} aria-hidden="true">
			{SEATS[seats].map((seat) => (
				<span key={seat.mascot} className="perch-seat" data-hide-small={seat.hideSmall || undefined} style={{ left: `${seat.left}%`, width: seat.size }}>
					<Blob mascot={seat.mascot} color={seat.color} size={seat.size} mood={seat.mood ?? "awake"} />
				</span>
			))}
		</div>
	);
}
