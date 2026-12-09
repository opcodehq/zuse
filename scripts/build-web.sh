#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
# Package the desktop-aligned DOM client on every platform. Keep the canvas
# client available explicitly for its platform and input regression checks.
if [[ "${1:-}" != "--wasm" ]]; then
    check=false
    base="${ZUSE_WEB_BASE:-}"
    solid=false
    output="${ZUSE_WEB_OUT:-$PWD/dist/web}"
    while [[ $# -gt 0 ]]; do
        case "$1" in
            --solid) solid=true; shift ;;
            --release) shift ;;
            --check) check=true; shift ;;
            --public-url) base="${2:?--public-url needs a path}"; shift 2 ;;
            --public-url=*) base="${1#*=}"; shift ;;
            --dist) output="${2:?--dist needs a directory}"; shift 2 ;;
            --dist=*) output="${1#*=}"; shift ;;
            *) echo "Unknown web build option: $1" >&2; exit 2 ;;
        esac
    done
    if [[ -z "$base" ]]; then
        if [[ "$solid" == true ]]; then base=/app/; else base=/; fi
    fi
    command -v bun >/dev/null || { echo 'Install Bun to build the web client.' >&2; exit 1; }
    export ZUSE_WEB_BASE="$base"
    export ZUSE_WEB_OUT="$output"
    (cd packages/analytics && bun install --frozen-lockfile)
    cd apps/web-solid
    bun install --frozen-lockfile
    if [[ "$check" == true ]]; then
        exec bun run typecheck
    fi
    bun run build
    if [[ "${ZUSE_WEB_PRECOMPRESS:-1}" != "0" ]]; then
        if command -v node >/dev/null; then
            node ../../scripts/precompress-web.mjs "$output"
        else
            bun ../../scripts/precompress-web.mjs "$output"
        fi
    fi
    exit 0
fi
shift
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
