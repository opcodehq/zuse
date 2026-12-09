-- Archived computers are retired one day after the archive request, not
-- seven (zuse_protocol::cloud::ARCHIVE_RETENTION_MS). A sleeping computer
-- still costs the provider while it is retained; the chat, transcript and
-- project stay, and opening the chat again restores a fresh computer from
-- its backup.
--
-- Same trigger as 0051 with the cap moved to one day, so writers on the
-- previous release during a rolling deploy cannot push deletion later.
CREATE OR REPLACE FUNCTION zuse_cloud_archive_machine_due() RETURNS trigger
LANGUAGE plpgsql AS $body$
DECLARE deadline bigint;
BEGIN
    -- LEAST ignores NULL: without a request time the stored deadline stands.
    deadline := CASE WHEN NEW.archive_delete_at IS NULL THEN NULL
                     ELSE LEAST(NEW.archive_delete_at, NEW.archive_requested_at + 86400000) END;
    IF TG_OP = 'INSERT' THEN
        NEW.machine_delete_due_at := COALESCE(NEW.machine_delete_due_at, deadline);
    ELSIF NEW.archive_delete_at IS DISTINCT FROM OLD.archive_delete_at
       OR NEW.archive_requested_at IS DISTINCT FROM OLD.archive_requested_at THEN
        NEW.machine_delete_due_at := deadline;
    END IF;
    RETURN NEW;
END $body$;

-- Computers already archived: bring their due time within one day of the
-- archive request. Moving a due time earlier wakes the worker (0050's
-- zuse_cloud_archive_machine_due_wake trigger).
UPDATE api_cloud_workspaces
   SET machine_delete_due_at = LEAST(COALESCE(machine_delete_due_at, archive_delete_at), archive_requested_at + 86400000)
 WHERE desired_state = 'archived' AND state IN ('archived', 'archiving')
   AND provider_sandbox_id IS NOT NULL AND archive_requested_at IS NOT NULL
   AND (machine_delete_due_at IS NULL
        OR machine_delete_due_at > archive_requested_at + 86400000);
