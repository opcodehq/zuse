// One WebGL context paints every dithered-wave background on the page.
//
// The look is React Bits' Dither (see ./react-bits/README.md): fbm Perlin
// waves, pixelated to 2px blocks and quantized with an 8x8 Bayer matrix. The
// original runs three.js, React Three Fiber and a postprocessing pass in a
// separate WebGL context per card. Here a single small offscreen context
// renders the same shader in one pass at block resolution, and each visible
// card copies its frame into a plain 2D canvas, at 30fps at most.

export type DitherColors = {
	wave: readonly [number, number, number];
	background: readonly [number, number, number];
};

type Target = {
	canvas: HTMLCanvasElement;
	ctx: CanvasRenderingContext2D;
	colors: DitherColors;
	visible: boolean;
	animate: boolean;
	/** Set when a still frame (reduced motion, resize, theme) must be painted. */
	dirty: boolean;
};

const PIXEL_SIZE = 2;
const COLOR_NUM = 4;
const WAVE_SPEED = 0.05;
const WAVE_FREQUENCY = 3;
const WAVE_AMPLITUDE = 0.3;
const FRAME_MS = 1000 / 30;
/** A still frame shows the waves a few seconds in, not their starting seed. */
const STILL_TIME = 4;

const VERTEX = `
attribute vec2 position;
void main() { gl_Position = vec4(position, 0.0, 1.0); }
`;

const FRAGMENT = `
precision highp float;
uniform vec2 resolution;
uniform float time;
uniform vec3 waveColor;
uniform vec3 backgroundColor;

vec4 mod289(vec4 x) { return x - floor(x * (1.0 / 289.0)) * 289.0; }
vec4 permute(vec4 x) { return mod289(((x * 34.0) + 1.0) * x); }
vec4 taylorInvSqrt(vec4 r) { return 1.79284291400159 - 0.85373472095314 * r; }
vec2 fade(vec2 t) { return t * t * t * (t * (t * 6.0 - 15.0) + 10.0); }

float cnoise(vec2 P) {
	vec4 Pi = floor(P.xyxy) + vec4(0.0, 0.0, 1.0, 1.0);
	vec4 Pf = fract(P.xyxy) - vec4(0.0, 0.0, 1.0, 1.0);
	Pi = mod289(Pi);
	vec4 ix = Pi.xzxz;
	vec4 iy = Pi.yyww;
	vec4 fx = Pf.xzxz;
	vec4 fy = Pf.yyww;
	vec4 i = permute(permute(ix) + iy);
	vec4 gx = fract(i * (1.0 / 41.0)) * 2.0 - 1.0;
	vec4 gy = abs(gx) - 0.5;
	vec4 tx = floor(gx + 0.5);
	gx = gx - tx;
	vec2 g00 = vec2(gx.x, gy.x);
	vec2 g10 = vec2(gx.y, gy.y);
	vec2 g01 = vec2(gx.z, gy.z);
	vec2 g11 = vec2(gx.w, gy.w);
	vec4 norm = taylorInvSqrt(vec4(dot(g00, g00), dot(g01, g01), dot(g10, g10), dot(g11, g11)));
	g00 *= norm.x; g01 *= norm.y; g10 *= norm.z; g11 *= norm.w;
	float n00 = dot(g00, vec2(fx.x, fy.x));
	float n10 = dot(g10, vec2(fx.y, fy.y));
	float n01 = dot(g01, vec2(fx.z, fy.z));
	float n11 = dot(g11, vec2(fx.w, fy.w));
	vec2 fade_xy = fade(Pf.xy);
	vec2 n_x = mix(vec2(n00, n01), vec2(n10, n11), fade_xy.x);
	return 2.3 * mix(n_x.x, n_x.y, fade_xy.y);
}

float fbm(vec2 p) {
	float value = 0.0;
	float amplitude = 1.0;
	for (int i = 0; i < 4; i++) {
		value += amplitude * abs(cnoise(p));
		p *= ${WAVE_FREQUENCY.toFixed(1)};
		amplitude *= ${WAVE_AMPLITUDE.toFixed(2)};
	}
	return value;
}

// The 8x8 Bayer matrix, built from nested 2x2 steps.
float bayer2(vec2 a) { a = floor(a); return fract(dot(a, vec2(0.5, a.y * 0.75))); }
float bayer4(vec2 a) { return bayer2(0.5 * a) * 0.25 + bayer2(a); }
float bayer8(vec2 a) { return bayer4(0.5 * a) * 0.25 + bayer2(a); }

void main() {
	// One fragment per 2px block: the canvas is drawn at block resolution.
	vec2 uv = gl_FragCoord.xy / resolution - 0.5;
	uv.x *= resolution.x / resolution.y;
	float f = fbm(uv + fbm(uv - time * ${WAVE_SPEED.toFixed(2)}));
	vec3 color = mix(backgroundColor, waveColor, clamp(f, 0.0, 1.0));

	float step = 1.0 / ${(COLOR_NUM - 1).toFixed(1)};
	color += (bayer8(gl_FragCoord.xy) - 0.25) * step;
	float luminance = dot(color, vec3(0.2126, 0.7152, 0.0722));
	color = clamp(color - mix(0.2, 0.0, smoothstep(0.45, 0.8, luminance)), 0.0, 1.0);
	color = floor(color * ${(COLOR_NUM - 1).toFixed(1)} + 0.5) * step;

	// The colors are linear, like three.js'; encode for the screen.
	gl_FragColor = vec4(pow(color, vec3(1.0 / 2.2)), 1.0);
}
`;

