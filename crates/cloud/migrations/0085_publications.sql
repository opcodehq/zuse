-- Publications intentionally have no workspace foreign key: deleting a computer
-- cannot remove an independently published artifact.
CREATE TABLE IF NOT EXISTS zuse_rust_publications (
 publication_id text PRIMARY KEY,
 owner_id text NOT NULL,
 workspace_id text NOT NULL,
 source_policy jsonb NOT NULL,
 name text NOT NULL,
 hostname text NOT NULL UNIQUE,
 access_audience text NOT NULL,
 access_team_domain text NOT NULL,
 recipients jsonb NOT NULL DEFAULT '[]'::jsonb,
 visibility text NOT NULL DEFAULT 'private' CHECK(visibility IN ('private','public')),
 state text NOT NULL DEFAULT 'draft' CHECK(state IN ('draft','active','unpublished')),
 revision bigint NOT NULL DEFAULT 1,
 active_version_id text,
 upload_expires_at bigint NOT NULL DEFAULT 0,
 created_at bigint NOT NULL,
 updated_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS zuse_rust_publications_owner ON zuse_rust_publications(owner_id,created_at DESC);
CREATE TABLE IF NOT EXISTS zuse_rust_publication_versions (
 version_id text PRIMARY KEY,
 publication_id text NOT NULL REFERENCES zuse_rust_publications(publication_id) ON DELETE CASCADE,
 request_id text NOT NULL,
 fingerprint text NOT NULL,
 manifest jsonb NOT NULL,
 size_bytes bigint NOT NULL,
 base_revision bigint NOT NULL,
 state text NOT NULL CHECK(state IN ('uploading','committed')),
 created_at bigint NOT NULL,
 committed_at bigint,
 UNIQUE(publication_id,request_id)
);
CREATE TABLE IF NOT EXISTS zuse_rust_publication_audit (
 publication_id text NOT NULL REFERENCES zuse_rust_publications(publication_id) ON DELETE CASCADE,
 request_id text NOT NULL,
 action text NOT NULL,
 fingerprint text NOT NULL,
 actor_id text NOT NULL,
 revision bigint NOT NULL,
 result jsonb NOT NULL,
 created_at bigint NOT NULL,
 PRIMARY KEY(publication_id,request_id,action)
);

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_publications TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_publication_versions TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_publication_audit TO %I',schema_name,app_role);
 END IF;
END
$grants$;
