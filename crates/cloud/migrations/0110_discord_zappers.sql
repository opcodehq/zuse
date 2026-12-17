-- One bot either serves a single cloud Zapper whose owner created it, or is the
-- shared Zuse bot (no Zapper here; see _servers and _zappers). Tokens are sealed.
CREATE TABLE IF NOT EXISTS zuse_rust_discord_bots (
 bot_id text PRIMARY KEY,
 application_id text NOT NULL,
 bot_name text NOT NULL,
 account_id text,
 workspace_id text,
 zapper_id text,
 credentials text NOT NULL,
 -- Changes when the token is replaced, which restarts the gateway connection.
 generation text NOT NULL,
 status text NOT NULL DEFAULT 'connecting' CHECK (status IN ('connecting','online','token_invalid','intents_refused','off')),
 -- Whether Discord lets this bot read messages that do not mention it.
 content_intent boolean NOT NULL DEFAULT false,
 -- Sealed gateway resume point, so a restart replays what was missed.
 resume text,
 lease_owner text,
 lease_until bigint NOT NULL DEFAULT 0,
 UNIQUE(workspace_id,zapper_id),
 CHECK ((account_id IS NULL)=(zapper_id IS NULL) AND (workspace_id IS NULL)=(zapper_id IS NULL)),
 FOREIGN KEY(workspace_id,zapper_id) REFERENCES zuse_rust_zapper_snapshots(workspace_id,zapper_id) ON DELETE CASCADE
);
-- A Discord user a Zuse member proved is theirs. One link covers every bot of
-- the same workspace.
CREATE TABLE IF NOT EXISTS zuse_rust_discord_members (
 account_id text NOT NULL,
 user_id text NOT NULL,
 actor_id text NOT NULL,
 user_name text NOT NULL,
 PRIMARY KEY(account_id,user_id),
 UNIQUE(account_id,actor_id)
);
CREATE TABLE IF NOT EXISTS zuse_rust_discord_pairings (
 code_hash text PRIMARY KEY,
 bot_id text NOT NULL REFERENCES zuse_rust_discord_bots(bot_id) ON DELETE CASCADE,
 account_id text NOT NULL,
 actor_id text NOT NULL,
 expires_at bigint NOT NULL
);
-- Discord servers the shared bot was added to. A server belongs to one account.
CREATE TABLE IF NOT EXISTS zuse_rust_discord_servers (
 guild_id text PRIMARY KEY,
 bot_id text NOT NULL REFERENCES zuse_rust_discord_bots(bot_id) ON DELETE CASCADE,
 account_id text NOT NULL,
 guild_name text NOT NULL
);
CREATE INDEX IF NOT EXISTS zuse_rust_discord_servers_account ON zuse_rust_discord_servers(account_id);
-- Zappers people can tag in a server, each through a role with its name.
CREATE TABLE IF NOT EXISTS zuse_rust_discord_zappers (
 guild_id text NOT NULL REFERENCES zuse_rust_discord_servers(guild_id) ON DELETE CASCADE,
 workspace_id text NOT NULL,
 zapper_id text NOT NULL,
 role_id text NOT NULL UNIQUE,
 role_name text NOT NULL,
 PRIMARY KEY(guild_id,workspace_id,zapper_id),
 FOREIGN KEY(workspace_id,zapper_id) REFERENCES zuse_rust_zapper_snapshots(workspace_id,zapper_id) ON DELETE CASCADE
);
-- The webhook that posts under Zapper names in a channel. Its token is sealed.
CREATE TABLE IF NOT EXISTS zuse_rust_discord_webhooks (
 bot_id text NOT NULL REFERENCES zuse_rust_discord_bots(bot_id) ON DELETE CASCADE,
 channel_id text NOT NULL,
 credentials text NOT NULL,
 PRIMARY KEY(bot_id,channel_id)
);
-- A browser sign-in on its way to Discord and back.
CREATE TABLE IF NOT EXISTS zuse_rust_discord_oauth (
 state_hash text PRIMARY KEY,
 browser_hash text NOT NULL DEFAULT '',
 authorized boolean NOT NULL DEFAULT false,
 payload text NOT NULL,
 expires_at bigint NOT NULL
);
-- A finished sign-in the Zuse account that started it has yet to confirm.
CREATE TABLE IF NOT EXISTS zuse_rust_discord_pending (
 pending_id text PRIMARY KEY,
 account_id text NOT NULL,
 actor_id text NOT NULL,
 user_id text NOT NULL,
 user_name text NOT NULL,
 guild_id text,
 guild_name text,
 workspace_id text,
 zapper_id text,
 expires_at bigint NOT NULL
);
-- Threads a bot answers in without being mentioned again. For the shared bot,
-- also direct messages, with the Zapper that spoke there last.
CREATE TABLE IF NOT EXISTS zuse_rust_discord_threads (
 bot_id text NOT NULL REFERENCES zuse_rust_discord_bots(bot_id) ON DELETE CASCADE,
 channel_id text NOT NULL,
 workspace_id text,
 zapper_id text,
 PRIMARY KEY(bot_id,channel_id)
);
CREATE TABLE IF NOT EXISTS zuse_rust_discord_jobs (
 sequence bigint GENERATED ALWAYS AS IDENTITY,
 bot_id text NOT NULL REFERENCES zuse_rust_discord_bots(bot_id) ON DELETE CASCADE,
 event_id text NOT NULL,
 conversation_id text NOT NULL,
 -- Who the shared bot passes this to. NULL until decided, and for other bots.
 account_id text,
 workspace_id text,
 zapper_id text,
 -- The coordinator message whose completion receipt this job delivers.
 result_message text NOT NULL,
 payload text NOT NULL,
 phase text NOT NULL DEFAULT 'queued',
 attempts integer NOT NULL DEFAULT 0,
 next_at bigint NOT NULL,
 created_at bigint NOT NULL,
 PRIMARY KEY(bot_id,event_id),
 UNIQUE(bot_id,result_message)
);
CREATE INDEX IF NOT EXISTS zuse_rust_discord_jobs_due ON zuse_rust_discord_jobs(next_at,sequence) WHERE phase NOT IN ('done','dead','choose');
CREATE INDEX IF NOT EXISTS zuse_rust_discord_jobs_admission ON zuse_rust_discord_jobs(bot_id,conversation_id,sequence) WHERE phase IN ('queued','enqueue');
DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_discord_bots TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_discord_members TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_discord_pairings TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_discord_servers TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_discord_zappers TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_discord_webhooks TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_discord_oauth TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_discord_pending TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_discord_threads TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_discord_jobs TO %I',schema_name,app_role);
  EXECUTE format('GRANT USAGE,SELECT ON SEQUENCE %I.zuse_rust_discord_jobs_sequence_seq TO %I',schema_name,app_role);
 END IF;
END $grants$;
