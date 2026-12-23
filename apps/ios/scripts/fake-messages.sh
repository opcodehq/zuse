#!/bin/bash
# Builds the sender suite's fake server and prints the path of its binary.
set -euo pipefail
contract="$(bash "$(dirname "$0")/contract.sh")"
cargo build --quiet --manifest-path "$contract/Cargo.toml" -p zuse-protocol --bin fake-messages >&2
echo "$contract/target/debug/fake-messages"
