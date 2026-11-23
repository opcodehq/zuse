-- Managed plugins. Credentials, custom server definitions and OAuth attempt
-- material are sealed with the plugin key and bound to their tenant and row.
CREATE TABLE IF NOT EXISTS zuse_plugin_servers (
 tenant_id text NOT NULL,
 server_id text NOT NULL CHECK(server_id ~ '^custom-[0-9a-f]{32}$'),
 sealed text NOT NULL,
 created_at bigint NOT NULL,
 PRIMARY KEY(tenant_id,server_id)
);
CREATE TABLE IF NOT EXISTS zuse_plugin_connections (
 tenant_id text NOT NULL,
 connection_id text NOT NULL CHECK(connection_id ~ '^c[0-9a-f]{32}$'),
 subject text NOT NULL,
 plugin_id text NOT NULL,
 label text NOT NULL,
 owner text NOT NULL CHECK(owner IN ('user','organization')),
 state text NOT NULL CHECK(state IN ('connecting','connected','needs-auth','error')),
 enabled boolean NOT NULL DEFAULT true,
 auth text CHECK(auth IN ('none','oauth','header')),
 credential text,
 credential_revision bigint NOT NULL DEFAULT 0,
 created_at bigint NOT NULL,
 updated_at bigint NOT NULL,
 PRIMARY KEY(tenant_id,connection_id)
);
CREATE INDEX IF NOT EXISTS zuse_plugin_connections_subject ON zuse_plugin_connections(tenant_id,subject);
CREATE TABLE IF NOT EXISTS zuse_plugin_attempts (
 tenant_id text NOT NULL,
 attempt_id text NOT NULL CHECK(attempt_id ~ '^c[0-9a-f]{32}$'),
 subject text NOT NULL,
 plugin_id text NOT NULL,
 state text NOT NULL CHECK(state IN ('pending','connected','failed','cancelled')),
 error text,
 authorization_url text,
 sealed text NOT NULL,
 state_digest text UNIQUE,
 ticket_digest text UNIQUE,
 expires_at bigint NOT NULL,
 created_at bigint NOT NULL,
 updated_at bigint NOT NULL,
 PRIMARY KEY(tenant_id,attempt_id)
);
CREATE INDEX IF NOT EXISTS zuse_plugin_attempts_expiry ON zuse_plugin_attempts(expires_at);

-- SDK schema migrations are owned by `packages/executor-v2` and applied explicitly.
CREATE TABLE IF NOT EXISTS zuse_executor_state (id text PRIMARY KEY, sealed text NOT NULL);
ALTER TABLE zuse_plugin_connections ADD COLUMN IF NOT EXISTS executor_ref text;
ALTER TABLE zuse_plugin_connections ADD COLUMN IF NOT EXISTS definition_hash text;

-- The undeployed native prototype stored a different credential model. Never use
-- those grants against an SDK deployment or a newly resolved catalog endpoint.
UPDATE zuse_plugin_connections SET state='needs-auth'
 WHERE state='connected' AND executor_ref IS NULL;

-- Plugin sharing in team workspaces. A shared connection moves into the
-- workspace tenant (owner='organization'); its sealed SDK reference stays
-- bound to `credential_tenant`, the personal tenant that signed in, so no
-- credential is re-encrypted or exposed. `shared_by` is the sharer's
-- membership. `sign_in` is 'shared' (the sharer's sign-in serves everyone) or
-- 'member' (the row is a credential-less workspace entry; each member's own
-- sign-in is an owner='user' row whose `parent_id` names it). A sharer who
-- leaves sets `sharer_departed`; their shared sign-in then needs connection.
ALTER TABLE zuse_plugin_connections ADD COLUMN IF NOT EXISTS credential_tenant text;
ALTER TABLE zuse_plugin_connections ADD COLUMN IF NOT EXISTS shared_by text;
ALTER TABLE zuse_plugin_connections ADD COLUMN IF NOT EXISTS shared_by_subject text;
ALTER TABLE zuse_plugin_connections ADD COLUMN IF NOT EXISTS shared_by_name text;
ALTER TABLE zuse_plugin_connections ADD COLUMN IF NOT EXISTS sign_in text CHECK(sign_in IN ('shared','member'));
ALTER TABLE zuse_plugin_connections ADD COLUMN IF NOT EXISTS parent_id text;
ALTER TABLE zuse_plugin_connections ADD COLUMN IF NOT EXISTS sharer_departed boolean NOT NULL DEFAULT false;
CREATE INDEX IF NOT EXISTS zuse_plugin_connections_shared_by ON zuse_plugin_connections(tenant_id,shared_by) WHERE shared_by IS NOT NULL;
