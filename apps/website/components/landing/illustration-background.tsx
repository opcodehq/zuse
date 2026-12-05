"use client";

import { ReactBitsDither } from "@repo/ui/react-bits-dither";

/** A quiet dithered-wave backdrop for product diagrams. */
export function IllustrationBackground() {
	return (
		<ReactBitsDither className="absolute inset-0 -z-10 opacity-[0.14] grayscale" />
	);
}
