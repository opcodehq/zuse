// Builds the client's Rust parts to WebAssembly. Each goes to a `pkg` folder (ignored by git), which Vite bundles when present.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, renameSync, statSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "../../..");
/** Each crate with the folder that loads it. */
const parts = {
  "web-link": "features/connection/link",
  "web-sensitive": "features/composer/sensitive",
};
const targetDir = resolve(repo, process.env.CARGO_TARGET_DIR ?? "target/web-link");

function bindgenVersion() {
  const lock = readFileSync(join(repo, "Cargo.lock"), "utf8");
  return lock.match(/name = "wasm-bindgen"\nversion = "([^"]+)"/)?.[1];
}

function find(name, candidates) {
  for (const candidate of candidates) if (candidate && existsSync(candidate)) return candidate;
  try {
    return execFileSync("which", [name], { encoding: "utf8" }).trim() || null;
  } catch {
    return null;
  }
}

function fail(message) {
  // Every packaged client must be able to authenticate a paired browser and keep a pasted key out of a chat.
  // A stale module is not proof that the current transport compiled.
  console.error(`build-wasm: ${message}`);
  process.exit(1);
}

const version = bindgenVersion();
const bindgen = find("wasm-bindgen", [process.env.ZUSE_WASM_BINDGEN, version && join(homedir(), `.cache/trunk/wasm-bindgen-${version}/wasm-bindgen`)]);
if (!bindgen) fail(`wasm-bindgen ${version ?? ""} was not found (set ZUSE_WASM_BINDGEN)`);

try {
  execFileSync("cargo", ["build", "--locked", ...Object.keys(parts).flatMap(name => ["-p", `zuse-${name}`]), "--target", "wasm32-unknown-unknown", "--release", "--target-dir", targetDir], {
    cwd: repo,
    stdio: ["ignore", "ignore", "inherit"],
    env: {
      ...process.env,
      CARGO_PROFILE_RELEASE_OPT_LEVEL: "z",
      CARGO_PROFILE_RELEASE_LTO: "fat",
      CARGO_PROFILE_RELEASE_CODEGEN_UNITS: "1",
      CARGO_PROFILE_RELEASE_PANIC: "abort",
    },
  });
} catch {
  fail("cargo could not build the crates for wasm32-unknown-unknown");
}

const opt = find("wasm-opt", [process.env.ZUSE_WASM_OPT, join(homedir(), ".cache/trunk/wasm-opt-version_123/bin/wasm-opt")]);
for (const [name, folder] of Object.entries(parts)) {
  const module = `zuse_${name.replaceAll("-", "_")}`;
  const wasm = join(targetDir, "wasm32-unknown-unknown/release", `${module}.wasm`);
  const out = join(here, "../src", folder, "pkg");
  const built = join(out, `${module}_bg.wasm`);
  if (existsSync(built) && statSync(built).mtimeMs >= statSync(wasm).mtimeMs) continue;
  const staging = `${out}.tmp-${process.pid}`;
  rmSync(staging, { recursive: true, force: true });
  mkdirSync(staging, { recursive: true });
  execFileSync(bindgen, ["--target", "web", "--no-typescript", "--out-dir", staging, wasm], { stdio: "inherit" });
  if (opt) {
    const file = join(staging, `${module}_bg.wasm`);
    execFileSync(opt, ["-Oz", "--all-features", "-o", `${file}.opt`, file], { stdio: "inherit" });
    renameSync(`${file}.opt`, file);
  }
  rmSync(out, { recursive: true, force: true });
  renameSync(staging, out);
  console.log(`${name}: built`, out);
}
