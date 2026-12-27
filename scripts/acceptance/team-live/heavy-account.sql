-- What a year of use leaves on the account of chat :'chat': 200 archived chats
-- made like real ones (30 KB of settings each: the digests of their backup's
-- pieces, how their last start went, a list of models), and the usage records
-- of 5,000 model requests in this chat. Nothing runs or changes afterwards.
BEGIN;
INSERT INTO api_cloud_workspaces
SELECT (jsonb_populate_record(w, jsonb_build_object(
    'workspace_id', 'workspace_heavy_' || n, 'chat_id', 'chat_heavy_' || n,
    'initial_session_id', 'session_heavy_' || n, 'idempotency_key', 'heavy-' || n,
    'branch', 'heavy/' || n, 'provider_sandbox_id', NULL,
    'runtime_boot_token_hash', NULL, 'runtime_credential_hash', NULL, 'runtime_state', 'offline',
    'state', 'archived', 'desired_state', 'archived', 'status_code', 'archived',
    'archive_requested_at', w.created_at, 'archive_delete_at', NULL, 'machine_delete_due_at', NULL,
    'lease_owner', NULL, 'lease_expires_at', NULL, 'running_since', NULL,
    'created_at', w.created_at - n * 3600000::bigint, 'updated_at', w.updated_at - n * 3600000::bigint,
    'last_activity_at', w.last_activity_at - n * 3600000::bigint,
    'request_config', w.request_config || jsonb_build_object(
        'startupTimings', jsonb_build_object('note', left(digests.text, 2500)),
        'managedInferenceCatalog', jsonb_build_object('models', '[]'::jsonb, 'note', left(digests.text, 9000)),
        'recoveryArchive', jsonb_build_object(
            'version', 1, 'id', 'heavy-' || n, 'sourceSandboxId', 'heavy', 'phase', 'retired',
            'archivedAtMs', w.created_at, 'expiresAtMs', w.created_at + 31536000000::bigint,
            'verifiedChunks', jsonb_array_length(digests.list),
            'manifest', jsonb_build_object(
                'version', 1, 'operationId', 'heavy-' || n, 'workspaceId', 'workspace_heavy_' || n,
                'chatId', 'chat_heavy_' || n, 'sessionId', 'session_heavy_' || n,
                'chunks', digests.list, 'archiveSha256', digests.list->0)))))).*
FROM api_cloud_workspaces w, generate_series(1, 200) n,
    LATERAL (SELECT string_agg(d, '') AS text, jsonb_agg(d) AS list
             FROM (SELECT md5(n || '-' || i) || md5(i || '-' || n) AS d FROM generate_series(1, 260) i) one) digests
WHERE w.workspace_id = :'chat'
ON CONFLICT DO NOTHING;
INSERT INTO zuse_cloud_agent_usage_sessions(workspace_id, session_id, partial, updated_at)
SELECT workspace_id, initial_session_id, false, updated_at FROM api_cloud_workspaces
WHERE workspace_id = :'chat'
ON CONFLICT DO NOTHING;
INSERT INTO zuse_cloud_agent_usage_records(workspace_id, session_id, record_id, started_at, ended_at, record)
SELECT workspace_id, initial_session_id, 'heavy-' || n, at, at + 9000, jsonb_build_object(
    'recordId', 'heavy-' || n, 'providerId', 'claude', 'model', 'claude-opus-5-5',
    'startedAt', to_timestamp(at / 1000.0), 'endedAt', to_timestamp((at + 9000) / 1000.0),
    'tokens', jsonb_build_object('inputTokens', 900, 'outputTokens', 400, 'cacheReadTokens', 80000,
                                 'cacheCreationTokens', 1200, 'reasoningTokens', 0),
    'costUsd', 0.02, 'costStatus', 'complete', 'partial', false)
FROM (SELECT workspace_id, initial_session_id, n, created_at - n * 60000::bigint AS at
      FROM api_cloud_workspaces, generate_series(1, 5000) n WHERE workspace_id = :'chat') r
ON CONFLICT DO NOTHING;
COMMIT;
SELECT json_build_object(
    'chats', (SELECT count(*) FROM api_cloud_workspaces WHERE workspace_id LIKE 'workspace_heavy_%'),
    'bytes', (SELECT sum(octet_length(request_config::text)) FROM api_cloud_workspaces WHERE workspace_id LIKE 'workspace_heavy_%'),
    'requests', (SELECT count(*) FROM zuse_cloud_agent_usage_records WHERE workspace_id = :'chat'));
