-- How a waiting message was sent: to join the running turn, or to run after
-- it. A message that is to join waits only until the turn can be joined, and
-- the ones behind it wait with it (runtime/messages/promote.rs). A server from
-- before this column writes and reads the table as it did: its messages run
-- after the turn. No table rewrite: the default is a constant.
ALTER TABLE zuse_rust_task_command_queue
    ADD COLUMN IF NOT EXISTS joins_turn boolean NOT NULL DEFAULT false;

DO $grants$
DECLARE app_role text := 'zuse_cloud_' || split_part(current_schema(), '_', 2);
BEGIN
    IF current_schema() IN ('zuse_staging', 'zuse_production')
       AND EXISTS (SELECT FROM pg_roles WHERE rolname = app_role) THEN
        EXECUTE format(
            'GRANT SELECT (joins_turn), INSERT (joins_turn), UPDATE (joins_turn) ON zuse_rust_task_command_queue TO %I',
            app_role);
    END IF;
END $grants$;
