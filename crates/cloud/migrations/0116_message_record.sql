-- One record per message (internal-docs/foundation/one-message-pipeline.md).
-- The queue row is the message; its execution row is the latest attempt.
-- What a message is doing is derived from these facts, never stored twice.
ALTER TABLE zuse_rust_task_command_queue
    -- Why it waits, as a code from runtime/messages/held.rs.
    ADD COLUMN IF NOT EXISTS held_reason text,
    -- Who sent it: app, chat, thread, pull-request, launch.
    ADD COLUMN IF NOT EXISTS origin text,
    -- From 1. No CHECK: it would read the whole table under this statement's
    -- exclusive lock, for a number only runtime/messages/transitions.rs writes.
    ADD COLUMN IF NOT EXISTS attempt integer NOT NULL DEFAULT 1,
    -- Why the attempt before this one ended, when this one is a retry.
    ADD COLUMN IF NOT EXISTS retry_cause text,
    -- The settings the message named were not adopted, and why: a refusal's
    -- reason word. The conversation kept its own.
    ADD COLUMN IF NOT EXISTS settings_kept text,
    -- Wakes of its computer started or tried for it, at most three, and when
    -- the next may be asked for (runtime/messages/wake.rs). Constant defaults:
    -- no rewrite of the table.
    ADD COLUMN IF NOT EXISTS wake_attempts integer NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS wake_next_at bigint,
    ADD COLUMN IF NOT EXISTS cancelled_at bigint;
ALTER TABLE zuse_rust_task_command_execution
    ADD COLUMN IF NOT EXISTS delivered_at bigint,
    ADD COLUMN IF NOT EXISTS started_at bigint,
    ADD COLUMN IF NOT EXISTS finished_at bigint,
    -- Whether the attempt has done anything (a tool call, any output), as its
    -- computer last reported. NULL: a computer that does not say, read as yes.
    ADD COLUMN IF NOT EXISTS acted boolean,
    -- Interrupted, and nobody has retried or dismissed it yet.
    ADD COLUMN IF NOT EXISTS notice_open boolean NOT NULL DEFAULT false;

-- A message sent at once never waited in the queue: no queue event for it.
DROP TRIGGER IF EXISTS zuse_rust_task_command_queue_event ON zuse_rust_task_command_queue;
CREATE TRIGGER zuse_rust_task_command_queue_event AFTER UPDATE ON zuse_rust_task_command_queue
    FOR EACH ROW EXECUTE FUNCTION zuse_rust_task_command_event();
DROP TRIGGER IF EXISTS zuse_rust_task_command_queue_added ON zuse_rust_task_command_queue;
CREATE TRIGGER zuse_rust_task_command_queue_added AFTER INSERT ON zuse_rust_task_command_queue
    FOR EACH ROW WHEN (NEW.state <> 'claimed') EXECUTE FUNCTION zuse_rust_task_command_event();
-- Delivery alone changes nothing an app shows today.
DROP TRIGGER IF EXISTS zuse_rust_task_command_execution_event ON zuse_rust_task_command_execution;
CREATE TRIGGER zuse_rust_task_command_execution_event AFTER UPDATE ON zuse_rust_task_command_execution
    FOR EACH ROW WHEN (OLD.delivered_at IS NOT DISTINCT FROM NEW.delivered_at) EXECUTE FUNCTION zuse_rust_task_command_event();
DROP TRIGGER IF EXISTS zuse_rust_task_command_execution_added ON zuse_rust_task_command_execution;
CREATE TRIGGER zuse_rust_task_command_execution_added AFTER INSERT ON zuse_rust_task_command_execution
    FOR EACH ROW EXECUTE FUNCTION zuse_rust_task_command_event();

DO $grants$
DECLARE app_role text := 'zuse_cloud_' || split_part(current_schema(), '_', 2);
BEGIN
    IF current_schema() IN ('zuse_staging', 'zuse_production')
       AND EXISTS (SELECT FROM pg_roles WHERE rolname = app_role) THEN
        EXECUTE format(
            'GRANT SELECT (held_reason, origin, attempt, retry_cause, settings_kept, wake_attempts, wake_next_at, cancelled_at), INSERT (held_reason, origin, attempt, retry_cause, settings_kept, wake_attempts, wake_next_at, cancelled_at), UPDATE (held_reason, origin, attempt, retry_cause, settings_kept, wake_attempts, wake_next_at, cancelled_at) ON zuse_rust_task_command_queue TO %I',
            app_role);
        EXECUTE format(
            'GRANT SELECT (delivered_at, started_at, finished_at, acted, notice_open), INSERT (delivered_at, started_at, finished_at, acted, notice_open), UPDATE (delivered_at, started_at, finished_at, acted, notice_open) ON zuse_rust_task_command_execution TO %I',
            app_role);
    END IF;
END $grants$;
