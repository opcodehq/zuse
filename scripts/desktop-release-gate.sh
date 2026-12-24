#!/usr/bin/env bash
# The desktop release gate: the real desktop Shell, its UI state and the
# embedded engine, signed in to staging, doing the core user flows
# (crates/ui/src/shell/release_gate.rs). release.yml publishes nothing until
# it passes.
#
#   scripts/desktop-release-gate.sh            # the release flows, 1-5 and 11-17
#   scripts/desktop-release-gate.sh 2 4        # flows 2 and 4
#   scripts/desktop-release-gate.sh 6 7 8 9 10 # the everyday flows 1-5 miss
#   scripts/desktop-release-gate.sh 11         # a cloud Intern in a team workspace
#   scripts/desktop-release-gate.sh 12 13 14 15 16 17 # the owner's scenarios:
#                                    model change, steer, sleep, queue
#
# To check a branch before merge, scripts/real-usage-check.sh <ref> builds it
# and runs every flow, with known failures marked.
#
# Staging access (never printed), one of:
#   ZUSE_GATE_SSH_KEY      private key for the staging host's gate access
#                          command (CI: the DESKTOP_GATE_SSH_KEY secret)
#   ZUSE_GATE_SSH_KEY_FILE the same key as a file
#   ZUSE_GATE_TOKEN_COMMAND / ZUSE_GATE_RESTART_API_COMMAND /
#   ZUSE_GATE_SLACK_COMMAND  commands of your own
# ZUSE_GATE_HOST (default root@5.161.217.85) and ZUSE_GATE_ATTEMPTS (default 2)
# adjust the rest. Each flow is retried that many times before it fails.
# ZUSE_GATE_LOG (a tracing filter, e.g. zuse_ui=info,zuse_engine=info) adds
# the app's own log to the output.
#
# Outcomes per flow: passed; skipped (staging has the feature off, a
# warning); failed (the app did the wrong thing: blocks the release, exit 1);
# infra (staging or the gate's access to it was down, so nothing was tested).
# Infra blocks a release: with ZUSE_GATE_FOR_RELEASE=1 (release.yml, v* tags)
# it fails the gate, exit 1, so a release never passes without testing
# anything. Otherwise (manual runs) it is reported loudly but exits 0.
set -uo pipefail
cd "$(dirname "$0")/.."

