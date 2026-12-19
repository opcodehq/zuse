-- Allow a cloud Zapper to bind to multiple Slack channels at once, and track
-- unprompted Discord posts with the same idempotency and rate limits as Slack.
DO $migration$
DECLARE
 fk_name text;
 uq_name text;
BEGIN
 IF to_regclass('zuse_rust_slack_zappers') IS NOT NULL
  AND to_regclass('zuse_rust_slack_zapper_posts') IS NOT NULL
 THEN
  SELECT conname INTO fk_name
  FROM pg_constraint
  WHERE conrelid = 'zuse_rust_slack_zapper_posts'::regclass
    AND confrelid = 'zuse_rust_slack_zappers'::regclass
    AND contype = 'f'
    AND array_length(conkey, 1) = 2
  LIMIT 1;
  IF fk_name IS NOT NULL THEN
   EXECUTE format('ALTER TABLE zuse_rust_slack_zapper_posts DROP CONSTRAINT %I', fk_name);
  END IF;

  SELECT conname INTO uq_name
  FROM pg_constraint
  WHERE conrelid = 'zuse_rust_slack_zappers'::regclass
    AND contype = 'u'
    AND array_length(conkey, 1) = 2
  LIMIT 1;
  IF uq_name IS NOT NULL THEN
   EXECUTE format('ALTER TABLE zuse_rust_slack_zappers DROP CONSTRAINT %I', uq_name);
  END IF;

  IF NOT EXISTS (
   SELECT 1 FROM pg_constraint
   WHERE conrelid = 'zuse_rust_slack_zappers'::regclass
     AND conname = 'zuse_rust_slack_zappers_channel_binding_key'
  ) THEN
   ALTER TABLE zuse_rust_slack_zappers
    ADD CONSTRAINT zuse_rust_slack_zappers_channel_binding_key
    UNIQUE (team_id, channel_id, workspace_id, zapper_id);
  END IF;

  IF NOT EXISTS (
   SELECT 1 FROM pg_constraint
   WHERE conrelid = 'zuse_rust_slack_zapper_posts'::regclass
     AND conname = 'zuse_rust_slack_zapper_posts_channel_binding_fkey'
  ) THEN
   ALTER TABLE zuse_rust_slack_zapper_posts
    ADD CONSTRAINT zuse_rust_slack_zapper_posts_channel_binding_fkey
    FOREIGN KEY (team_id, channel_id, workspace_id, zapper_id)
    REFERENCES zuse_rust_slack_zappers (team_id, channel_id, workspace_id, zapper_id)
    ON DELETE CASCADE;
  END IF;

  -- Preserve existing cloud-Zapper unanswered post history under the new per-channel owner_key.
  UPDATE zuse_rust_slack_zapper_posts
  SET owner_key = owner_key || ':' || channel_id
  WHERE zapper_id IS NOT NULL
    AND workspace_id IS NOT NULL
    AND owner_key = 'zapper:' || workspace_id || ':' || zapper_id;
 END IF;
END $migration$;

CREATE TABLE IF NOT EXISTS zuse_rust_discord_zapper_posts (
 owner_key text NOT NULL,
 message_id text NOT NULL,
 bot_id text NOT NULL REFERENCES zuse_rust_discord_bots(bot_id) ON DELETE CASCADE,
 channel_id text NOT NULL,
 thread_id text,
 discord_message_id text,
 unprompted boolean NOT NULL,
 answered boolean NOT NULL DEFAULT false,
 created_at bigint NOT NULL,
 workspace_id text NOT NULL,
 zapper_id text NOT NULL,
 PRIMARY KEY(owner_key, message_id)
);
CREATE INDEX IF NOT EXISTS zuse_rust_discord_zapper_posts_channel
 ON zuse_rust_discord_zapper_posts(bot_id, channel_id);

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_discord_zapper_posts TO %I', schema_name, app_role);
 END IF;
END $grants$;
