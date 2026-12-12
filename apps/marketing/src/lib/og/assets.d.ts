// Module types the Cloudflare Vite plugin provides: `.wasm?module` imports a compiled WebAssembly.Module.
declare module "*.wasm?module" {
	const module: WebAssembly.Module;
	export default module;
}
