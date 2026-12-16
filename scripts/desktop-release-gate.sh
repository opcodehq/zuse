#!/usr/bin/env bash
# The desktop release gate: the real desktop Shell, its UI state and the
# embedded engine, signed in to staging, doing the core user flows
# (crates/ui/src/shell/release_gate.rs). release.yml publishes nothing until
# it passes.
#
#   scripts/desktop-release-gate.sh            # every flow
#   scripts/desktop-release-gate.sh 2 4        # flows 2 and 4
#
# Staging access (never printed), one of:
#   ZUSE_GATE_SSH_KEY      private key for the staging host's gate access
#                          command (CI: the DESKTOP_GATE_SSH_KEY secret)
#   ZUSE_GATE_SSH_KEY_FILE the same key as a file
#   ZUSE_GATE_TOKEN_COMMAND / ZUSE_GATE_RESTART_API_COMMAND  commands of your own
# ZUSE_GATE_HOST (default root@5.161.217.85) and ZUSE_GATE_ATTEMPTS (default 2)
# adjust the rest. Each flow is retried that many times before it fails.
# ZUSE_GATE_LOG (a tracing filter, e.g. zuse_ui=info,zuse_engine=info) adds
# the app's own log to the output.
set -uo pipefail
cd "$(dirname "$0")/.."

flows=("$@")
[ ${#flows[@]} -gt 0 ] || flows=(1 2 3 4 5)
attempts=${ZUSE_GATE_ATTEMPTS:-2}
host=${ZUSE_GATE_HOST:-root@5.161.217.85}
access=/root/e2e/desktop-gate-access.py
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

if [ -z "${ZUSE_GATE_TOKEN_COMMAND:-}" ]; then
  key=${ZUSE_GATE_SSH_KEY_FILE:-}
  if [ -z "$key" ] && [ -n "${ZUSE_GATE_SSH_KEY:-}" ]; then
    key="$work/key"
    (umask 077 && printf '%s\n' "$ZUSE_GATE_SSH_KEY" > "$key")
  fi
  if [ -z "$key" ]; then
    echo "::error title=Desktop release gate::No staging access: set ZUSE_GATE_SSH_KEY (secret DESKTOP_GATE_SSH_KEY) or ZUSE_GATE_TOKEN_COMMAND"
    exit 1
  fi
  ssh_cmd="ssh -i '$key' -o BatchMode=yes -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile='$work/known_hosts' -o ConnectTimeout=20 $host"
  export ZUSE_GATE_TOKEN_COMMAND="$ssh_cmd $access token"
  export ZUSE_GATE_RESTART_API_COMMAND="$ssh_cmd $access restart-api"
fi

cargo_args=(--locked --profile ci -p zuse-ui --features release-gate --lib)
echo "Building the desktop with the release gate…"
if ! cargo test "${cargo_args[@]}" --no-run; then
  echo "::error title=Desktop release gate::The desktop failed to build"
  exit 1
fi

declare -A names=(
  [1]=flow_1_new_zapper_on_cloud
  [2]=flow_2_new_cloud_chat
  [3]=flow_3_cloud_chat_reconnects
  [4]=flow_4_slack_settings
  [5]=flow_5_agent_accounts
)
summary=()
failed=0
for flow in "${flows[@]}"; do
  test=${names[$flow]:-}
  if [ -z "$test" ]; then
    echo "Unknown flow $flow (flows are 1-5)"
    exit 2
  fi
  result=failed
  for attempt in $(seq 1 "$attempts"); do
    log="$work/flow-$flow-$attempt.log"
    echo "── Flow $flow ($test), attempt $attempt of $attempts"
    if cargo test "${cargo_args[@]}" "shell::release_gate::$test" -- --exact --test-threads=1 --nocapture 2>&1 | tee "$log"; then
      if grep -q "DESKTOP RELEASE GATE PASSED" "$log"; then
        result=passed
        break
      fi
    fi
  done
  if [ "$result" = passed ]; then
    summary+=("| $flow | $test | passed (attempt $attempt) |")
  else
    failed=1
    # The failure names the flow, what was expected and the UI state seen.
    block=$(sed -n '/DESKTOP RELEASE GATE FAILED/,/^timeline:/p' "$log" | grep -v '^timeline:' | head -n 8)
    [ -n "$block" ] || block=$(tail -n 20 "$log")
    expected=$(printf '%s\n' "$block" | sed -n 's/^expected: //p' | head -n 1)
    seen=$(printf '%s\n' "$block" | sed -n 's/^UI state seen: //p' | head -n 1)
    printf '%s\n' "$block"
    echo "::error title=Desktop release gate: flow $flow failed::expected ${expected:-see log} — UI state seen: ${seen:-see log}"
    summary+=("| $flow | $test | **failed** after $attempts attempts: ${expected:-see log} — seen: ${seen:-see log} |")
  fi
done

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  {
    echo "### Desktop release gate"
    echo
    echo "| Flow | Test | Result |"
    echo "| --- | --- | --- |"
    printf '%s\n' "${summary[@]}"
  } >> "$GITHUB_STEP_SUMMARY"
fi
printf '%s\n' "${summary[@]}"
exit $failed
