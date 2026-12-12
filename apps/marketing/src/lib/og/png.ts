/**
 * A small PNG encoder for opaque images. resvg's own PNG output keeps the alpha
 * channel and compresses lightly; the share images have no transparency, so
 * writing RGB with per-row adaptive filters makes them about three times smaller.
 */

const CRC_TABLE = (() => {
	const table = new Uint32Array(256);
	for (let n = 0; n < 256; n++) {
		let c = n;
		for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
		table[n] = c >>> 0;
	}
	return table;
})();

function crc32(bytes: Uint8Array): number {
	let c = 0xffffffff;
	for (const byte of bytes) c = CRC_TABLE[(c ^ byte) & 0xff] ^ (c >>> 8);
	return (c ^ 0xffffffff) >>> 0;
}

function chunk(type: string, data: Uint8Array): Uint8Array {
	const out = new Uint8Array(12 + data.length);
	const view = new DataView(out.buffer);
	view.setUint32(0, data.length);
	for (let i = 0; i < 4; i++) out[4 + i] = type.charCodeAt(i);
	out.set(data, 8);
	view.setUint32(8 + data.length, crc32(out.subarray(4, 8 + data.length)));
	return out;
}

const paeth = (a: number, b: number, c: number) => {
	const p = a + b - c;
	const pa = Math.abs(p - a);
	const pb = Math.abs(p - b);
	const pc = Math.abs(p - c);
	return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
};

/** Each row gets the filter with the smallest sum of absolute values, the usual heuristic. */
function filterRows(rgb: Uint8Array, width: number, height: number): Uint8Array {
	const stride = width * 3;
	const out = new Uint8Array((stride + 1) * height);
	const candidates = Array.from({ length: 5 }, () => new Uint8Array(stride));
	const empty = new Uint8Array(stride);
	for (let y = 0; y < height; y++) {
		const row = rgb.subarray(y * stride, (y + 1) * stride);
		const up = y ? rgb.subarray((y - 1) * stride, y * stride) : empty;
		let best = 0;
		let bestScore = Number.POSITIVE_INFINITY;
		for (let type = 0; type < 5; type++) {
			const target = candidates[type];
			let score = 0;
			for (let x = 0; x < stride; x++) {
				const a = x >= 3 ? row[x - 3] : 0;
				const b = up[x];
				const c = x >= 3 ? up[x - 3] : 0;
				const predictor = type === 0 ? 0 : type === 1 ? a : type === 2 ? b : type === 3 ? (a + b) >> 1 : paeth(a, b, c);
				const value = (row[x] - predictor) & 0xff;
				target[x] = value;
				score += value < 128 ? value : 256 - value;
			}
			if (score < bestScore) {
				bestScore = score;
				best = type;
			}
		}
		out[y * (stride + 1)] = best;
		out.set(candidates[best], y * (stride + 1) + 1);
	}
	return out;
}

async function zlib(data: Uint8Array): Promise<Uint8Array> {
	const stream = new Blob([data as BlobPart]).stream().pipeThrough(new CompressionStream("deflate"));
	return new Uint8Array(await new Response(stream).arrayBuffer());
}

/** Encodes RGBA pixels (alpha ignored) as an 8-bit RGB PNG. */
export async function encodeOpaquePng(rgba: Uint8Array, width: number, height: number): Promise<Uint8Array> {
	const rgb = new Uint8Array(width * height * 3);
	for (let i = 0, j = 0; i < rgba.length; i += 4, j += 3) {
		rgb[j] = rgba[i];
		rgb[j + 1] = rgba[i + 1];
		rgb[j + 2] = rgba[i + 2];
	}
	const header = new Uint8Array(13);
	const view = new DataView(header.buffer);
	view.setUint32(0, width);
	view.setUint32(4, height);
	header.set([8, 2, 0, 0, 0], 8); // 8-bit, truecolour, deflate, adaptive filtering, no interlace
	const parts = [
		new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
		chunk("IHDR", header),
		chunk("IDAT", await zlib(filterRows(rgb, width, height))),
		chunk("IEND", new Uint8Array(0)),
	];
	const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
	let offset = 0;
	for (const part of parts) {
		out.set(part, offset);
		offset += part.length;
	}
	return out;
}
