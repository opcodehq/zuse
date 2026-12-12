-- Moving a cloud chat to a connected device. Metadata only: checkpoint bytes
-- live in object storage under workspaces/<id>/handoffs/<handoff>/ and are
-- uploaded and downloaded through signed links, never through this server.
CREATE TABLE IF NOT EXISTS zuse_rust_chat_handoffs (
 handoff_id text PRIMARY KEY,
 owner_id text NOT NULL,
 actor_id text NOT NULL,
 workspace_id text NOT NULL,
 session_id text NOT NULL,
 idempotency_digest text NOT NULL,
 destination_device_id text NOT NULL,
 destination_name text NOT NULL,
 state text NOT NULL CHECK(state IN ('preparing','uploading','uploaded','restoring','completed','failed')),
 -- The part key, sealed with the server key; object storage alone never
 -- holds readable bytes.
 upload_key text NOT NULL,
 size_bytes bigint,
 sha256 text,
 -- Source HEAD, HEAD tree, worktree tree, base and branch at handoff, for a
 -- later move back.
 source jsonb,
 local_chat_id text,
 error text,
 paused boolean NOT NULL DEFAULT false,
 created_at bigint NOT NULL,
 updated_at bigint NOT NULL,
 -- An unfinished handoff stops fencing its chat after this.
 deadline_at bigint NOT NULL,
 -- When the checkpoint's parts are deleted; set on completion or failure.
 checkpoint_expires_at bigint,
 checkpoint_deleted_at bigint,
 UNIQUE(owner_id,idempotency_digest)
);
-- One unfinished handoff per chat.
CREATE UNIQUE INDEX IF NOT EXISTS zuse_rust_chat_handoffs_active ON zuse_rust_chat_handoffs(workspace_id,session_id) WHERE state IN ('preparing','uploading','uploaded','restoring');
CREATE INDEX IF NOT EXISTS zuse_rust_chat_handoffs_session ON zuse_rust_chat_handoffs(workspace_id,session_id,created_at);
CREATE INDEX IF NOT EXISTS zuse_rust_chat_handoffs_deadline ON zuse_rust_chat_handoffs(deadline_at) WHERE state IN ('preparing','uploading','uploaded','restoring');
CREATE INDEX IF NOT EXISTS zuse_rust_chat_handoffs_expiry ON zuse_rust_chat_handoffs(checkpoint_expires_at) WHERE checkpoint_deleted_at IS NULL AND checkpoint_expires_at IS NOT NULL;

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_chat_handoffs TO %I',schema_name,app_role);
 END IF;
END
$grants$;
