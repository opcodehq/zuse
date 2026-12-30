-- Read-only links to chats that run on someone's own computer. The chat never
-- enters this database: a row says whose link it is, what its two tokens hash
-- to, and which sealed object holds the last copy. The key is only in the link.
-- For a link that is for certain people, `guests` has a hash of each address.
CREATE TABLE zuse_rust_shared_chats (
 share_id text PRIMARY KEY,
 account_id text NOT NULL,
 view_hash text NOT NULL,
 host_hash text NOT NULL,
 object_key text,
 saved_at bigint,
 created_at bigint NOT NULL,
 expires_at bigint NOT NULL,
 guests text[]
);
CREATE INDEX zuse_rust_shared_chats_account ON zuse_rust_shared_chats (account_id);
DO $grants$
DECLARE app_role text := CASE current_schema() WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
BEGIN
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON zuse_rust_shared_chats TO %I',app_role);
 END IF;
END $grants$;
