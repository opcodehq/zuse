#!/usr/bin/env bash
# Re-run archive backups (backup-then-delete) that stopped for attention with
# `archive-verification-scratch-full` or `archive-capture-failed` (or were
# paused by this script's `pause`).
#
# Run on the single host as root, only after a release with disk-backed
# verification scratch and the parked-runtime capture fix is deployed.
#
#   rerun-archive-backups.sh status                 read-only overview
#   rerun-archive-backups.sh preflight              read-only deploy checks
#   rerun-archive-backups.sh plan                   read-only: the order `all` uses
#   rerun-archive-backups.sh one <workspace> --yes  re-run one backup and watch it
#   rerun-archive-backups.sh all --yes              re-run every one, one at a time,
#                                                   stopping at the first failure
#   rerun-archive-backups.sh pause [<workspace>]    rollback: stop backups that have
#                                                   not been picked up yet
#
# A backup that verifies DELETES the archived computer (its retention ended;
# the backup is what Unarchive restores from). A backup that fails puts the
# computer back to sleep and the job stops again with its code.
#
# Environment: ZUSE_ENV (default production), ZUSE_DB_URL_FILE (default
# /root/.zuse-ps-migrator.url), ZUSE_DB_SCHEMA (default zuse_<env>),
# WATCH_TIMEOUT_S (default 2700: 30 min capture limit plus verification).
set -euo pipefail
ENVIRONMENT="${ZUSE_ENV:-production}"
URL_FILE="${ZUSE_DB_URL_FILE:-/root/.zuse-ps-migrator.url}"
SCHEMA="${ZUSE_DB_SCHEMA:-zuse_${ENVIRONMENT}}"
WORKER="zuse-${ENVIRONMENT}-worker-1"
WATCH_TIMEOUT_S="${WATCH_TIMEOUT_S:-2700}"
CODES="'archive-verification-scratch-full','archive-capture-failed','operator-paused'"
[[ "$SCHEMA" =~ ^[a-z_][a-z0-9_]*$ ]] || { echo "invalid schema" >&2; exit 2; }

# psql in a throwaway container. The URL is split into libpq environment
# variables that docker inherits by name, so no command line (docker's or
# psql's) ever carries the password.
sql() (
  local url rest userinfo hostpath query pair key value
  url="$(cat "$URL_FILE")"
  [[ "$url" =~ ^postgres(ql)?://([^@/]+)@([^/?]+)/([^?]+)(\?(.*))?$ ]] || { echo "unsupported database URL" >&2; exit 2; }
  userinfo="${BASH_REMATCH[2]}"; hostpath="${BASH_REMATCH[3]}"; query="${BASH_REMATCH[6]}"
  # Percent escapes only: libpq keeps a literal '+' in a URI.
  decode() { printf '%b' "${1//%/\\x}"; }
  export PGDATABASE; PGDATABASE="$(decode "${BASH_REMATCH[4]}")"
  export PGUSER; PGUSER="$(decode "${userinfo%%:*}")"
  export PGPASSWORD; PGPASSWORD="$(decode "${userinfo#*:}")"
  export PGHOST="${hostpath%%:*}" PGPORT=5432
  [[ "$hostpath" == *:* ]] && PGPORT="${hostpath##*:}"
  local IFS='&'
  for pair in $query; do
    key="${pair%%=*}"; value="$(decode "${pair#*=}")"
    case "$key" in
      sslmode) export PGSSLMODE="$value" ;;
      sslrootcert) export PGSSLROOTCERT="$value" ;;
      application_name) export PGAPPNAME="$value" ;;
      connect_timeout) export PGCONNECT_TIMEOUT="$value" ;;
      *) echo "unsupported database URL parameter: $key" >&2; exit 2 ;;
    esac
  done
  unset IFS
  docker run --rm -i --network host -e PGHOST -e PGPORT -e PGUSER -e PGPASSWORD -e PGDATABASE \
    -e PGSSLMODE -e PGSSLROOTCERT -e PGAPPNAME -e PGCONNECT_TIMEOUT -e PGOPTIONS postgres:16-alpine \
    psql -X -q -v ON_ERROR_STOP=1 -P pager=off "$@"
)
read_only() { PGOPTIONS="-c default_transaction_read_only=on" sql "$@"; }

valid_workspace() { [[ "$1" =~ ^workspace_[a-f0-9]{32}$ ]] || { echo "invalid workspace id" >&2; exit 2; }; }

