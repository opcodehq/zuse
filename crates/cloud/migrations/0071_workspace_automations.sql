-- Optional automation control-plane schema; all execution uses canonical runtime admission.
CREATE TABLE IF NOT EXISTS zuse_workspace_automations (
 automation_id text PRIMARY KEY, organization_id text NOT NULL, project_id text NOT NULL,
 actor_user_id text NOT NULL, creator_membership_id text NOT NULL, creator_name text NOT NULL,
 revision bigint NOT NULL CHECK(revision>0), enabled boolean NOT NULL,
 definition jsonb NOT NULL, created_at bigint NOT NULL, updated_at bigint NOT NULL
);
