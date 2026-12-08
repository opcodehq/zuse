#!/usr/bin/env bash
# The provider captures guest diagnostics on stderr.
set -euo pipefail
root="$(cd "$(dirname "$0")/../../.." && pwd)"
export CLAUDE_CODE_EXECUTABLE="$root/scripts/acceptance/team-live/model-cli.py"
guest_args=("$@")
while [ "$#" -gt 0 ]; do
    if [ "$1" = --workspace-root ]; then
        cd -- "$2"
        break
    fi
    shift
done
exec "$root/.context/native-typecheck-target/debug/zuse-cloud-runtime" "${guest_args[@]}" >&2
