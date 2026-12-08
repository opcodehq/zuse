#!/usr/bin/env bash
# Preserve the fixture repository identity in Git config while keeping its transport local.
set -euo pipefail
origin=${ZUSE_LOCAL_DIRECTORY_ORIGIN:?A team-live service origin is required}
[[ "$origin" =~ ^http://127\.0\.0\.1:[0-9]{1,5}/?$ ]] || exit 2
script_dir="$(cd "$(dirname "$(readlink -f "$0")")" && pwd)"
# Apply this only to the rewritten HTTP origin. Its helper calls the checkout's
# existing broker with the original HTTPS identity on stdin.
exec /usr/bin/git -c "url.${origin%/}/git/.insteadOf=https://github.com/" \
  -c "credential.${origin%/}.helper=" \
  -c "credential.${origin%/}.helper=!python3 \"$script_dir/git-credential.py\"" "$@"
