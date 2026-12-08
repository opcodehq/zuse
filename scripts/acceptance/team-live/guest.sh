#!/usr/bin/env bash
# The provider captures guest diagnostics on stderr.
set -euo pipefail
root="$(cd "$(dirname "$0")/../../.." && pwd)"
export CLAUDE_CODE_EXECUTABLE="$root/scripts/acceptance/team-live/model-cli.py"
# The fixture provider starts the guest with a cleared environment.
export ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP=1
guest_args=("$@")
while [ "$#" -gt 0 ]; do
    case "$1" in
        --api-url)
            export ZUSE_API_URL="$2" ZUSE_CLOUD_API_URL="$2"
            ;;
        --workspace-root)
            cd -- "$2"
            ;;
    esac
    shift
done
exec "$root/.context/native-typecheck-target/debug/zuse-cloud-runtime" "${guest_args[@]}" >&2
