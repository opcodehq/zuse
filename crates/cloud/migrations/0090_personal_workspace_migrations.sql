-- One row per account whose legacy personal space moved into an organization
-- workspace (docs/adr/0001). The move itself is one transaction, so a row is
-- only ever written as 'migrated'; the operator reverse sets 'reversed'.
-- row_counts records how many rows each table moved, for audit and rollback.
CREATE TABLE IF NOT EXISTS zuse_personal_workspace_migrations (
 account_id text PRIMARY KEY,
 organization_id text NOT NULL,
 membership_id text NOT NULL,
 name text NOT NULL,
 idempotency_key text NOT NULL,
 state text NOT NULL CHECK(state IN ('migrated','reversed')),
 started_at bigint NOT NULL,
 finished_at bigint NOT NULL,
 row_counts jsonb NOT NULL DEFAULT '{}'::jsonb,
 reversed_at bigint,
 reverse_reason text
);
CREATE INDEX IF NOT EXISTS zuse_personal_workspace_migrations_organization
 ON zuse_personal_workspace_migrations(organization_id);

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE ON TABLE %I.zuse_personal_workspace_migrations TO %I',schema_name,app_role);
 END IF;
END
$grants$;
