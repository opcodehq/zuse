-- What a conversation runs with has one owner: its session row
-- (internal-docs/foundation/one-message-pipeline.md 4.7). The settings stay in
-- the sealed metadata; these say which change of them is the newest.
ALTER TABLE zuse_rust_task_command_sessions
    -- From the computer's mailbox revision, so one number orders every change
    -- on a computer. 0: never changed since this column exists.
    ADD COLUMN IF NOT EXISTS settings_revision bigint NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS settings_actor_id text,
    ADD COLUMN IF NOT EXISTS settings_updated_at bigint;
-- No index: a computer has few conversations, and the primary key starts with
-- its id.

-- Where the computer's records stood when this message last changed: the same
-- mailbox counter, so a read can ask for what changed since a revision. The
-- database stamps it, so a server from before this column stamps it too. The
-- mailbox row stays locked until the change commits: revisions of one
-- computer become visible in their order, and a reader that saw revision n
-- has seen every change up to n. 0: not changed since this column exists.
ALTER TABLE zuse_rust_task_command_queue
    ADD COLUMN IF NOT EXISTS record_revision bigint NOT NULL DEFAULT 0;

CREATE OR REPLACE FUNCTION zuse_rust_message_record_stamp() RETURNS trigger LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
BEGIN
 UPDATE zuse_rust_mailboxes SET revision=revision+1 WHERE workspace_id=NEW.workspace_id
  RETURNING revision INTO NEW.record_revision;
 IF NOT FOUND THEN
  -- A computer creates its mailbox with its first message, in the statement
  -- that adds this row after it; only a row added by hand gets here.
  INSERT INTO zuse_rust_mailboxes(workspace_id,revision) VALUES(NEW.workspace_id,1)
  ON CONFLICT(workspace_id) DO UPDATE SET revision=zuse_rust_mailboxes.revision+1
  RETURNING revision INTO NEW.record_revision;
 END IF;
 RETURN NEW;
END $$;
DROP TRIGGER IF EXISTS zuse_rust_message_record_stamp ON zuse_rust_task_command_queue;
CREATE TRIGGER zuse_rust_message_record_stamp BEFORE INSERT OR UPDATE ON zuse_rust_task_command_queue
    FOR EACH ROW EXECUTE FUNCTION zuse_rust_message_record_stamp();

-- What a record shows of its latest attempt changed: the message changed.
CREATE OR REPLACE FUNCTION zuse_rust_message_attempt_stamp() RETURNS trigger LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
BEGIN
 UPDATE zuse_rust_task_command_queue SET record_revision=record_revision
  WHERE workspace_id=NEW.workspace_id AND claimed_command_id=NEW.command_id;
 RETURN NULL;
END $$;
DROP TRIGGER IF EXISTS zuse_rust_message_attempt_stamp ON zuse_rust_task_command_execution;
CREATE TRIGGER zuse_rust_message_attempt_stamp AFTER UPDATE ON zuse_rust_task_command_execution
    FOR EACH ROW WHEN (
        OLD.state IS DISTINCT FROM NEW.state
        OR OLD.delivered_at IS DISTINCT FROM NEW.delivered_at
        OR OLD.started_at IS DISTINCT FROM NEW.started_at
        OR OLD.finished_at IS DISTINCT FROM NEW.finished_at
        OR OLD.notice_open IS DISTINCT FROM NEW.notice_open
        OR OLD.error_code IS DISTINCT FROM NEW.error_code
        OR OLD.turn_id IS DISTINCT FROM NEW.turn_id
    ) EXECUTE FUNCTION zuse_rust_message_attempt_stamp();
-- The attempt's message by its command, for the stamp above. Built under a
-- lock that blocks writes to the table: when it is large, create it by hand
-- first without that lock, and this statement finds it there.
CREATE INDEX IF NOT EXISTS zuse_rust_task_command_queue_attempt
    ON zuse_rust_task_command_queue(workspace_id,claimed_command_id) WHERE claimed_command_id IS NOT NULL;
-- No index for a read since a revision: the primary key narrows it to one
-- conversation's messages.

-- A stamp alone is nothing the queue shows: no queue event for it. (This
-- replaces the trigger 0116 creates; the stamp runs inside another trigger.)
DROP TRIGGER IF EXISTS zuse_rust_task_command_queue_event ON zuse_rust_task_command_queue;
CREATE TRIGGER zuse_rust_task_command_queue_event AFTER UPDATE ON zuse_rust_task_command_queue
    FOR EACH ROW WHEN (pg_trigger_depth() = 0) EXECUTE FUNCTION zuse_rust_task_command_event();

DO $grants$
DECLARE app_role text := 'zuse_cloud_' || split_part(current_schema(), '_', 2);
BEGIN
    IF current_schema() IN ('zuse_staging', 'zuse_production')
       AND EXISTS (SELECT FROM pg_roles WHERE rolname = app_role) THEN
        EXECUTE format(
            'GRANT SELECT (settings_revision, settings_actor_id, settings_updated_at), INSERT (settings_revision, settings_actor_id, settings_updated_at), UPDATE (settings_revision, settings_actor_id, settings_updated_at) ON zuse_rust_task_command_sessions TO %I',
            app_role);
        EXECUTE format(
            'GRANT SELECT (record_revision), INSERT (record_revision), UPDATE (record_revision) ON zuse_rust_task_command_queue TO %I',
            app_role);
    END IF;
END $grants$;
