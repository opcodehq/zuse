-- Attribute running time to the verified membership that sent the turn.
ALTER TABLE zuse_rust_task_command_execution
    ADD COLUMN IF NOT EXISTS usage_started_at bigint,
    ADD COLUMN IF NOT EXISTS usage_membership_id text;
CREATE INDEX IF NOT EXISTS zuse_rust_task_sender_usage
    ON zuse_rust_task_command_execution(workspace_id, usage_started_at)
    WHERE usage_started_at IS NOT NULL;

DO $grants$
DECLARE app_role text := 'zuse_cloud_' || split_part(current_schema(), '_', 2);
BEGIN
    IF current_schema() IN ('zuse_staging', 'zuse_production')
       AND EXISTS (SELECT FROM pg_roles WHERE rolname = app_role) THEN
        EXECUTE format(
            'GRANT SELECT (usage_started_at, usage_membership_id), UPDATE (usage_started_at, usage_membership_id) ON zuse_rust_task_command_execution TO %I',
            app_role);
    END IF;
END $grants$;
