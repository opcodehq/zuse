#!/bin/bash
# Builds the sender suite's fake server and prints the path of its binary.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../../.." && pwd)"
cargo build --quiet --locked --manifest-path "$repo/Cargo.toml" --target-dir "$repo/target" \
  -p zuse-protocol --bin fake-messages >&2
echo "$repo/target/debug/fake-messages"
