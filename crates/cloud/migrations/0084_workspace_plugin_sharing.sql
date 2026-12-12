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
