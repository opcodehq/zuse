#!/bin/bash
# Prints the checkout that holds the message contract: crates/protocol with its fixtures, the
# sender-suite scenarios and the fake server. This repository once it has them; until then the
# published tag, unpacked beside it.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../../.." && pwd)"
if [[ -d "$repo/crates/protocol/fixtures/messages/sender-suite" ]]; then
  echo "$repo"
  exit
fi
out="${ZUSE_CONTRACT_DIR:-${TMPDIR:-/tmp}/zuse-simple-contract-2}"
if [[ ! -d "$out/crates/protocol/fixtures/messages/sender-suite" ]]; then
  git -C "$repo" fetch --quiet --depth 1 origin tag simple-contract-2 >&2
  mkdir -p "$out"
  git -C "$repo" archive simple-contract-2 | tar -x -C "$out"
fi
echo "$out"
