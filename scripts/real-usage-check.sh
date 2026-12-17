#!/usr/bin/env bash
# Real-usage check of a branch before merge: build that ref's desktop with the
# release gate and run the gate's flows against staging. The gate drives the
# real desktop Shell, its UI state and the embedded engine, signed in to the
# staging owner, and asserts on what the window shows
# (crates/ui/src/shell/release_gate.rs, flows 1-10).
#
#   scripts/real-usage-check.sh <ref>                    # every flow
#   scripts/real-usage-check.sh --flows "2 6" <ref>      # some flows
#   scripts/real-usage-check.sh --strict <ref>           # known failures count too
#   scripts/real-usage-check.sh --gate-from <ref2> <ref> # take flows 6-10 from ref2
#
# A ref without flows 6-10 (cut before they landed) gets them by merging
# --gate-from (default origin/main) into a scratch checkout; if that merge
# conflicts, only the ref's own flows run.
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
# the list. The gate runs headless (GPUI's test platform), so it takes no
# screenshots: AGENTS.md still asks for screenshots of the real app.
set -uo pipefail

# Known failures on main: flow -> the PR or branch expected to fix it.
# Remove a line when its fix lands and the flow passes on main.
declare -A expected=(
  [6]="a cloud Zapper gives no reply after its question is answered; branch swarajbachu/zapper-kickoff-on-start"
  [7]="a cloud Zapper's worker thread stays on Thread is starting; no fix in flight (cloud-zapper-parity.md)"
  [8]="team computers replace a healthy socket every ~17 s; #1037 (skips until staging has a team)"
)

flows="1 2 3 4 5 6 7 8 9 10"
strict=0
gate_from=origin/main
ref=
while [ $# -gt 0 ]; do
  case $1 in
    --flows) flows=$2; shift 2 ;;
    --strict) strict=1; shift ;;
    --gate-from) gate_from=$2; shift 2 ;;
    -h|--help) sed -n '2,33p' "$0"; exit 0 ;;
    -*) echo "unknown option $1" >&2; exit 2 ;;
    *) ref=$1; shift ;;
  esac
done
[ -n "$ref" ] || { echo "usage: scripts/real-usage-check.sh [--flows \"1 2\"] [--strict] [--gate-from REF] <ref>" >&2; exit 2; }

repo=$(git -C "$(dirname "$0")/.." rev-parse --show-toplevel) || exit 2
if [ -z "${ZUSE_CHECK_ROOT:-}" ]; then
  if [ -d /run/vercel/share ]; then ZUSE_CHECK_ROOT=/run/vercel/share; else ZUSE_CHECK_ROOT=$repo/.context; fi
fi
work=$ZUSE_CHECK_ROOT/real-usage-check
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$ZUSE_CHECK_ROOT/real-usage-check-target}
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
free_gb=$(df -Pk "$(dirname "$CARGO_TARGET_DIR")" | awk 'NR==2 {print int($4/1048576)}')
if [ "${free_gb:-0}" -lt "$need" ]; then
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

gate_file=crates/ui/src/shell/release_gate/everyday.rs
if [ ! -f "$gate_file" ]; then
  if git -c user.name=real-usage-check -c user.email=check@localhost merge -q --no-edit "$gate_from" > /dev/null 2>&1; then
    echo "The ref predates flows 6-10: merged them in from $gate_from (scratch checkout only)"
  else
    git merge --abort > /dev/null 2>&1
    echo "warning: $ref predates flows 6-10 and merging $gate_from conflicts; running its own flows 1-5 only" >&2
    flows=$(for f in $flows; do [ "$f" -le 5 ] && printf '%s ' "$f"; done)
  fi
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
PATH="$shim:$PATH" bash scripts/desktop-release-gate.sh $flows 2>&1 | tee "$log"

echo
echo "Real-usage check of $ref ($(git rev-parse --short HEAD)) against staging"
echo
echo "| Flow | Result |"
echo "| --- | --- |"
unexpected=0
for flow in $flows; do
  line=$(grep -E "^\| $flow \| " "$log" | tail -n 1)
  result=$(printf '%s' "$line" | awk -F' \\| ' '{print $3}' | sed 's/ |$//')
  known=${expected[$flow]:-}
  if [ -z "$result" ]; then
    unexpected=1
    echo "| $flow | NOT RUN: the gate stopped before this flow (see the log above) |"
    continue
  fi
  case $result in
    passed*)
      [ -n "$known" ] && result="$result. Listed as a known failure ($known): it passes now, drop it from scripts/real-usage-check.sh" ;;
    skipped*|*infra*)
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
