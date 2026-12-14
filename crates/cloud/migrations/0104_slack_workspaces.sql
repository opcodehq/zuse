-- Preserve legacy api_slack_* installations and automation delivery.
-- Existing installations reconnect; encrypted legacy rows are not imported.
-- Explicitly opt-in Rust Slack ownership. Does not adopt existing installations.
CREATE TABLE IF NOT EXISTS zuse_rust_slack_installs (
    team_id text PRIMARY KEY,
    team_name text NOT NULL,
    bot_user_id text NOT NULL,
    credentials text NOT NULL,
    generation text NOT NULL
);
CREATE TABLE IF NOT EXISTS zuse_rust_slack_members (
    team_id text NOT NULL REFERENCES zuse_rust_slack_installs(team_id),
    user_id text NOT NULL,
    account_id text NOT NULL,
    actor_id text NOT NULL,
    organization_id text,
    settings jsonb NOT NULL,
    revision text NOT NULL,
    PRIMARY KEY(team_id,user_id)
);
-- A Slack sign-in waits here until the Zuse account that started it confirms
-- the Slack user and workspace from inside Zuse. Only then is a member linked.
CREATE TABLE IF NOT EXISTS zuse_rust_slack_pending (
    pending_id text PRIMARY KEY,
    team_id text NOT NULL REFERENCES zuse_rust_slack_installs(team_id) ON DELETE CASCADE,
    user_id text NOT NULL,
    user_name text,
    account_id text NOT NULL,
    actor_id text NOT NULL,
    payload text NOT NULL,
    expires_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS zuse_rust_slack_pending_owner ON zuse_rust_slack_pending(account_id,actor_id);
CREATE TABLE IF NOT EXISTS zuse_rust_slack_oauth (
    state_hash text PRIMARY KEY,
    browser_hash text NOT NULL,
    authorized boolean NOT NULL DEFAULT false,
    payload text NOT NULL,
    expires_at bigint NOT NULL
);
CREATE TABLE IF NOT EXISTS zuse_rust_slack_jobs (
    sequence bigint GENERATED ALWAYS AS IDENTITY,
    channel_id text NOT NULL,
    message_ts text NOT NULL,
    thread_ts text NOT NULL,
    team_id text NOT NULL,
    event_id text NOT NULL,
    payload text NOT NULL,
    phase text NOT NULL DEFAULT 'queued',
    attempts integer NOT NULL DEFAULT 0,
    next_at bigint NOT NULL,
    created_at bigint NOT NULL,
    PRIMARY KEY(team_id,event_id),
    UNIQUE(team_id,channel_id,message_ts)
);
CREATE INDEX IF NOT EXISTS zuse_rust_slack_jobs_due ON zuse_rust_slack_jobs(next_at,sequence) WHERE phase NOT IN ('done','dead');
CREATE INDEX IF NOT EXISTS zuse_rust_slack_jobs_admission ON zuse_rust_slack_jobs(team_id,channel_id,thread_ts,sequence) WHERE phase IN ('queued','context','dispatch','enqueue');
CREATE TABLE IF NOT EXISTS zuse_rust_slack_threads (
    team_id text NOT NULL,
    channel_id text NOT NULL,
    thread_ts text NOT NULL,
    account_id text NOT NULL,
    actor_id text NOT NULL,
    workspace_id text,
    session_id text,
    creation_request text,
    PRIMARY KEY(team_id,channel_id,thread_ts),
    CHECK ((workspace_id IS NOT NULL AND session_id IS NOT NULL) OR creation_request IS NOT NULL)
);

-- Zuse chats linked to Slack threads. Applied after 0009_slack.sql.
-- A link belongs to one Zuse account and actor; uninstalling the Slack app
-- removes its links, mirrored-reply receipts and queued thread replies.
CREATE TABLE IF NOT EXISTS zuse_rust_slack_links (
    link_id text PRIMARY KEY,
    account_id text NOT NULL,
    actor_id text NOT NULL,
    chat_key text NOT NULL,
    team_id text NOT NULL REFERENCES zuse_rust_slack_installs(team_id) ON DELETE CASCADE,
    channel_id text NOT NULL,
    channel_name text NOT NULL,
    thread_ts text NOT NULL,
    sync boolean NOT NULL DEFAULT true,
    created_at bigint NOT NULL,
    UNIQUE(account_id,actor_id,chat_key),
    UNIQUE(team_id,channel_id,thread_ts)
);
-- One row per mirrored reply; `ts` is NULL while the post is in flight.
CREATE TABLE IF NOT EXISTS zuse_rust_slack_link_posts (
    link_id text NOT NULL REFERENCES zuse_rust_slack_links(link_id) ON DELETE CASCADE,
    message_id text NOT NULL,
    ts text,
    created_at bigint NOT NULL,
    PRIMARY KEY(link_id,message_id)
);
-- Thread replies from the linked Slack member, sealed, waiting for the engine.
-- A mention fires both `app_mention` and `message`; the message timestamp
-- deduplicates them, the event ID deduplicates Slack retries.
CREATE TABLE IF NOT EXISTS zuse_rust_slack_inbox (
    sequence bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    link_id text NOT NULL REFERENCES zuse_rust_slack_links(link_id) ON DELETE CASCADE,
    event_id text NOT NULL,
    message_ts text NOT NULL,
    payload text NOT NULL,
    created_at bigint NOT NULL,
    UNIQUE(link_id,event_id),
    UNIQUE(link_id,message_ts)
);
CREATE INDEX IF NOT EXISTS zuse_rust_slack_inbox_created ON zuse_rust_slack_inbox(created_at);

-- An installation belongs to one tenant. Historical Rust links must agree.
ALTER TABLE zuse_rust_slack_installs ADD COLUMN IF NOT EXISTS scope_owner text;
DO $$ BEGIN
 IF EXISTS (SELECT team_id FROM zuse_rust_slack_members GROUP BY team_id HAVING count(DISTINCT account_id)>1) THEN
  RAISE EXCEPTION 'slack_existing_install_has_multiple_scopes';
 END IF;
END $$;
UPDATE zuse_rust_slack_installs i SET scope_owner=m.account_id
 FROM (SELECT team_id,min(account_id) account_id FROM zuse_rust_slack_members GROUP BY team_id) m
 WHERE i.team_id=m.team_id AND i.scope_owner IS NULL;
DO $grants$
DECLARE schema_name text := current_schema(); app_role text; item record;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  FOR item IN SELECT tablename FROM pg_tables WHERE schemaname=schema_name AND starts_with(tablename,'zuse_rust_slack_') LOOP
   EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.%I TO %I',schema_name,item.tablename,app_role);
  END LOOP;
  FOR item IN SELECT sequencename FROM pg_sequences WHERE schemaname=schema_name AND starts_with(sequencename,'zuse_rust_slack_') LOOP
   EXECUTE format('GRANT USAGE,SELECT ON SEQUENCE %I.%I TO %I',schema_name,item.sequencename,app_role);
  END LOOP;
 END IF;
END $grants$;