type Renderer = {
	gl: WebGLRenderingContext;
	canvas: HTMLCanvasElement | OffscreenCanvas;
	resolution: WebGLUniformLocation | null;
	time: WebGLUniformLocation | null;
	waveColor: WebGLUniformLocation | null;
	backgroundColor: WebGLUniformLocation | null;
};

const targets = new Set<Target>();
let renderer: Renderer | null | undefined;
let frame = 0;
let lastPaint = 0;
const start = typeof performance === "undefined" ? 0 : performance.now();

function compile(gl: WebGLRenderingContext, type: number, source: string) {
	const shader = gl.createShader(type);
	if (!shader) return null;
	gl.shaderSource(shader, source);
	gl.compileShader(shader);
	return gl.getShaderParameter(shader, gl.COMPILE_STATUS) ? shader : null;
}

const CONTEXT_OPTIONS: WebGLContextAttributes = {
	alpha: false,
	antialias: false,
	depth: false,
	stencil: false,
	powerPreference: "low-power",
	preserveDrawingBuffer: true,
};

/** An offscreen canvas when it supports WebGL, else a detached HTML canvas
 * (Safari 16.4–16.7 has OffscreenCanvas without WebGL). */
function createContext(): {
	canvas: HTMLCanvasElement | OffscreenCanvas;
	gl: WebGLRenderingContext;
} | null {
	if (typeof OffscreenCanvas !== "undefined") {
		const canvas = new OffscreenCanvas(1, 1);
		const gl = canvas.getContext("webgl", CONTEXT_OPTIONS);
		if (gl) return { canvas, gl };
	}
	const canvas = document.createElement("canvas");
	const gl = canvas.getContext("webgl", CONTEXT_OPTIONS);
	return gl ? { canvas, gl } : null;
}

