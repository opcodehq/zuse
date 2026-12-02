#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
# The DOM client shares desktop assets and the current engine protocol.
if [[ "${1:-}" == "--solid" ]]; then
    shift
    cd apps/web-solid
    export ZUSE_WEB_BASE="${ZUSE_WEB_BASE:-/app/}"
    exec bun run build "$@"
fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$(python3 scripts/cargo_dev.py --print-target-dir)/browser}"
export HUGEICONS_BUILD_KEY="$(python3 scripts/cargo_dev.py --print-icon-fingerprint)"
export RUSTUP_TOOLCHAIN="${ZUSE_WEB_TOOLCHAIN:-nightly}"
export NO_COLOR=true
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS='-C target-feature=+atomics,+bulk-memory,+mutable-globals -C link-arg=--shared-memory -C link-arg=--max-memory=1073741824 -C link-arg=--import-memory -C link-arg=--export=__wasm_init_tls -C link-arg=--export=__tls_size -C link-arg=--export=__tls_align -C link-arg=--export=__tls_base'
export CARGO_UNSTABLE_BUILD_STD='std,panic_abort'
python3 scripts/build_cache.py --target-dir "$CARGO_TARGET_DIR"
cd apps/web
# Type-checks the client with the bundle's target flags, without codegen.
if [[ "${1:-}" == "--check" ]]; then
    shift
    exec cargo check --locked --target wasm32-unknown-unknown "$@"
fi
exec "${TRUNK_BIN:-trunk}" build "$@"
