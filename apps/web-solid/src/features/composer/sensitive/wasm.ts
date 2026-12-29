// Loads crates/web-sensitive (built by scripts/build-wasm.mjs), the same key detector the desktop app uses.

/** One piece of a paste. A key has a name and a value; other text has neither. */
export interface Part { text: string; name?: string; value?: string }

interface Generated {
  default: () => Promise<unknown>;
  split: (text: string) => (Part & { free(): void })[];
}

// A glob, not an import, so typecheck and builds still work before the WebAssembly is built.
const generated = import.meta.glob<Generated>("./pkg/zuse_web_sensitive.js");

let split: ((text: string) => Part[]) | null = null;
let loading: Promise<void> | null = null;

/** Gets the detector ready; a failed load is tried again next time. */
export function loadDetector(): Promise<void> {
  loading ??= (async () => {
    const load = Object.values(generated)[0];
    if (!load) throw new Error("This build has no key detector. Rebuild with bun run build.");
    const module = await load();
    await module.default();
    split = text => module.split(text).map(part => {
      const plain = { text: part.text, name: part.name, value: part.value };
      part.free();
      return plain;
    });
  })().catch((error: unknown) => { loading = null; throw error; });
  return loading;
}

/** `text` cut at every key in it, or null while the detector isn't loaded. */
export const splitKeys = (text: string): Part[] | null => split?.(text) ?? null;
