#!/usr/bin/env bash
# One recovery process group per persisted operation; scoped config never enters argv/logs.
# Every refusal prints one short code as its last stderr line: the server
# logs that line as the launch failure reason.
set -euo pipefail
umask 077
fail() { printf '%s\n' "$1" >&2; exit 1; }
trap 'printf "%s\n" recovery_launcher_failed >&2' ERR
operation="${1:-}"
[[ "$operation" =~ ^[a-zA-Z0-9_-]{1,128}$ ]] || fail recovery_operation_invalid
root="${ZUSE_RECOVERY_STATUS_ROOT:-/var/lib/zuse/recovery}"
state="$root/$operation"
mkdir -p "$state" 2>/dev/null || fail recovery_status_directory_unavailable
export ZUSE_USER_DATA="${ZUSE_USER_DATA:-/home/zuse/.zuse-data}"
supervisor="${ZUSE_RUNTIME_SUPERVISOR:-/usr/local/lib/zuse/runtime-supervisor.py}"
if [[ "${2:-}" != --foreground && -f "$supervisor" && ! -L "$supervisor" ]]; then
  action=recover
  [[ "${2:-}" != --cancel ]] || action=cancel-recovery
  trap - ERR
  exec python3 "$supervisor" --data-dir "$ZUSE_USER_DATA" --operation-id "$operation" "$action"
fi
if [[ "${2:-}" != --foreground ]]; then
  [[ "${ZUSE_RUNTIME_PERSISTENT_EXEC_CERTIFIED:-0}" == 1 ]] || fail runtime_supervisor_missing
  case "${ZUSE_RUNTIME_PROVIDER:-}" in boat|e2b|daytona) ;; *) fail recovery_provider_unsupported;; esac
fi
if [[ "${2:-}" == --cancel ]]; then
  : >"$state/cancelled"
  if [[ -f "$state/pid" ]]; then
    recovery_pid=""
    read -r recovery_pid <"$state/pid" || true
    if [[ "$recovery_pid" =~ ^[0-9]+$ ]] && [[ -r "/proc/$recovery_pid/cmdline" ]]; then
      command_line="$(tr '\0' ' ' <"/proc/$recovery_pid/cmdline")"
      if [[ "$command_line" == *"launch-rust-recovery $operation --foreground"* ]]; then
        kill -TERM -- "-$recovery_pid" 2>/dev/null || true
        for _ in {1..50}; do
          kill -0 -- "-$recovery_pid" 2>/dev/null || break
          sleep .1
        done
        if kill -0 -- "-$recovery_pid" 2>/dev/null; then
          kill -KILL -- "-$recovery_pid" 2>/dev/null || true
        fi
      fi
    fi
  fi
  exit 0
fi
if [[ "${2:-}" != --foreground ]]; then
  [[ -f "$state/config.json" && ! -L "$state/config.json" ]] || fail recovery_config_missing
  nohup setsid "$0" "$operation" --foreground >>"$state/helper.log" 2>&1 </dev/null &
  exit 0
fi
exec 9>"$state/runner.lock"
flock -n 9 || exit 0
if [[ -f "$state/cancelled" ]]; then exit 0; fi
if [[ -f "$state/uploaded" || -f "$state/restored" ]]; then exit 0; fi
printf '%s\n' "$$" >"$state/pid"
trap 'rm -f -- "$state/pid"' EXIT
export ZUSE_USER_DATA="${ZUSE_USER_DATA:-/home/zuse/.zuse-data}"
export ZUSE_ARCHIVE_CONFIG="$(cat "$state/config.json")"
unset BOXD_API_KEY BOAT_API_KEY E2B_API_KEY DAYTONA_API_KEY PRIZED_API_KEY INSTABOX_API_KEY BLAXEL_API_KEY MORPH_API_KEY SPRITES_TOKEN VERCEL_SANDBOX_TOKEN CLOUD_DATA_ENCRYPTION_KEY CLOUD_CREDENTIAL_VAULT_KEY RELAY_MINT_PRIVATE_JWK WORKOS_API_KEY
unset ANTHROPIC_API_KEY CLAUDE_CODE_OAUTH_TOKEN OPENAI_API_KEY XAI_API_KEY GROK_API_KEY
binary="${ZUSE_RUNTIME_BINARY:-/usr/local/bin/zuse-cloud-runtime}"
# The helper writes its failure code here; helpers before 0.28.0 write nothing.
failure="$state/failure-code.next"
rm -f -- "$failure"
printf 'recovery attempt started at %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" >&2
if ZUSE_RECOVERY_FAILURE_FILE="$failure" "$binary" recover >"$state/result.next"; then
  rm -f -- "$failure"
  if grep -qx 'workspace_archive_uploaded' "$state/result.next"; then
    mv -- "$state/result.next" "$state/uploaded"
  elif grep -qx 'workspace_archive_restored' "$state/result.next"; then
    mv -- "$state/result.next" "$state/restored"
  else
    printf '%s\n' recovery_result_unrecognized >"$state/failed"
    fail recovery_result_unrecognized
  fi
else
  # `failed` holds one code. Servers only check that it exists, so the
  # generic code stays the fallback when the helper names none.
  code=archive-upload-failed
  if [[ -f "$failure" && ! -L "$failure" ]]; then
    candidate=""
    IFS= read -r candidate <"$failure" || true
    if [[ "$candidate" =~ ^[a-z][a-z0-9_:-]{0,95}$ ]]; then code="$candidate"; fi
  fi
  rm -f -- "$failure"
  printf '%s\n' "$code" >"$state/failed"
  printf 'recovery attempt failed: %s\n' "$code" >&2
  exit 1
fi
