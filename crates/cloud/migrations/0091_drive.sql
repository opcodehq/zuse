-- One Drive per scope (`owner_id`: an account id or organization:<id>).
-- PostgreSQL holds the folder tree, versions and sharing; object storage holds
-- each version's sealed parts under drive/<scope digest>/objects/<object>/.
-- A NULL sharing policy inherits the parent's; a top-level item always has one.
CREATE TABLE IF NOT EXISTS zuse_drive_items (
 owner_id text NOT NULL,
 item_id text NOT NULL,
 parent_id text,
 name text NOT NULL,
 kind text NOT NULL CHECK(kind IN ('folder','file')),
 created_by text NOT NULL,
 sharing jsonb,
 current_version bigint,
 retention text NOT NULL DEFAULT 'kept' CHECK(retention IN ('kept','transient')),
 created_at bigint NOT NULL,
 updated_at bigint NOT NULL,
 deleted_at bigint,
 PRIMARY KEY(owner_id,item_id),
 CHECK((kind='file')=(current_version IS NOT NULL)),
 CHECK(parent_id IS NOT NULL OR sharing IS NOT NULL)
);
CREATE UNIQUE INDEX IF NOT EXISTS zuse_drive_items_name ON zuse_drive_items(owner_id,COALESCE(parent_id,''),name) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS zuse_drive_items_children ON zuse_drive_items(owner_id,parent_id) WHERE deleted_at IS NULL;

-- Every committed version stays readable until its item is purged.
CREATE TABLE IF NOT EXISTS zuse_drive_versions (
 owner_id text NOT NULL,
 item_id text NOT NULL,
 version bigint NOT NULL,
 object_id text NOT NULL,
 size_bytes bigint NOT NULL,
 sha256 text NOT NULL,
 sealed_key text NOT NULL,
 created_by text NOT NULL,
 created_at bigint NOT NULL,
 PRIMARY KEY(owner_id,item_id,version),
 FOREIGN KEY(owner_id,item_id) REFERENCES zuse_drive_items(owner_id,item_id)
);

-- An upload is invisible until commit; a sweep deletes expired ones' parts.
CREATE TABLE IF NOT EXISTS zuse_drive_uploads (
 owner_id text NOT NULL,
 upload_id text NOT NULL,
 object_id text NOT NULL,
 item_id text NOT NULL,
 parent_id text,
 name text NOT NULL,
 size_bytes bigint NOT NULL,
 expected_version bigint,
 sealed_key text NOT NULL,
 created_by text NOT NULL,
 expires_at bigint NOT NULL,
 committed_version bigint,
 purge_attempt_at bigint,
 PRIMARY KEY(owner_id,upload_id)
);
CREATE INDEX IF NOT EXISTS zuse_drive_uploads_expired ON zuse_drive_uploads(expires_at) WHERE committed_version IS NULL;

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_drive_items, %I.zuse_drive_versions, %I.zuse_drive_uploads TO %I',schema_name,schema_name,schema_name,app_role);
 END IF;
END
$grants$;
