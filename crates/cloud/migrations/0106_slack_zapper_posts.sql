-- What Zappers posted on their own accord in their linked channel: one row per
-- post makes retries idempotent and bounds posts nobody answers.
-- A row belongs to a cloud Zapper's binding or to a desktop chat's link.
CREATE TABLE IF NOT EXISTS zuse_rust_slack_zapper_posts (
 owner_key text NOT NULL,
 message_id text NOT NULL,
 team_id text NOT NULL REFERENCES zuse_rust_slack_installs(team_id) ON DELETE CASCADE,
 channel_id text NOT NULL,
 thread_ts text,
 ts text,
 unprompted boolean NOT NULL,
 answered boolean NOT NULL DEFAULT false,
 created_at bigint NOT NULL,
 link_id text REFERENCES zuse_rust_slack_links(link_id) ON DELETE CASCADE,
 workspace_id text,
 zapper_id text,
 PRIMARY KEY(owner_key,message_id),
 FOREIGN KEY(workspace_id,zapper_id) REFERENCES zuse_rust_slack_zappers(workspace_id,zapper_id) ON DELETE CASCADE,
 CHECK ((link_id IS NULL) <> (zapper_id IS NULL))
);
CREATE INDEX IF NOT EXISTS zuse_rust_slack_zapper_posts_channel ON zuse_rust_slack_zapper_posts(team_id,channel_id);
DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_slack_zapper_posts TO %I',schema_name,app_role);
 END IF;
END $grants$;
