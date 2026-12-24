#!/usr/bin/env bash
# The fast flows with the released 0.29.4 desktop app against this checkout's
# server and computer software. Delete this file and
# scripts/acceptance/team-live/legacy-0.29.4.patch together with the server's
# adapter for that app, crates/cloud/src/runtime/messages/legacy.rs, and
# ZUSE_FAST_FLOWS_GATE in scripts/acceptance/team-live/flows.py.
#
#   scripts/fast-flows-legacy-0.29.4.sh          # every flow 0.29.4 has
#   scripts/fast-flows-legacy-0.29.4.sh 11 17    # these flows
#
# The patch changes test code of that app only, never the product:
# - A reply counts only if the agent gave it after the message just sent and
#   it holds that message's own word, as in this checkout's own flows
#   (`Gate::reply_to`). 0.29.4's own check took any reply on screen.
# - Flows 11 and 17: 0.29.4 steers a message sent mid-turn by itself about
#   150 ms after sending it, so its queue row may be gone before the test
#   looks. The step presses Steer if the row is there and goes on if it is
#   not; both ways the message must join the running turn, show once, leave
#   no row and reach the model exactly once. ZUSE_GATE_LOOK_DELAY_MS=1000
#   delays the look, to take the second way.
set -euo pipefail
cd "$(dirname "$0")/.."
app=ca0355ad5 # 0.29.4
checkout=${ZUSE_LEGACY_CHECKOUT:-$PWD/.context/app-0.29.4}
patch=$PWD/scripts/acceptance/team-live/legacy-0.29.4.patch
if [ ! -e "$checkout" ]; then
  git worktree add --detach "$checkout" "$app"
fi
[ "$(git -C "$checkout" rev-parse HEAD)" = "$(git rev-parse "$app^{commit}")" ] || { echo "$checkout is not at $app" >&2; exit 1; }
git -C "$checkout" checkout -q -- crates
git -C "$checkout" apply "$patch"
gate=$(cd "$checkout" && CARGO_TARGET_DIR=${ZUSE_LEGACY_TARGET_DIR:-$checkout/target} \
  cargo test --locked -p zuse-ui --features release-gate,zuse-engine/local-acceptance --lib --no-run --message-format=json |
  python3 -I -c 'import json, sys
print([m["executable"] for m in map(json.loads, sys.stdin)
       if m.get("reason") == "compiler-artifact" and m.get("executable") and m["profile"]["test"]][-1])')
[ $# -gt 0 ] || set -- 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 15-disk
ZUSE_FAST_FLOWS_GATE=$gate exec scripts/fast-flows.sh "$@"
