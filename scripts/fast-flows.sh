#!/usr/bin/env bash
# The desktop gate's flows against a loopback stack: the real API and worker
# on a local database, the real cloud runtime as a local process, and a
# scripted model. No staging, no provider machines, no real models.
#
#   scripts/fast-flows.sh            # the flows every pull request runs
#   scripts/fast-flows.sh 2 6 12     # these flows
#   scripts/fast-flows.sh 18 18b     # the runtime killed mid-turn, both ways
#   ZUSE_GATE_ATTEMPTS=2 scripts/fast-flows.sh
#   scripts/fast-flows.sh --build-only                       # build, run nothing
#   ZUSE_FAST_FLOWS_NO_BUILD=1 scripts/fast-flows.sh --no-build 2   # already built
#
# ZUSE_TEAM_LIVE_PROFILE picks the cargo profile (default dev; CI uses ci).
#
# Needs cargo, python3, openssl, git, the GitHub CLI and PostgreSQL's server
# tools (initdb, pg_ctl, psql). State (database, logs, computers) goes under
# ZUSE_TEAM_LIVE_STATE (default .context/fast-flows).
#
# A pass here is a script-level check. It does not replace the staging gate
# (scripts/desktop-release-gate.sh) or the real-app walk-through in AGENTS.md:
# provider machines, base images, in-place runtime updates on a real
# computer, real model providers and real Slack are not in this stack.
set -euo pipefail
cd "$(dirname "$0")/.."
export ZUSE_TEAM_LIVE_STATE=${ZUSE_TEAM_LIVE_STATE:-$PWD/.context/fast-flows}
export ZUSE_TEAM_LIVE_POSTGRES=${ZUSE_TEAM_LIVE_POSTGRES:-$ZUSE_TEAM_LIVE_STATE/postgres}
for bin in /usr/lib/postgresql/*/bin; do
  [ -x "$bin/initdb" ] && PATH="$bin:$PATH"
done
export PATH
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target}
export ZUSE_TEAM_LIVE_PROFILE=${ZUSE_TEAM_LIVE_PROFILE:-dev}
mkdir -p "$ZUSE_TEAM_LIVE_STATE"
if [ "${ZUSE_FAST_FLOWS_NO_BUILD:-0}" != 1 ]; then
  echo "Building the stack (API, worker, runtime, CLI)…"
  SECONDS=0
  cargo build --locked --profile "$ZUSE_TEAM_LIVE_PROFILE" -p zuse-cloud-api -p zuse-cli -p zuse-cloud-guest \
    --features zuse-cloud-api/local-acceptance,zuse-cli/local-acceptance,zuse-cloud-guest/local-acceptance
  echo "Stack built in ${SECONDS}s"
fi
exec python3 scripts/acceptance/team-live/flows.py "$@"
