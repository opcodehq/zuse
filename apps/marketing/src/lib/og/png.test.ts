import { inflateSync } from "node:zlib";
import { describe, expect, it } from "vitest";
import { encodeOpaquePng } from "./png";

/** Reverses the PNG row filters of an 8-bit RGB image. */
function unfilter(data: Uint8Array, width: number, height: number): number[] {
	const stride = width * 3;
	const out: number[] = [];
	for (let y = 0; y < height; y++) {
		const type = data[y * (stride + 1)];
		for (let x = 0; x < stride; x++) {
			const raw = data[y * (stride + 1) + 1 + x];
			const a = x >= 3 ? out[y * stride + x - 3] : 0;
			const b = y ? out[(y - 1) * stride + x] : 0;
			const c = x >= 3 && y ? out[(y - 1) * stride + x - 3] : 0;
			const p = a + b - c;
			const paeth =
				Math.abs(p - a) <= Math.abs(p - b) && Math.abs(p - a) <= Math.abs(p - c) ? a : Math.abs(p - b) <= Math.abs(p - c) ? b : c;
			const predictor = [0, a, b, (a + b) >> 1, paeth][type];
			out.push((raw + predictor) & 0xff);
		}
	}
	return out;
}

describe("encodeOpaquePng", () => {
	it("writes a valid RGB PNG that decodes to the input pixels", async () => {
		const width = 5;
		const height = 4;
		const rgba = new Uint8Array(width * height * 4).map((_, i) => (i % 4 === 3 ? 255 : (i * 37) % 256));
		const png = await encodeOpaquePng(rgba, width, height);
		expect([...png.subarray(0, 8)]).toEqual([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
		const view = new DataView(png.buffer);
		expect(view.getUint32(16)).toBe(width);
		expect(view.getUint32(20)).toBe(height);
		expect(png[24]).toBe(8);
		expect(png[25]).toBe(2);

		const idatLength = view.getUint32(33);
		expect(String.fromCharCode(...png.subarray(37, 41))).toBe("IDAT");
		const pixels = unfilter(inflateSync(png.subarray(41, 41 + idatLength)), width, height);
		const expected = [...rgba].filter((_, i) => i % 4 !== 3);
		expect(pixels).toEqual(expected);
	});
});
