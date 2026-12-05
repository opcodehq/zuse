"use client";

import { useEffect, useRef } from "react";
import { attachDither, type DitherColors } from "./shared-dither";

const DARK: DitherColors = {
	wave: [0.42, 0.52, 0.26],
	background: [0.025, 0.03, 0.025],
};
const LIGHT: DitherColors = {
	wave: [0.45, 0.55, 0.3],
	background: [0.98, 0.98, 0.97],
};

/** React Bits' Dither look, painted by one shared WebGL renderer (see
 * ./shared-dither.ts). It only animates while on screen and the tab is
 * visible, and holds a still frame under reduced motion. */
export function ReactBitsDither({ className = "" }: { className?: string }) {
	const canvasRef = useRef<HTMLCanvasElement>(null);
	useEffect(() => {
		const canvas = canvasRef.current;
		if (!canvas) return;
		const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
		const themeRoot =
			canvas.closest("[data-theme]") ?? document.documentElement;
		const colors = () =>
			themeRoot.getAttribute("data-theme") === "dark" ||
			(themeRoot.getAttribute("data-theme") !== "light" &&
				document.documentElement.classList.contains("dark"))
				? DARK
				: LIGHT;
		const handle = attachDither(canvas, {
			colors: colors(),
			animate: !motion.matches,
		});
		if (!handle) return;
		const viewport = new IntersectionObserver(([entry]) =>
			handle.update({ visible: entry?.isIntersecting ?? false }),
		);
		const resize = new ResizeObserver(() => handle.invalidate());
		const theme = new MutationObserver(() =>
			handle.update({ colors: colors() }),
		);
		const updateMotion = () => handle.update({ animate: !motion.matches });
		viewport.observe(canvas);
		resize.observe(canvas);
		theme.observe(themeRoot, {
			attributes: true,
			attributeFilter: ["class", "data-theme"],
		});
		motion.addEventListener("change", updateMotion);
		return () => {
			viewport.disconnect();
			resize.disconnect();
			theme.disconnect();
			motion.removeEventListener("change", updateMotion);
			handle.dispose();
		};
	}, []);
	return (
		<div
			aria-hidden="true"
			className={className}
			style={{ pointerEvents: "none", overflow: "hidden" }}
		>
			<canvas
				ref={canvasRef}
				data-dither
				style={{ display: "block", width: "100%", height: "100%" }}
			/>
		</div>
	);
}
