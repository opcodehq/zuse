-- Cloud Git commit identity and pull request settings, scoped per user
-- (`user:{actor_id}`) and per organization (`organization:{org_id}`).
CREATE TABLE IF NOT EXISTS zuse_rust_github_pr_settings (
    scope_id text PRIMARY KEY CHECK(length(scope_id) BETWEEN 1 AND 200),
    git_identity jsonb NOT NULL DEFAULT '{}' CHECK(octet_length(git_identity::text)<=4096),
    pr_policy jsonb NOT NULL DEFAULT '{}' CHECK(octet_length(pr_policy::text)<=16384),
    updated_by text NOT NULL,
    updated_at bigint NOT NULL
);

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_github_pr_settings TO %I',schema_name,app_role);
 END IF;
END
$grants$;
