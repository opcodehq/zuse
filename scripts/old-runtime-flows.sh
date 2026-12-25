#!/usr/bin/env bash
# A few flows of the desktop gate with a released runtime as the computer:
# today's app and server send it real commands (scripts/fast-flows.sh).
#
#   scripts/old-runtime-flows.sh            # every release under "flows" in infra/cloud/runtime-compat.json
#   scripts/old-runtime-flows.sh 0.28.0     # that one
#
# A released file cannot join the loopback stack, so each runtime is built from
# its release's commit with `local-acceptance`. 0.28.0 is the first that has it.
#
# 2: a new chat and its reply. 3: a second message, after a server restart.
# 14: a message steered into a running turn. 17: an Intern's queued message.
# 26: Stop while a message waits for the agent to read it.
set -euo pipefail
cd "$(dirname "$0")/.."
flows=(2 3 14 17 26)
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target}
export ZUSE_TEAM_LIVE_PROFILE=${ZUSE_TEAM_LIVE_PROFILE:-dev}
state=${ZUSE_TEAM_LIVE_STATE:-$PWD/.context/old-runtime-flows}
releases=$(python3 - "$@" <<'EOF'
import json, sys
listed = json.load(open("infra/cloud/runtime-compat.json"))["flows"]
chosen = [each for each in listed if not sys.argv[1:] or each["version"] in sys.argv[1:]]
if not chosen:
    sys.exit(f"no such release under \"flows\": {sys.argv[1:]}")
for each in chosen:
    print(each["version"], each["commit"])
EOF
)
if [ "${ZUSE_FAST_FLOWS_NO_BUILD:-0}" != 1 ]; then
  scripts/fast-flows.sh --build-only
fi
export ZUSE_FAST_FLOWS_NO_BUILD=1
folder=$ZUSE_TEAM_LIVE_PROFILE; [ "$folder" != dev ] || folder=debug
failed=()
while read -r version commit; do
  source=$state/$version/source
  if [ ! -d "$source" ]; then
    git cat-file -e "$commit^{commit}" 2>/dev/null || git fetch -q --depth 1 origin "$commit"
    git worktree prune
    git worktree add -q --detach "$source" "$commit"
  fi
  # The stack makes its files anew; what an earlier run left would stop it.
  find "$state/$version" -mindepth 1 -maxdepth 1 ! -name source -exec rm -rf {} +
  echo "Building runtime $version…"
  # Its own target folder: the same crates at another commit would replace the stack's.
  (cd "$source" && CARGO_TARGET_DIR="$CARGO_TARGET_DIR/runtime-$version" cargo build --locked \
    --profile "$ZUSE_TEAM_LIVE_PROFILE" \
    -p zuse-cloud-guest --features zuse-cloud-guest/local-acceptance)
  export ZUSE_TEAM_LIVE_GUEST=$CARGO_TARGET_DIR/runtime-$version/$folder/zuse-cloud-runtime
  echo "Flows ${flows[*]} on $("$ZUSE_TEAM_LIVE_GUEST" --version)"
  ZUSE_TEAM_LIVE_STATE=$state/$version ZUSE_TEAM_LIVE_POSTGRES=$state/$version/postgres \
    scripts/fast-flows.sh --no-build "${flows[@]}" </dev/null || failed+=("$version")
  # The next release starts its own database on the same port.
  for bin in /usr/lib/postgresql/*/bin; do
    [ ! -x "$bin/pg_ctl" ] || "$bin/pg_ctl" -D "$state/$version/postgres/data" stop -m fast >/dev/null 2>&1 || true
  done
done <<<"$releases"
if [ "${#failed[@]}" != 0 ]; then
  echo "FAILED with today's server and app: runtime ${failed[*]}" >&2
  exit 1
fi