function createRenderer(): Renderer | null {
	const context = createContext();
	if (!context) return null;
	const { canvas, gl } = context;
	const vertex = compile(gl, gl.VERTEX_SHADER, VERTEX);
	const fragment = compile(gl, gl.FRAGMENT_SHADER, FRAGMENT);
	const program = gl.createProgram();
	if (!vertex || !fragment || !program) return null;
	gl.attachShader(program, vertex);
	gl.attachShader(program, fragment);
	gl.linkProgram(program);
	if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
	gl.useProgram(program);
	gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
	gl.bufferData(
		gl.ARRAY_BUFFER,
		new Float32Array([-1, -1, 3, -1, -1, 3]),
		gl.STATIC_DRAW,
	);
	const position = gl.getAttribLocation(program, "position");
	gl.enableVertexAttribArray(position);
	gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0);
	if ("addEventListener" in canvas) {
		canvas.addEventListener("webglcontextlost", (event) => {
			event.preventDefault();
			renderer = undefined;
		});
	}
	return {
		gl,
		canvas,
		resolution: gl.getUniformLocation(program, "resolution"),
		time: gl.getUniformLocation(program, "time"),
		waveColor: gl.getUniformLocation(program, "waveColor"),
		backgroundColor: gl.getUniformLocation(program, "backgroundColor"),
	};
}

function paint(target: Target, r: Renderer, seconds: number) {
	const { canvas, ctx } = target;
	const width = canvas.clientWidth;
	const height = canvas.clientHeight;
	if (width === 0 || height === 0) return;
	if (canvas.width !== width) canvas.width = width;
	if (canvas.height !== height) canvas.height = height;
	const blocksX = Math.ceil(width / PIXEL_SIZE);
	const blocksY = Math.ceil(height / PIXEL_SIZE);
	const { gl } = r;
	if (r.canvas.width < blocksX) r.canvas.width = blocksX;
	if (r.canvas.height < blocksY) r.canvas.height = blocksY;
	gl.viewport(0, 0, blocksX, blocksY);
	gl.uniform2f(r.resolution, blocksX, blocksY);
	gl.uniform1f(r.time, seconds);
	gl.uniform3fv(r.waveColor, target.colors.wave);
	gl.uniform3fv(r.backgroundColor, target.colors.background);
	gl.drawArrays(gl.TRIANGLES, 0, 3);
	// GL rows start at the bottom; the drawing buffer's top-left is
	// (0, bufferHeight - blocksY).
	ctx.imageSmoothingEnabled = false;
	ctx.drawImage(
		r.canvas,
		0,
		r.canvas.height - blocksY,
		blocksX,
		blocksY,
		0,
		0,
		blocksX * PIXEL_SIZE,
		blocksY * PIXEL_SIZE,
	);
}

function loop(now: number) {
	frame = 0;
	let wantsMore = false;
	for (const target of targets) {
		if (target.visible && (target.animate || target.dirty)) wantsMore = true;
	}
	if (!wantsMore || document.hidden) return;
	frame = requestAnimationFrame(loop);
	if (now - lastPaint < FRAME_MS) return;
	lastPaint = now;
	if (renderer === undefined) renderer = createRenderer();
	if (!renderer) return;
	const seconds = (now - start) / 1000;
	for (const target of targets) {
		if (!target.visible || !(target.animate || target.dirty)) continue;
		paint(target, renderer, target.animate ? seconds : STILL_TIME);
		target.dirty = false;
	}
}

function wake() {
	if (!frame && typeof requestAnimationFrame !== "undefined") {
		lastPaint = 0;
		frame = requestAnimationFrame(loop);
	}
}

if (typeof document !== "undefined") {
	document.addEventListener("visibilitychange", wake);
}

export type DitherHandle = {
	update: (change: Partial<Pick<Target, "colors" | "visible" | "animate">>) => void;
	/** Repaint after the element changed size. */
	invalidate: () => void;
	dispose: () => void;
};

/** Paints the dithered waves into `canvas` while it is visible. Returns null
 * when the browser has no 2D context to draw into. */
export function attachDither(
	canvas: HTMLCanvasElement,
	initial: Pick<Target, "colors" | "animate">,
): DitherHandle | null {
	const ctx = canvas.getContext("2d");
	if (!ctx) return null;
	const target: Target = {
		canvas,
		ctx,
		visible: false,
		dirty: true,
		...initial,
	};
	targets.add(target);
	return {
		update(change) {
			Object.assign(target, change, { dirty: true });
			wake();
		},
		invalidate() {
			target.dirty = true;
			wake();
		},
		dispose() {
			targets.delete(target);
		},
	};
}
