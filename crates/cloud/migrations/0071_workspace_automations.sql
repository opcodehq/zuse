-- Optional automation control-plane schema; all execution uses canonical runtime admission.
CREATE TABLE IF NOT EXISTS zuse_workspace_automations (
 automation_id text PRIMARY KEY, organization_id text NOT NULL, project_id text NOT NULL,
 actor_user_id text NOT NULL, creator_membership_id text NOT NULL,
 revision bigint NOT NULL CHECK(revision>0), enabled boolean NOT NULL,
 definition jsonb NOT NULL, next_due_at bigint, created_at bigint NOT NULL, updated_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS zuse_workspace_automations_due ON zuse_workspace_automations(next_due_at) WHERE enabled;
CREATE TABLE IF NOT EXISTS zuse_workspace_automation_runs (
 run_id text PRIMARY KEY, automation_id text NOT NULL REFERENCES zuse_workspace_automations,
 definition_revision bigint NOT NULL, event_key text NOT NULL, definition jsonb NOT NULL,
 payload_ciphertext text NOT NULL, payload_digest text NOT NULL, state text NOT NULL CHECK(state IN('pending','leased','admitted','blocked')),
 lease_id text, lease_until bigint, attempt bigint NOT NULL DEFAULT 0, next_attempt_at bigint NOT NULL,
 result jsonb, error_code text, created_at bigint NOT NULL, updated_at bigint NOT NULL,
 UNIQUE(automation_id,definition_revision,event_key)
);
CREATE INDEX IF NOT EXISTS zuse_workspace_automation_runs_due ON zuse_workspace_automation_runs(next_attempt_at) WHERE state IN('pending','leased');
