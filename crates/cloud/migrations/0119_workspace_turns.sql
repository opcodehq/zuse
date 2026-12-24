-- What a chat list says about each computer's conversations: whether a turn
-- runs or waits for an answer, and when a message was last accepted or ended.
-- It is read from the messages; nothing is stored for it. These indexes make
-- that a few rows for each computer, however long its conversations are.
-- Built under a lock that blocks writes to the table, like the one of 0117.
CREATE INDEX IF NOT EXISTS zuse_rust_task_command_execution_live
    ON zuse_rust_task_command_execution(workspace_id,state)
    WHERE message_id IS NOT NULL AND state IN ('running','waiting-input');
CREATE INDEX IF NOT EXISTS zuse_rust_task_command_execution_ended
    ON zuse_rust_task_command_execution(workspace_id,finished_at)
    WHERE message_id IS NOT NULL AND finished_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS zuse_rust_task_command_queue_accepted
    ON zuse_rust_task_command_queue(workspace_id,created_at);

-- The list changed: the event a change of the computer itself sends, at most
-- once for a transaction. A turn sends it when it starts, when it begins or
-- ends waiting for a person, and when it ends; never for its progress.
CREATE OR REPLACE FUNCTION zuse_rust_workspace_turn_event() RETURNS trigger
LANGUAGE plpgsql SET search_path FROM CURRENT AS $body$
BEGIN
    INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at)
    SELECT w.account_id,'workspace',w.workspace_id,w.workspace_id,
        jsonb_build_object('revision',to_jsonb(w)->'revision','deleted',false),
        (extract(epoch FROM clock_timestamp())*1000)::bigint
    FROM api_cloud_workspaces w
    WHERE w.workspace_id=NEW.workspace_id AND NOT EXISTS(
        SELECT 1 FROM zuse_rust_account_event_outbox o
        WHERE o.owner_id=w.account_id AND o.kind='workspace' AND o.workspace_id=w.workspace_id
          AND o.xmin::text=(txid_current()%4294967296)::text);
    RETURN NULL;
END $body$;
DROP TRIGGER IF EXISTS zuse_rust_workspace_message_accepted ON zuse_rust_task_command_queue;
CREATE TRIGGER zuse_rust_workspace_message_accepted AFTER INSERT ON zuse_rust_task_command_queue
    FOR EACH ROW WHEN (NEW.state<>'deleted') EXECUTE FUNCTION zuse_rust_workspace_turn_event();
DROP TRIGGER IF EXISTS zuse_rust_workspace_turn_changed ON zuse_rust_task_command_execution;
CREATE TRIGGER zuse_rust_workspace_turn_changed AFTER UPDATE OF state ON zuse_rust_task_command_execution
    FOR EACH ROW WHEN (
        NEW.message_id IS NOT NULL AND NEW.state IS DISTINCT FROM OLD.state
        AND (NEW.state IN ('running','waiting-input') OR NEW.finished_at IS DISTINCT FROM OLD.finished_at)
    ) EXECUTE FUNCTION zuse_rust_workspace_turn_event();
