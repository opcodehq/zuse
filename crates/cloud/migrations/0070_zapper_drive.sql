-- A cloud Zapper's files live on its scope Drive under /zappers/<zapper>/.
-- Its computer reaches only that folder (roots) and retries writes by command
-- id (writes), so a lost response never applies a change twice.
CREATE TABLE IF NOT EXISTS zuse_rust_zapper_drive_roots (
 workspace_id text NOT NULL REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE,
 zapper_id text NOT NULL CHECK(length(zapper_id) BETWEEN 1 AND 128),
 item_id text NOT NULL,
 PRIMARY KEY(workspace_id,zapper_id)
);
CREATE TABLE IF NOT EXISTS zuse_rust_zapper_drive_writes (
 workspace_id text NOT NULL REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE,
 command_id text NOT NULL CHECK(length(command_id) BETWEEN 1 AND 256),
 result jsonb NOT NULL,
 created_at bigint NOT NULL,
 PRIMARY KEY(workspace_id,command_id)
);

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_zapper_drive_roots, %I.zuse_rust_zapper_drive_writes TO %I',schema_name,schema_name,app_role);
 END IF;
END
$grants$;
