-- Channel bindings outlive the member who linked them.
CREATE TABLE IF NOT EXISTS zuse_rust_slack_zappers (
 team_id text NOT NULL REFERENCES zuse_rust_slack_installs(team_id) ON DELETE CASCADE,
 channel_id text NOT NULL,
 channel_name text NOT NULL,
 account_id text NOT NULL,
 workspace_id text NOT NULL,
 zapper_id text NOT NULL,
 PRIMARY KEY(team_id,channel_id),
 UNIQUE(workspace_id,zapper_id),
 FOREIGN KEY(workspace_id,zapper_id) REFERENCES zuse_rust_zapper_snapshots(workspace_id,zapper_id) ON DELETE CASCADE
);
ALTER TABLE zuse_rust_slack_threads ADD COLUMN IF NOT EXISTS zapper_id text;
DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_slack_zappers TO %I',schema_name,app_role);
 END IF;
END $grants$;
