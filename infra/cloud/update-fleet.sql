-- Read-only fleet snapshot. Run with an operator connection, e.g. in psql:
--   SET search_path = zuse_production;
--   \i infra/cloud/update-fleet.sql
-- Defaults: staging in zuse_staging, stable elsewhere, no canaries. PostgreSQL
-- cannot see the API environment. Mirror any overrides BEFORE running:
--   SET zuse.runtime_canary_accounts = 'a,b';  -- ZUSE_CLOUD_RUNTIME_CANARY_ACCOUNTS
--   SET zuse.runtime_channel = 'stable';       -- ZUSE_CLOUD_RUNTIME_CHANNEL
--   SET zuse.harness_channel = 'stable';       -- ZUSE_CLOUD_HARNESS_CHANNEL
--   SET zuse.harness_canary_accounts = 'a,b';  -- ZUSE_CLOUD_HARNESS_CANARY_ACCOUNTS
--   SET zuse.include_archived = 'on';          -- also inspect historical stalls
--
-- Four rows per computer, even with no bindings, offers, registry or base row.
-- Current = committed runtime (not provisional) or last guest CLI report. A
-- NULL CLI SHA with a report means image CLI. NULL version means unknown,
-- e.g. an unregistered base runtime; do not infer success from a missing offer.
-- Target = newest published channel head for this architecture, NOT a promise
-- of admission. Show drift even when the launcher, adapter, reader compatibility,
-- downgrade protection or failure budget prevents an offer. A NULL target means
-- no matching publication or unknown architecture. Compare attempt_sha256 with
-- target_sha256 before attributing a previous error to today's channel head.
-- Timestamps use the session time zone. In-flight age includes time asleep.
WITH settings AS (
    SELECT COALESCE(NULLIF(current_setting('zuse.runtime_channel', true), ''), default_channel) AS runtime_channel,
           COALESCE(NULLIF(current_setting('zuse.harness_channel', true), ''), default_channel) AS harness_channel,
           regexp_split_to_array(trim(current_setting('zuse.harness_canary_accounts', true)), '\s*,\s*') AS canaries,
           regexp_split_to_array(trim(current_setting('zuse.runtime_canary_accounts', true)), '\s*,\s*') AS runtime_canaries
    FROM (SELECT CASE WHEN current_schema() = 'zuse_staging' THEN 'staging' ELSE 'stable' END AS default_channel) d
), computers AS (
    SELECT w.workspace_id, w.account_id, w.provider, w.managed_release_id,
           w.state, w.runtime_state, b.architecture AS base_arch,
           b.runtime_manifest #>> '{manifest,rustHarnessRuntimeCompatibilityVersion}' AS base_launcher_compat,
           w.request_config #>> '{rustVerifiedRuntimeGate,version}' AS installed_launcher_receipt,
           COALESCE(w.request_config->>'rustRuntimeGateStatus', CASE WHEN w.provider NOT IN ('boxd','boat') OR jsonb_typeof(w.request_config->'providerConnectionId') = 'string' THEN 'unsupported' ELSE 'pending' END) AS launcher_state,
           w.request_config->>'rustRuntimeGateError' AS launcher_error,
           w.request_config->>'rustRuntimeGateBootVerified' AS launcher_boot_verified,
           w.request_config->>'rustRuntimeGateNeedsRecreation' AS launcher_needs_recreation,
           w.request_config->>'rustRuntimeGateAttempts' AS launcher_attempts,
           w.request_config->>'rustRuntimeGateRetryAfter' AS launcher_retry_after,
           CASE WHEN w.request_config #>> '{runtimeRelease,provisional}' = 'true'
                THEN w.request_config #>> '{runtimeRelease,sha256}' END AS provisional_sha,
           COALESCE(CASE WHEN w.request_config #>> '{runtimeRelease,provisional}' = 'true'
                         THEN w.request_config #>> '{runtimeRelease,previousSha256}'
                         ELSE w.request_config #>> '{runtimeRelease,sha256}' END,
                    w.request_config #>> '{initialRuntimeBootstrap,runtimeSha256}',
                    b.runtime_manifest #>> '{manifest,commandAdmission,runtimeSha256}') AS runtime_sha
    FROM api_cloud_workspaces w
    LEFT JOIN cloud_managed_bases b ON b.provider = w.provider AND b.release_id = w.managed_release_id
    WHERE w.state <> 'deleted'
      AND (w.state <> 'archived' OR current_setting('zuse.include_archived', true) = 'on')
), fleet AS (
    SELECT c.*, COALESCE(r.architecture, c.base_arch) AS architecture, part.component,
           CASE WHEN part.component = 'runtime' AND s.runtime_channel='stable' AND c.account_id=ANY(s.runtime_canaries) THEN 'canary'
                WHEN part.component = 'runtime' THEN s.runtime_channel
                WHEN s.harness_channel = 'stable' AND c.account_id = ANY(s.canaries) THEN 'canary'
                ELSE s.harness_channel END AS channel,
           CASE WHEN part.component = 'runtime' THEN r.version ELSE h.version END AS current_version,
           CASE WHEN part.component = 'runtime' THEN c.runtime_sha ELSE h.sha256 END AS current_sha256,
           h.state_format, h.reported_at
    FROM computers c CROSS JOIN settings s
    CROSS JOIN (VALUES ('runtime'), ('codex'), ('claude'), ('grok')) part(component)
    LEFT JOIN zuse_rust_runtime_releases r ON r.sha256 = c.runtime_sha
    LEFT JOIN zuse_rust_harness_bindings h ON h.workspace_id = c.workspace_id AND h.agent = part.component
), releases AS (
    SELECT 'runtime' AS component, architecture, version, sha256, state, created_at, NULL::jsonb AS reads_state_formats
    FROM zuse_rust_runtime_releases
    UNION ALL
    SELECT agent, architecture, version, sha256, state, created_at, reads_state_formats
    FROM zuse_rust_harness_bundles
), heads AS (
    -- Match runtime_releases::Version: numeric core, final above prerelease,
    -- lexical prerelease, ignore +build, then break ties by registration time.
    SELECT DISTINCT ON (component, architecture, channel)
           component, architecture, channel, version, sha256, state, reads_state_formats
    FROM releases
    CROSS JOIN (VALUES ('stable'), ('canary'), ('staging')) channels(channel)
    CROSS JOIN LATERAL regexp_matches(split_part(version, '+', 1),
        '^([0-9]+)\.([0-9]+)\.([0-9]+)(?:-([A-Za-z0-9.-]+))?$') AS parsed(v)
    WHERE state = 'stable' OR (state = 'canary' AND channel IN ('canary','staging'))
       OR (state = 'staging' AND channel = 'staging')
    ORDER BY component, architecture, channel, v[1]::numeric DESC, v[2]::numeric DESC,
             v[3]::numeric DESC, v[4] COLLATE "C" DESC NULLS FIRST, created_at DESC, sha256
), attempts AS (
    SELECT workspace_id, 'runtime' AS component, update_id, target_sha256, state, error_code, created_at, offered_at, attested_at
    FROM zuse_rust_runtime_updates
    UNION ALL
    SELECT workspace_id, agent, update_id, target_sha256, state, error_code, created_at, offered_at, attested_at
    FROM zuse_rust_harness_updates
), failures AS (
    SELECT workspace_id, 'runtime' AS component, sha256, failures, error_code, updated_at
    FROM zuse_rust_runtime_update_failures
    UNION ALL
    SELECT f.workspace_id, b.agent, f.sha256, f.failures, f.error_code, f.updated_at
    FROM zuse_rust_harness_update_failures f JOIN zuse_rust_harness_bundles b USING (sha256)
)
SELECT f.workspace_id, f.account_id, f.provider, f.state, f.runtime_state, f.managed_release_id,
       f.architecture, f.base_launcher_compat, f.installed_launcher_receipt, f.launcher_state, f.launcher_error, f.launcher_boot_verified, f.launcher_needs_recreation, f.launcher_attempts, f.launcher_retry_after, f.component, f.channel,
       f.current_version, t.version AS target_version, t.state AS target_publication,
       f.current_sha256, t.sha256 AS target_sha256,
       CASE WHEN f.component = 'runtime' THEN f.provisional_sha END AS provisional_sha256,
       to_timestamp(f.reported_at / 1000.0) AS cli_reported_at, f.state_format,
       t.reads_state_formats ? f.state_format AS target_reads_current_state,
       a.state AS attempt_state, a.target_sha256 AS attempt_sha256,
       history.update_id AS attempt_id, history.bytes_downloaded, history.phase AS progress_phase,
       to_timestamp(history.progress_at/1000.0) AS last_progress_at, to_timestamp(history.deadline_at/1000.0) AS attempt_deadline_at,
       -- Upserts reuse created_at across offers; only pending has no offer yet.
       CASE WHEN a.state = 'pending' THEN to_timestamp(a.created_at / 1000.0) END AS pending_since,
       to_timestamp(a.offered_at / 1000.0) AS offered_at,
       to_timestamp(a.attested_at / 1000.0) AS attested_at,
       CASE WHEN a.state IN ('pending','downloading','offered')
            THEN statement_timestamp() - to_timestamp(COALESCE(a.offered_at, a.created_at) / 1000.0) END AS in_flight_age,
       a.error_code AS attempt_error, COALESCE(e.failures, 0) AS target_failures,
       e.error_code AS target_last_error, to_timestamp(e.updated_at / 1000.0) AS target_last_failure_at
FROM fleet f
LEFT JOIN heads t USING (component, architecture, channel)
LEFT JOIN attempts a ON a.workspace_id = f.workspace_id AND a.component = f.component
LEFT JOIN zuse_rust_update_attempts history ON history.workspace_id=f.workspace_id AND history.component=f.component AND history.update_id=a.update_id
LEFT JOIN failures e ON e.workspace_id = f.workspace_id AND e.component = f.component AND e.sha256 = t.sha256
ORDER BY f.workspace_id, f.component;