flows=("$@")
[ ${#flows[@]} -gt 0 ] || flows=(1 2 3 4 5 11 12 13 14 15 16 17)
attempts=${ZUSE_GATE_ATTEMPTS:-2}
host=${ZUSE_GATE_HOST:-root@5.161.217.85}
access=/root/e2e/desktop-gate-access.py
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
staging=https://api-rust-stag.zuse.sh
summary=()

for_release=${ZUSE_GATE_FOR_RELEASE:-0}

# Staging or the gate's access is down: nothing was tested. A release fails;
# a manual run says so loudly and blocks nothing.
infra_exit() {
  if [ "$for_release" = 1 ]; then
    echo "::error title=Desktop release gate: INFRA (blocks the release)::$1. No flow was tested, so this release is not verified; fix access and run the release again."
    summary+=("| all | — | **infra** (blocks the release): $1 |")
    report
    exit 1
  fi
  echo "::error title=Desktop release gate: INFRA (not blocking)::$1. No flow was tested; run the gate again once staging is back."
  summary+=("| all | — | **infra** (not blocking): $1 |")
  report
  exit 0
}
report() {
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
}

if [ -z "${ZUSE_GATE_TOKEN_COMMAND:-}" ]; then
  key=${ZUSE_GATE_SSH_KEY_FILE:-}
  if [ -z "$key" ] && [ -n "${ZUSE_GATE_SSH_KEY:-}" ]; then
    key="$work/key"
    (umask 077 && printf '%s\n' "$ZUSE_GATE_SSH_KEY" > "$key")
  fi
  if [ -z "$key" ]; then
    infra_exit "No staging access: the repository secret DESKTOP_GATE_SSH_KEY is missing or empty (it sets ZUSE_GATE_SSH_KEY; locally set ZUSE_GATE_SSH_KEY, ZUSE_GATE_SSH_KEY_FILE or ZUSE_GATE_TOKEN_COMMAND)"
  fi
  ssh_cmd="ssh -i '$key' -o BatchMode=yes -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile='$work/known_hosts' -o ConnectTimeout=20 $host"
  export ZUSE_GATE_TOKEN_COMMAND="$ssh_cmd $access token"
  export ZUSE_GATE_RESTART_API_COMMAND="$ssh_cmd $access restart-api"
  export ZUSE_GATE_SLACK_COMMAND="$ssh_cmd $access slack-mention"
fi

# Staging up and a token mintable, with retries, before anything is built.
up=0
for try in 1 2 3 4 5; do
  if curl -sf -m 15 -o /dev/null "$staging/healthz" \
    && sh -c "$ZUSE_GATE_TOKEN_COMMAND" > /dev/null 2> "$work/access.err"; then
    up=1
    break
  fi
  echo "Staging or its access is not answering (try $try of 5); retrying in 30s"
  sleep 30
done
[ "$up" = 1 ] || infra_exit "Staging ($staging/healthz) or minting a staging token failed 5 times: $(head -c 300 "$work/access.err" 2>/dev/null)"

cargo_args=(--locked --profile ci -p zuse-ui --features release-gate --lib)
echo "Building the desktop with the release gate…"
if ! cargo test "${cargo_args[@]}" --no-run; then
  echo "::error title=Desktop release gate::The desktop failed to build"
  exit 1
fi

declare -A names=(
  [1]=flow_1_new_intern_on_cloud
  [2]=flow_2_new_cloud_chat
  [3]=flow_3_cloud_chat_reconnects
  [4]=flow_4_slack_settings
  [5]=flow_5_agent_accounts
  [6]=flow_6_intern_kickoff_and_question
  [7]=flow_7_intern_worker_thread
  [8]=flow_8_team_chat_stays_connected
  [9]=flow_9_deploy_shows_no_reconnect
  [10]=flow_10_slack_started_chat
  [11]=flow_11_team_intern
  [12]=flow_12_cloud_chat_model_change
  [13]=flow_13_intern_model_change
  [14]=flow_14_steer_running_turn
  [15]=flow_15_intern_answer_while_asleep
  [16]=flow_16_models_while_asleep
  [17]=flow_17_queue_send_next_once
)
failed=0
infra=0
for flow in "${flows[@]}"; do
  test=${names[$flow]:-}
  if [ -z "$test" ]; then
    echo "Unknown flow $flow (flows are 1-17; 18-23 need the local stack, scripts/fast-flows.sh)"
    exit 2
  fi
  result=failed
  for attempt in $(seq 1 "$attempts"); do
    log="$work/flow-$flow-$attempt.log"
    echo "── Flow $flow ($test), attempt $attempt of $attempts"
    cargo test "${cargo_args[@]}" "shell::release_gate::$test" -- --exact --test-threads=1 --nocapture 2>&1 | tee "$log"
    if grep -q "DESKTOP RELEASE GATE PASSED" "$log"; then
      result=passed
      break
    elif grep -q "DESKTOP RELEASE GATE SKIPPED" "$log"; then
      result=skipped
      break
    elif grep -q "DESKTOP RELEASE GATE INFRA FAILURE" "$log"; then
      result=infra
    else
      result=failed
    fi
  done
  case $result in
    passed)
      summary+=("| $flow | $test | passed (attempt $attempt) |")
      continue
      ;;
    skipped)
      reason=$(sed -n 's/^DESKTOP RELEASE GATE SKIPPED: [^:]*: //p' "$log" | head -n 1)
      echo "::warning title=Desktop release gate: flow $flow skipped::$reason"
      summary+=("| $flow | $test | skipped: $reason |")
      continue
      ;;
  esac
  # The report names the flow, what was expected and the UI state seen.
  block=$(sed -n '/DESKTOP RELEASE GATE \(FAILED\|INFRA FAILURE\)/,/^timeline:/p' "$log" | grep -v '^timeline:' | head -n 8)
  [ -n "$block" ] || block=$(tail -n 20 "$log")
  expected=$(printf '%s\n' "$block" | sed -n 's/^expected: //p' | head -n 1)
  seen=$(printf '%s\n' "$block" | sed -n 's/^UI state seen: //p' | head -n 1)
  printf '%s\n' "$block"
  if [ "$result" = infra ]; then
    infra=1
    echo "::error title=Desktop release gate: flow $flow INFRA::staging or the gate's access failed, the app was not tested: ${seen:-see log}"
    summary+=("| $flow | $test | **infra** after $attempts attempts: ${seen:-see log} |")
  else
    failed=1
    echo "::error title=Desktop release gate: flow $flow failed::expected ${expected:-see log} — UI state seen: ${seen:-see log}"
    summary+=("| $flow | $test | **failed** after $attempts attempts: ${expected:-see log} — seen: ${seen:-see log} |")
  fi
done

report
if [ "$failed" = 0 ] && [ "$infra" = 1 ]; then
  if [ "$for_release" = 1 ]; then
    echo "::error title=Desktop release gate: INFRA (blocks the release)::Some flows could not run because of staging, so this release is not verified"
    exit 1
  fi
  echo "::error title=Desktop release gate: INFRA (not blocking)::Some flows could not run because of staging; no flow failed on the app itself"
fi
exit $failed
