#!/usr/bin/env bash
# Real-usage check of a branch before merge: build that ref's desktop with the
# release gate and run the gate's flows against staging. The gate drives the
# real desktop Shell, its UI state and the embedded engine, signed in to the
# staging owner, and asserts on what the window shows
# (crates/ui/src/shell/release_gate.rs, flows 1-17).
#
#   scripts/real-usage-check.sh <ref>                    # every flow
#   scripts/real-usage-check.sh --flows "2 6" <ref>      # some flows
#   scripts/real-usage-check.sh --strict <ref>           # known failures count too
#
# The ref's own desktop and gate are what run: nothing is merged in. A ref
# cut before flows 6-10 landed runs its flows 1-5, one cut before flow 11
# runs its 1-10, one cut before flows 12-17 runs its 1-11, and the flows it
# lacks are reported NOT RUN (rebase the ref onto main to get them).
#
# Staging access, as for scripts/desktop-release-gate.sh (never printed):
# ZUSE_GATE_SSH_KEY_FILE (locally .context/deploy-access/desktop-gate_ed25519)
# or ZUSE_GATE_SSH_KEY, or ZUSE_GATE_*_COMMAND.
#
# Where it builds: ZUSE_CHECK_ROOT (default /run/vercel/share when it exists,
# else .context), one reused checkout and target directory, so a second run
# only rebuilds what changed. Every cargo call goes through ZUSE_CARGO_SLOT
# (default /run/vercel/share/cargo-slot.sh when present, the shared build
# slots); the flows themselves run outside the slot. ZUSE_GATE_ATTEMPTS
# defaults to 1 here, CARGO_BUILD_JOBS to 4.
#
# Results per flow: passed; expected failure (a known bug with the PR or
# branch meant to fix it, listed below); FAILED; skipped or infra, which mean
# NOT VERIFIED. Exit 1 on any unexpected failure, or on any failure with
# --strict. A known failure that passes is reported so it can be dropped from
# the list. Exit 2 when none of the asked-for flows can run. One run at a
# time per ZUSE_CHECK_ROOT: a second run waits for the scratch checkout. The
# gate runs headless (GPUI's test platform), so it takes no
# screenshots: AGENTS.md still asks for screenshots of the real app.
set -uo pipefail

# Known failures on main: flow -> the PR or branch expected to fix it.
# Remove a line when its fix lands and the flow passes on main.
declare -A expected=(
  [7]="a cloud Intern's worker thread stays on Thread is starting: the server refused create-thread (cloud_orchestration_source_config_missing) for a coordinator whose turns all came from the computer; #1046 (drop this once flow 7 passes on main)"
  [8]="team computers replace a healthy socket every ~17 s; #1037 (skips until staging has a team)"
  [11]="a team cloud Intern's queue Send next, image send and model change are refused; #1195 (drop this once flow 11 passes on main)"
)

flows="1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17"
strict=0
ref=
while [ $# -gt 0 ]; do
  case $1 in
    --flows) flows=$2; shift 2 ;;
    --strict) strict=1; shift ;;
    -h|--help) sed -n '2,34p' "$0"; exit 0 ;;
    -*) echo "unknown option $1" >&2; exit 2 ;;
    *) ref=$1; shift ;;
  esac
done
[ -n "$ref" ] || { echo "usage: scripts/real-usage-check.sh [--flows \"1 2\"] [--strict] <ref>" >&2; exit 2; }

repo=$(git -C "$(dirname "$0")/.." rev-parse --show-toplevel) || exit 2
if [ -z "${ZUSE_CHECK_ROOT:-}" ]; then
  if [ -d /run/vercel/share ]; then ZUSE_CHECK_ROOT=/run/vercel/share; else ZUSE_CHECK_ROOT=$repo/.context; fi
