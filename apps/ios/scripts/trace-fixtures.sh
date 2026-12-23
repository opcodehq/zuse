#!/bin/bash
# Prints the folder that holds codes.json and references.json: this repository's
# crates/message-trace/fixtures once it has them; until then main's, fetched beside it.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../../.." && pwd)"
here="$repo/crates/message-trace/fixtures"
if [[ -f "$here/codes.json" && -f "$here/references.json" ]]; then
  echo "$here"
  exit
fi
out="${ZUSE_TRACE_FIXTURES_DIR:-${TMPDIR:-/tmp}/zuse-message-trace-fixtures}"
mkdir -p "$out"
git -C "$repo" fetch --quiet --depth 1 origin main >&2
for file in codes.json references.json; do
  git -C "$repo" show "FETCH_HEAD:crates/message-trace/fixtures/$file" > "$out/$file"
done
echo "$out"
