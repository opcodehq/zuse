-- Running chats on phones that are not in use (crates/cloud/src/phone_progress).
--
-- A computer reports its chats, words sealed for each phone; the state of
-- cloud chats is read from their turns. Whatever changes a person's picture
-- adds a wake, and the worker pushes the new picture to that person's phones.
CREATE TABLE IF NOT EXISTS zuse_rust_progress_phones (
    account_id text NOT NULL CHECK(account_id <> '' AND account_id NOT LIKE 'organization:%'),
    phone_id text NOT NULL CHECK(length(phone_id) BETWEEN 1 AND 200),
    -- How to reach it (zuse_protocol::phone_progress::Phone).
    phone jsonb NOT NULL CHECK(octet_length(phone::text) <= 16384),
    push_token text NOT NULL UNIQUE,
    -- What it shows since the last push.
    shown jsonb NOT NULL DEFAULT '{}',
    -- When it is next looked at; NULL while there is nothing to say.
    due_at bigint,
    attempts integer NOT NULL DEFAULT 0,
    updated_at bigint NOT NULL,
    PRIMARY KEY(account_id, phone_id)
);
CREATE INDEX IF NOT EXISTS zuse_rust_progress_phones_due ON zuse_rust_progress_phones(due_at) WHERE due_at IS NOT NULL;

CREATE TABLE IF NOT EXISTS zuse_rust_progress_reports (
    account_id text NOT NULL CHECK(account_id <> '' AND account_id NOT LIKE 'organization:%'),
    computer_id text NOT NULL CHECK(length(computer_id) BETWEEN 1 AND 200),
    chats jsonb NOT NULL CHECK(octet_length(chats::text) <= 262144),
    reported_at bigint NOT NULL,
    PRIMARY KEY(account_id, computer_id)
);

-- How far the latest run of a cloud chat has come, as its computer reported it
-- (zuse_protocol::phone_progress::NamedRun, sealed). Kept for a day.
CREATE TABLE IF NOT EXISTS zuse_rust_progress_runs (
    workspace_id text NOT NULL REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE,
    session_id text NOT NULL,
    run_ciphertext text NOT NULL CHECK(length(run_ciphertext) <= 16384),
    reported_at bigint NOT NULL,
    PRIMARY KEY(workspace_id, session_id)
);
CREATE INDEX IF NOT EXISTS zuse_rust_progress_runs_reported ON zuse_rust_progress_runs(reported_at);

-- Added by a turn's own transaction, so only ever inserted there: a turn
-- never waits for a push.
CREATE TABLE IF NOT EXISTS zuse_rust_progress_wakes (
    wake_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account_id text NOT NULL
);
DROP TRIGGER IF EXISTS zuse_cloud_progress_wakes_wake ON zuse_rust_progress_wakes;
CREATE TRIGGER zuse_cloud_progress_wakes_wake
AFTER INSERT ON zuse_rust_progress_wakes
FOR EACH ROW EXECUTE FUNCTION zuse_cloud_notify_work('phone_progress');

-- A cloud chat belongs to the person who started its computer.
CREATE OR REPLACE FUNCTION zuse_rust_progress_turn() RETURNS trigger
LANGUAGE plpgsql SET search_path FROM CURRENT AS $body$
BEGIN
    INSERT INTO zuse_rust_progress_wakes(account_id)
    SELECT w.request_config->>'rustActorId' FROM api_cloud_workspaces w
    WHERE w.workspace_id = NEW.workspace_id
      AND EXISTS(SELECT 1 FROM zuse_rust_progress_phones p
                 WHERE p.account_id = w.request_config->>'rustActorId');
    RETURN NULL;
END $body$;
DROP TRIGGER IF EXISTS zuse_rust_progress_turn_changed ON zuse_rust_task_command_execution;
CREATE TRIGGER zuse_rust_progress_turn_changed
AFTER UPDATE OF state ON zuse_rust_task_command_execution
FOR EACH ROW WHEN (
    NEW.message_id IS NOT NULL AND NEW.state IS DISTINCT FROM OLD.state
    AND (NEW.state IN ('running', 'waiting-input') OR OLD.state IN ('running', 'waiting-input'))
) EXECUTE FUNCTION zuse_rust_progress_turn();

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
    app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
    IF app_role IS NULL OR NOT EXISTS(SELECT 1 FROM pg_roles WHERE rolname = app_role) THEN RETURN; END IF;
    EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_progress_phones TO %I', schema_name, app_role);
    EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_progress_reports TO %I', schema_name, app_role);
    EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_progress_runs TO %I', schema_name, app_role);
    EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_progress_wakes TO %I', schema_name, app_role);
END $grants$;

CREATE INDEX IF NOT EXISTS zuse_rust_cloud_workspaces_starter
    ON api_cloud_workspaces((request_config->>'rustActorId'))
    WHERE desired_state IN ('ready', 'paused');
