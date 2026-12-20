import { useEffect, useRef, useState } from "react";
import { attach } from "./engine/mascot-clock";
import { cssColor, draw, SIDE, svgPath } from "./engine/mascot-draw";
import { actOf, stillPose, type Mood } from "./engine/mascot-motion";
import { colors, mascots } from "./engine/mascots";
import type { Activity, MascotStyle } from "./engine/types";

// An Intern mascot, the same animated blob the app draws. The server renders its
// still pose so it shows without JavaScript; in the browser the shared engine
// takes over, moving it and turning its eyes toward the pointer.

export type BlobColor = (typeof colors)[number]["id"];

export function Blob({
	mascot: mascotId,
	color: colorId,
	size = 64,
	mood = "awake",
	activity,
	look = "solid",
	className,
}: {
	mascot: string;
	color: BlobColor;
	size?: number;
	mood?: Mood;
	activity?: Activity;
	look?: MascotStyle;
	className?: string;
}) {
	const svg = useRef<SVGSVGElement>(null);
	const face = useRef<ReturnType<typeof attach>>(undefined);
	const mascot = mascots.find((m) => m.id === mascotId) ?? mascots[0]!;
	const color = (colors.find((c) => c.id === colorId) ?? colors[0]!).body;

	useEffect(() => {
		if (!svg.current) return;
		// The engine takes over the server's paths and redraws them.
		face.current = attach(svg.current, mascot, color, mood, activity, look);
		return () => face.current?.detach();
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, []);
	useEffect(() => {
		face.current?.update(mascot, color, mood, activity, look);
	}, [mascot, color, mood, activity, look]);

	// The first pose as markup, fixed after the first render: React never touches
	// the paths again, so the engine can own them.
	const [still] = useState(() =>
		draw(stillPose(mascot, actOf(mood, activity)), color)
			.map((layer) => `<path d="${svgPath(layer)}" fill="${cssColor(layer.color)}" opacity="${Math.round(layer.alpha * 100) / 100}"/>`)
			.join(""),
	);
	return (
		<svg
			ref={svg}
			className={className}
			viewBox={`${-SIDE / 2} ${-SIDE / 2} ${SIDE} ${SIDE}`}
			width={size}
			height={size}
			aria-hidden="true"
			suppressHydrationWarning
			dangerouslySetInnerHTML={{ __html: still }}
		/>
	);
}
