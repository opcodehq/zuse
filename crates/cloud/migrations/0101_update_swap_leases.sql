-- Serializes a bounded guest swap with command leasing, never message admission.
CREATE TABLE zuse_rust_update_swaps (
 workspace_id text PRIMARY KEY REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE,
 token text NOT NULL,
 expires_at bigint NOT NULL
);
DO $grants$
DECLARE app_role text := CASE current_schema() WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
BEGIN
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON zuse_rust_update_swaps TO %I',app_role);
 END IF;
END $grants$;
