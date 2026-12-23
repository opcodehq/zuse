-- Everything the older code knows about one computer, in one statement.
SELECT to_jsonb(w) AS workspace,
 (SELECT to_jsonb(o) FROM zuse_rust_lifecycle_operations o
   WHERE o.operation_id=w.request_config#>>'{rustLifecycleOperation,id}' AND o.workspace_id=w.workspace_id) AS operation,
 (SELECT COALESCE(jsonb_agg(jsonb_build_object('kind',j.kind,'state',j.state,'attempts',j.attempts,'error',j.last_error_code,'updatedAt',j.updated_at,'createdAt',j.created_at) ORDER BY j.created_at),'[]')
   FROM zuse_rust_jobs j WHERE j.resource_id=w.workspace_id AND j.state IN ('pending','running')) AS jobs,
 (SELECT jsonb_build_object(
    -- Heartbeats and refusals rewrite a row that is not finished: how long it
    -- goes on counts from when it began.
    'lastAt',max(CASE WHEN x.state IN ('queued','starting','running') THEN x.created_at ELSE x.updated_at END),
    'workingFrom',max(COALESCE(x.usage_started_at,x.created_at)) FILTER (WHERE x.state IN ('starting','running')),
    'workingAt',max(x.updated_at) FILTER (WHERE x.state IN ('starting','running')),
    'queuedAt',min(x.created_at) FILTER (WHERE x.state='queued'),
    'askedAt',max(x.created_at) FILTER (WHERE x.state='queued'))
   FROM zuse_rust_task_command_execution x WHERE x.workspace_id=w.workspace_id) AS commands,
 (SELECT i.created_at FROM api_cloud_workspace_launch_intents i WHERE i.workspace_id=w.workspace_id) AS launch_at,
 (SELECT u.target_sha256 FROM zuse_rust_runtime_updates u JOIN zuse_rust_update_swaps s USING (workspace_id)
   WHERE u.workspace_id=w.workspace_id AND s.expires_at>$2) AS swapping
FROM api_cloud_workspaces w WHERE w.workspace_id=$1