status() {
  read_only <<SQL
SET search_path=${SCHEMA};
SELECT o.workspace_id, o.phase, w.state, w.status_code,
       j.state AS job, j.last_error_code AS job_error, j.attempts||'/'||j.max_attempts AS tries,
       jsonb_array_length(o.manifest->'chunks') AS chunks,
       w.request_config ? 'rustMemoryParked' AS memory_parked,
       o.provider_effects->'capture'->>'state' AS capture,
       o.provider_effects->'verification'->>'lastReason' AS last_verification,
       to_timestamp(o.updated_at/1000) AS updated
FROM zuse_rust_recovery_operations o
JOIN api_cloud_workspaces w USING (workspace_id)
LEFT JOIN zuse_rust_jobs j ON j.kind='workspace-recovery' AND j.resource_id=o.workspace_id AND j.payload->>'operationId'=o.operation_id
ORDER BY o.created_at;
SQL
}

preflight() {
  local dir avail
  dir="$(docker exec "$WORKER" printenv ZUSE_RECOVERY_SCRATCH_DIR || true)"
  [[ -n "$dir" ]] || { echo "FAIL: $WORKER has no ZUSE_RECOVERY_SCRATCH_DIR; deploy the scratch release first" >&2; exit 1; }
  echo "scratch dir: $dir (limit $(docker exec "$WORKER" printenv ZUSE_RECOVERY_SCRATCH_LIMIT_BYTES || echo none) bytes)"
  # The scratch mount itself; before the first verification creates it, the
  # directory that will hold it (the same volume).
  local measured="$dir"
  docker exec "$WORKER" test -d "$dir" || measured="$(dirname "$dir")"
  avail="$(docker exec "$WORKER" df -Pk "$measured" | awk 'NR==2{printf "%.0f", $4*1024}')"
  echo "free on scratch filesystem: $avail bytes"
  (( avail > 2 * 1024 * 1024 * 1024 )) || { echo "FAIL: less than 2 GiB free for verification" >&2; exit 1; }
  docker exec "$WORKER" df -h /tmp | tail -1 | sed 's/^/tmp (must not be used): /'
  echo "worker: $(docker inspect "$WORKER" --format '{{.State.Status}} restarts={{.RestartCount}}')"
}

# Re-run order: backups already uploaded (only verification, no wake) first,
# smallest first; then captures, a memory-parked one first as the canary for
# the parked-runtime fix; the capture whose helper failed after launch last.
plan() {
  read_only -At <<SQL
SET search_path=${SCHEMA};
SELECT o.workspace_id
FROM zuse_rust_recovery_operations o
JOIN api_cloud_workspaces w USING (workspace_id)
JOIN zuse_rust_jobs j ON j.kind='workspace-recovery' AND j.resource_id=o.workspace_id AND j.payload->>'operationId'=o.operation_id
WHERE j.state='failed' AND j.last_error_code IN (${CODES})
  AND o.phase IN ('uploading','verifying')
  AND w.state='archived' AND w.desired_state='archived'
  AND w.request_config->'recoveryArchive'->>'id' = o.operation_id
ORDER BY (o.phase='uploading'),
         (o.provider_effects->'capture'->>'state' IS NOT NULL),
         jsonb_array_length(COALESCE(o.manifest->'chunks','[]'::jsonb)),
         o.created_at;
SQL
}

# Reset exactly one failed job (and a verification's failure count) in one
# transaction. Refuses anything that is not a stopped backup of an archived
# computer for its current archive operation.
reset_one() {
  local ws="$1"
  sql -v ws="$ws" <<SQL
SET search_path=${SCHEMA};
BEGIN;
SELECT set_config('zuse.ws', :'ws', true) \g /dev/null
DO \$\$
DECLARE n int; now_ms bigint := (extract(epoch from clock_timestamp())*1000)::bigint;
BEGIN
  UPDATE zuse_rust_recovery_operations o
     SET provider_effects = o.provider_effects - 'verification', updated_at = now_ms
   WHERE o.workspace_id = current_setting('zuse.ws') AND o.phase = 'verifying';
  UPDATE zuse_rust_jobs j
     SET state='pending', attempts=0, due_at=now_ms, last_error_code=NULL,
         lease_token=NULL, lease_expires_at=NULL, updated_at=now_ms
   WHERE j.kind='workspace-recovery' AND j.resource_id = current_setting('zuse.ws')
     AND j.state='failed' AND j.last_error_code IN (${CODES})
     AND EXISTS (SELECT 1 FROM api_cloud_workspaces w
                  JOIN zuse_rust_recovery_operations o ON o.workspace_id=w.workspace_id AND o.operation_id=j.payload->>'operationId'
                 WHERE w.workspace_id=j.resource_id AND w.state='archived' AND w.desired_state='archived'
                   AND w.request_config->'recoveryArchive'->>'id' = o.operation_id
                   AND o.phase IN ('uploading','verifying'));
  GET DIAGNOSTICS n = ROW_COUNT;
  IF n <> 1 THEN
    RAISE EXCEPTION 'expected exactly one stopped backup job for this workspace, found %', n;
  END IF;
END
\$\$;
COMMIT;
SQL
}

