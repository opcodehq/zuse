#!/usr/bin/env bash
# A fresh staging token into $PRIVATE/token. Needs GATE_KEY, which only this step has.
set -euo pipefail
umask 077
# Read from the release gate's script, so they are written nowhere else.
host=$(sed -n 's/^host=.*:-\(.*\)}$/\1/p' scripts/desktop-release-gate.sh)
access=$(sed -n 's/^access=.*\(\/root[^"} ]*\).*$/\1/p' scripts/desktop-release-gate.sh)
[ -n "$host" ] && [ -n "$access" ] || { echo "the gate script changed"; exit 1; }
mkdir -p "$PRIVATE"
key=$(mktemp "$PRIVATE/k.XXXXXX")
trap 'rm -f "$key" "$PRIVATE/token.new"' EXIT
printf '%s\n' "$GATE_KEY" > "$key"
unset GATE_KEY
for attempt in 1 2 3; do
  if ssh -i "$key" -o BatchMode=yes -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile="$PRIVATE/known_hosts" -o ConnectTimeout=20 \
    "$host" "$access" token > "$PRIVATE/token.new" 2> /dev/null; then break; fi
  sleep 5
done
token=$(tr -d '[:space:]' < "$PRIVATE/token.new")
[[ "$token" =~ ^[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$ ]] || { echo "no token"; exit 1; }
echo "::add-mask::$token"
mv "$PRIVATE/token.new" "$PRIVATE/token"
echo "token ready"
