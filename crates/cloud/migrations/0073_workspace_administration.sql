CREATE TABLE IF NOT EXISTS zuse_workspace_audit_events (
 event_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
 organization_id text NOT NULL, actor_id text NOT NULL, actor_membership_id text NOT NULL,
 action text NOT NULL, target_id text NOT NULL, reason text NOT NULL, created_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS zuse_workspace_audit_org_cursor ON zuse_workspace_audit_events(organization_id,event_id DESC);
CREATE TABLE IF NOT EXISTS zuse_workspace_admin_operations (
 organization_id text NOT NULL, request_key text NOT NULL, kind text NOT NULL,
 input jsonb NOT NULL, state text NOT NULL DEFAULT 'pending', created_by text NOT NULL,
 created_at bigint NOT NULL, PRIMARY KEY(organization_id,request_key)
);
CREATE TABLE IF NOT EXISTS zuse_workspace_deletions (
 organization_id text PRIMARY KEY, request_key text NOT NULL, actor_id text NOT NULL,
 actor_membership_id text NOT NULL, reason text NOT NULL,
 state text NOT NULL DEFAULT 'requested', created_at bigint NOT NULL,
 updated_at bigint NOT NULL, detail jsonb NOT NULL DEFAULT '{}'
);