# Poll one backup until it is verified (retiring/retired), stops again, or
# the watch times out. Exit 0 only when verified.
watch_one() {
  local ws="$1" started row phase job code
  started=$(date +%s)
  while :; do
    row="$(read_only -At -F '|' -v ws="$ws" <<SQL
SET search_path=${SCHEMA};
SELECT o.phase, COALESCE(j.state,'-'), COALESCE(j.last_error_code,'-'), w.status_code
FROM zuse_rust_recovery_operations o JOIN api_cloud_workspaces w USING (workspace_id)
LEFT JOIN zuse_rust_jobs j ON j.kind='workspace-recovery' AND j.resource_id=o.workspace_id AND j.payload->>'operationId'=o.operation_id
WHERE o.workspace_id = :'ws' ORDER BY o.created_at DESC LIMIT 1;
SQL
)"
    IFS='|' read -r phase job code status_code <<<"$row"
    echo "$(date -u +%H:%M:%S) $ws phase=$phase job=$job error=$code status=$status_code"
    case "$phase" in
      retiring) echo "VERIFIED: $ws (backup verified; the worker deletes the archived computer next)"; return 0 ;;
      retired) echo "VERIFIED: $ws (backup verified; the archived computer is deleted)"; return 0 ;;
    esac
    if [[ "$job" == failed ]]; then
      echo "STOPPED: $ws with $code. The worker puts the computer back to sleep; check:" >&2
      echo "  docker logs --since 1h $WORKER 2>&1 | grep -E 'Recovery|recovery'" >&2
      return 1
    fi
    if (( $(date +%s) - started > WATCH_TIMEOUT_S )); then
      echo "TIMEOUT watching $ws; it is still running. Re-run '$0 status' later or '$0 pause $ws'." >&2
      return 1
    fi
    sleep 20
  done
}

pause() {
  local filter="TRUE"
  if [[ -n "${1:-}" ]]; then valid_workspace "$1"; filter="j.resource_id = :'ws'"; fi
  sql -v ws="${1:-}" <<SQL
SET search_path=${SCHEMA};
UPDATE zuse_rust_jobs j SET state='failed', last_error_code='operator-paused',
       updated_at=(extract(epoch from clock_timestamp())*1000)::bigint
 WHERE j.kind='workspace-recovery' AND j.state='pending' AND ${filter}
RETURNING j.resource_id, 'paused' AS result;
SELECT j.resource_id, 'still running: wait for its lease to end, then pause again' AS result
  FROM zuse_rust_jobs j WHERE j.kind='workspace-recovery' AND j.state='running' AND ${filter};
SQL
  echo "A computer a stopped backup woke is put back to sleep by the worker or, failing that,"
  echo "by provider reconciliation (archived computers must be asleep). Confirm with:"
  echo "  docker logs --since 30m $WORKER 2>&1 | grep -E 'put back to sleep|Recovery stopped|reconcil'"
}

confirm() { [[ "${1:-}" == --yes ]] || { echo "refusing without --yes (a verified backup deletes the archived computer)" >&2; exit 2; }; }

case "${1:-}" in
  status) status ;;
  preflight) preflight ;;
  plan) plan ;;
  one)
    valid_workspace "${2:-}"; confirm "${3:-}"
    preflight; reset_one "$2"; watch_one "$2" ;;
  all)
    confirm "${2:-}"; preflight
    # Not a process substitution: a failed query must stop the batch, not
    # read as "nothing to do".
    planned="$(plan)" || { echo "could not plan the re-run" >&2; exit 1; }
    queue=()
    [[ -z "$planned" ]] || mapfile -t queue <<<"$planned"
    echo "re-running ${#queue[@]} backups in order: ${queue[*]}"
    for ws in "${queue[@]}"; do
      valid_workspace "$ws"
      reset_one "$ws"
      watch_one "$ws" || { echo "stopping the batch at $ws; later backups were not touched" >&2; exit 1; }
    done ;;
  pause) pause "${2:-}" ;;
  *) sed -n '2,24p' "$0"; exit 2 ;;
esac
