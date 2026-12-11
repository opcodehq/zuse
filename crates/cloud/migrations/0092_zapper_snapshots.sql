-- A read-only copy of each Zapper that lives on a cloud computer: its state,
-- small text files and unhandled events, sealed with the server key. The
-- computer publishes it after every change, so people can read a Zapper while
-- its computer sleeps. The computer's engine stays the authority.
CREATE TABLE IF NOT EXISTS zuse_rust_zapper_snapshots (
 workspace_id text NOT NULL REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE,
 zapper_id text NOT NULL CHECK(length(zapper_id) BETWEEN 1 AND 160),
 sealed text NOT NULL CHECK(octet_length(sealed)<=4194304),
 published_at bigint NOT NULL,
 PRIMARY KEY(workspace_id,zapper_id)
);

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_zapper_snapshots TO %I',schema_name,app_role);
 END IF;
END
$grants$;
