-- What a conversation runs with has one owner: its session row
-- (internal-docs/foundation/one-message-pipeline.md 4.7). The settings stay in
-- the sealed metadata; these say which change of them is the newest.
ALTER TABLE zuse_rust_task_command_sessions
    -- From the computer's mailbox revision, so one number orders every change
    -- on a computer. 0: never changed since this column exists.
    ADD COLUMN IF NOT EXISTS settings_revision bigint NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS settings_actor_id text,
    ADD COLUMN IF NOT EXISTS settings_updated_at bigint;
CREATE INDEX IF NOT EXISTS zuse_rust_task_command_sessions_settings
    ON zuse_rust_task_command_sessions(workspace_id, settings_revision);

DO $grants$
DECLARE app_role text := 'zuse_cloud_' || split_part(current_schema(), '_', 2);
BEGIN
    IF current_schema() IN ('zuse_staging', 'zuse_production')
       AND EXISTS (SELECT FROM pg_roles WHERE rolname = app_role) THEN
        EXECUTE format(
            'GRANT SELECT (settings_revision, settings_actor_id, settings_updated_at), INSERT (settings_revision, settings_actor_id, settings_updated_at), UPDATE (settings_revision, settings_actor_id, settings_updated_at) ON zuse_rust_task_command_sessions TO %I',
            app_role);
    END IF;
END $grants$;
