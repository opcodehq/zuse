-- The timeline of each message: one row per event of its life (accepted,
-- held, wake asked, delivered, claimed, started, finished, ...), written by
-- the server at its own transitions and from what the computer and the apps
-- report. Read by `scripts/trace.py` and the operator read; it is how a
-- failed message is found from the reference on a person's screen.
-- (internal-docs/reliability/untraceable-failures.md)
--
-- Ids, codes, counts and times only. Never message text, file names, URLs
-- or tokens: `detail` holds numbers, flags and id-shaped words, checked by
-- the writer (crates/message-trace/src/store.rs).
--
-- Append-only, and nothing reads it to decide anything: a failed insert must
-- never fail a message, and dropping the table loses history, not messages.
-- `event`, `source` and `code` are free text on purpose, so an older server
-- keeps working when a newer one adds an event.
--
-- No foreign keys: adding one, also NOT VALID, waits for and then holds up
-- every writer of the referenced table. Rows are removed by age (30 days),
-- in batches, by the worker.
CREATE TABLE IF NOT EXISTS zuse_rust_message_events (
 id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
 workspace_id text NOT NULL CHECK (length(workspace_id) BETWEEN 1 AND 512),
 session_id text NOT NULL CHECK (length(session_id) BETWEEN 1 AND 512),
 message_id text NOT NULL CHECK (length(message_id) BETWEEN 1 AND 512),
 -- The 8 characters a person sees: `Reference: 7KQ2M9XA`.
 ref text NOT NULL CHECK (length(ref) = 8),
 at bigint NOT NULL,
 source text NOT NULL CHECK (length(source) BETWEEN 1 AND 32),
 event text NOT NULL CHECK (length(event) BETWEEN 1 AND 64),
 code text CHECK (length(code) BETWEEN 1 AND 64),
 attempt integer,
 command_id text CHECK (length(command_id) <= 512),
 duration_ms bigint,
 detail jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (pg_column_size(detail) <= 2048)
);
CREATE INDEX IF NOT EXISTS zuse_rust_message_events_message ON zuse_rust_message_events (workspace_id, message_id, id);
CREATE INDEX IF NOT EXISTS zuse_rust_message_events_ref ON zuse_rust_message_events (ref, id);
CREATE INDEX IF NOT EXISTS zuse_rust_message_events_at ON zuse_rust_message_events (at);
DO $grants$
DECLARE app_role text := CASE current_schema() WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
BEGIN
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON zuse_rust_message_events TO %I',app_role);
 END IF;
END $grants$;