fi
work=$ZUSE_CHECK_ROOT/real-usage-check
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$ZUSE_CHECK_ROOT/real-usage-check-target}
mkdir -p "$ZUSE_CHECK_ROOT" "$(dirname "$CARGO_TARGET_DIR")" || exit 2
# The scratch checkout is shared by every run with this root: hold it from
# the checkout through the last flow so another run cannot switch it.
exec 8> "$work.lock" || exit 2
if ! flock -n 8; then
  echo "Another real-usage check is using $work; waiting for it to finish" >&2
  flock 8 || exit 2
fi
# The gate runs from the scratch checkout: a relative key path must not
# resolve inside it.
if [ -n "${ZUSE_GATE_SSH_KEY_FILE:-}" ]; then
  case $ZUSE_GATE_SSH_KEY_FILE in
    /*) ;;
    *) ZUSE_GATE_SSH_KEY_FILE=$PWD/$ZUSE_GATE_SSH_KEY_FILE ;;
  esac
  [ -r "$ZUSE_GATE_SSH_KEY_FILE" ] || { echo "ZUSE_GATE_SSH_KEY_FILE $ZUSE_GATE_SSH_KEY_FILE is not readable" >&2; exit 2; }
  export ZUSE_GATE_SSH_KEY_FILE
fi
slot=${ZUSE_CARGO_SLOT:-}
[ -n "$slot" ] || { [ -x /run/vercel/share/cargo-slot.sh ] && slot=/run/vercel/share/cargo-slot.sh; }
export ZUSE_GATE_ATTEMPTS=${ZUSE_GATE_ATTEMPTS:-1}
# Other builds share the machine; a full-width link of the desktop ran out
# of memory beside them.
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}

# A first desktop test build needs about 8 GB, a rebuild into an existing
# target directory far less; never fill the disk.
need=8
[ -d "$CARGO_TARGET_DIR" ] && need=3
if ! free_gb=$(df -Pk "$(dirname "$CARGO_TARGET_DIR")" 2>/dev/null | awk 'NR==2 {print int($4/1048576)}') \
  || [ -z "$free_gb" ]; then
  echo "Could not read the free space of $(dirname "$CARGO_TARGET_DIR")" >&2
  exit 2
fi
if [ "$free_gb" -lt "$need" ]; then
  echo "Only ${free_gb} GB free for $CARGO_TARGET_DIR; the desktop build needs about $need. Free space first." >&2
  exit 2
fi

git -C "$repo" fetch -q origin || echo "warning: git fetch failed; using local refs" >&2
commit=$(git -C "$repo" rev-parse --verify "$ref^{commit}" 2>/dev/null \
  || git -C "$repo" rev-parse --verify "origin/$ref^{commit}" 2>/dev/null) \
  || { echo "unknown ref $ref" >&2; exit 2; }
if [ -d "$work/.git" ] || [ -f "$work/.git" ]; then
  git -C "$work" merge --abort > /dev/null 2>&1
  git -C "$work" reset -q --hard && git -C "$work" checkout -q --detach "$commit" || exit 2
else
  git -C "$repo" worktree add -q --detach "$work" "$commit" || exit 2
fi
cd "$work" || exit 2
echo "Checking $ref ($(git log -1 --format='%h %s'))"

# The flows asked for stay in the report; the ones this ref has are run.
runnable=$flows
if [ ! -f crates/ui/src/shell/release_gate/everyday.rs ]; then
  runnable=$(for f in $flows; do [ "$f" -le 5 ] && printf '%s ' "$f"; done)
  echo "warning: $ref predates flows 6-11; running only its own flows 1-5 (rebase it onto main for the rest)" >&2
elif [ ! -f crates/ui/src/shell/release_gate/team_intern.rs ]; then
  runnable=$(for f in $flows; do [ "$f" -le 10 ] && printf '%s ' "$f"; done)
  echo "warning: $ref predates flow 11; running only its own flows 1-10 (rebase it onto main for the rest)" >&2
elif [ ! -f crates/ui/src/shell/release_gate/owner_scenarios.rs ]; then
  runnable=$(for f in $flows; do [ "$f" -le 11 ] && printf '%s ' "$f"; done)
  echo "warning: $ref predates flows 12-17; running only its own flows 1-11 (rebase it onto main for the rest)" >&2
fi
if [ -z "${runnable// /}" ]; then
  echo "None of the flows asked for ($flows) exist on $ref; nothing was checked. Rebase it onto main." >&2
  echo
  echo "| Flow | Result |"
  echo "| --- | --- |"
  for flow in $flows; do
    echo "| $flow | NOT RUN: $ref predates this flow; NOT VERIFIED (rebase it onto main) |"
  done
  exit 2
fi

# cargo, through the build slots. A flow run builds through the slot (a
# no-op after the first build), then runs the test binary outside it, so a
# 10-minute flow never holds a slot other builds wait for.
shim=$(mktemp -d)
trap 'rm -rf "$shim"' EXIT
real_cargo=$(command -v cargo) || { echo "cargo not found" >&2; exit 2; }
cat > "$shim/cargo" <<EOF
#!/usr/bin/env bash
wrap() { if [ -n "$slot" ]; then "$slot" "$real_cargo" "\$@"; else "$real_cargo" "\$@"; fi; }
[ "\${1:-}" = test ] || { wrap "\$@"; exit \$?; }
build=(); after=(); filter=; seen=0
for a in "\${@:2}"; do
  if [ \$seen = 1 ]; then after+=("\$a")
  elif [ "\$a" = -- ]; then seen=1
  elif [[ \$a == shell::release_gate::* ]]; then filter=\$a
  else build+=("\$a"); fi
done
[ -n "\$filter" ] || { wrap "\$@"; exit \$?; }
exe=\$(wrap test "\${build[@]}" --no-run --message-format=json 2>/dev/null | python3 -c '
import json, sys
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m.get("profile", {}).get("test") and m["target"]["name"] == "zuse_ui":
        print(m["executable"])
' | tail -n 1)
[ -n "\$exe" ] || { echo "real-usage-check: the gate's test binary was not built" >&2; exit 1; }
cd crates/ui && CARGO_MANIFEST_DIR=\$PWD exec "\$exe" "\$filter" "\${after[@]}"
EOF
chmod +x "$shim/cargo"

log=$(mktemp)
# shellcheck disable=SC2086
PATH="$shim:$PATH" bash scripts/desktop-release-gate.sh $runnable 2>&1 | tee "$log"

echo
echo "Real-usage check of $ref (${commit:0:9}) against staging"
echo
echo "| Flow | Result |"
echo "| --- | --- |"
unexpected=0
for flow in $flows; do
  line=$(grep -E "^\| $flow \| " "$log" | tail -n 1)
  result=$(printf '%s' "$line" | awk -F' \\| ' '{print $3}' | sed 's/ |$//')
  known=${expected[$flow]:-}
  if [[ " $runnable " != *" $flow "* ]]; then
    echo "| $flow | NOT RUN: $ref predates this flow; NOT VERIFIED (rebase it onto main) |"
    continue
  fi
  if [ -z "$result" ]; then
    unexpected=1
    echo "| $flow | NOT RUN: the gate stopped before this flow (see the log above) |"
    continue
  fi
  case $result in
    passed*)
      [ -n "$known" ] && result="$result. Listed as a known failure ($known): it passes now, drop it from scripts/real-usage-check.sh" ;;
    skipped*|'**infra**'*)
      result="NOT VERIFIED: $result" ;;
    *)
      if [ -n "$known" ] && [ "$strict" = 0 ]; then
        result="expected failure ($known): $result"
      else
        unexpected=1
        result="FAILED: $result"
      fi ;;
  esac
  echo "| $flow | $result |"
done
echo
echo "No screenshots: the gate runs on GPUI's headless test platform. Drive the real app for screenshots (AGENTS.md)."
rm -f "$log"
exit $unexpected
