import { type RefObject, useEffect, useState } from "react";

/**
 * A looping clock for the landing scenes. Returns the time into the current
 * loop and how many loops have played. It only runs while the element is on
 * screen, and under reduced motion it holds the last frame of the first loop.
 */
export function useLoop(ref: RefObject<HTMLElement | null>, duration: number, tick = 50) {
	const [state, setState] = useState({ t: 0, loop: 0 });

	useEffect(() => {
		if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
			setState({ t: duration - 1, loop: 0 });
			return;
		}
		let elapsed = 0;
		let last = 0;
		let timer = 0;
		let visible = false;

		const step = () => {
			const now = performance.now();
			elapsed += now - last;
			last = now;
			setState({ t: elapsed % duration, loop: Math.floor(elapsed / duration) });
		};
		const start = () => {
			if (timer) return;
			last = performance.now();
			timer = window.setInterval(step, tick);
		};
		const stop = () => {
			window.clearInterval(timer);
			timer = 0;
		};
		const sync = () => (visible && !document.hidden ? start() : stop());

		const observer = new IntersectionObserver(
			([entry]) => {
				visible = entry.isIntersecting;
				sync();
			},
			{ threshold: 0.15 },
		);
		if (ref.current) observer.observe(ref.current);
		document.addEventListener("visibilitychange", sync);
		return () => {
			stop();
			observer.disconnect();
			document.removeEventListener("visibilitychange", sync);
		};
	}, [ref, duration, tick]);

	return state;
}

/** 0 before `from`, 1 after `to`, eased in between. */
export function progress(t: number, from: number, to: number) {
	if (t <= from) return 0;
	if (t >= to) return 1;
	const x = (t - from) / (to - from);
	return 1 - (1 - x) ** 3;
}
