CREATE TABLE zuse_workspace_provisioning (
 actor_id text NOT NULL,
 request_key text NOT NULL,
 name text NOT NULL,
 organization_id text,
 created_at bigint NOT NULL,
 PRIMARY KEY(actor_id,request_key)
);
CREATE TABLE zuse_workspace_member_changes (
 organization_id text NOT NULL,
 membership_id text NOT NULL,
 actor_id text NOT NULL,
 target_user_id text NOT NULL,
 actor_role text NOT NULL DEFAULT 'admin' CHECK(actor_role IN ('owner','admin')),
 desired_role text,
 state text NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','applied','complete')),
 updated_at bigint NOT NULL,
 PRIMARY KEY(organization_id,membership_id)
);
CREATE TABLE zuse_workspace_owner_bootstraps (
 organization_id text PRIMARY KEY,
 membership_id text NOT NULL,
 expected_role text NOT NULL CHECK(expected_role='admin'),
 reason text NOT NULL,
 state text NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','complete')),
 created_at bigint NOT NULL
);
CREATE TABLE zuse_workspace_seat_grants (
 organization_id text NOT NULL,
 membership_id text NOT NULL,
 plan_id text NOT NULL,
 ordinal bigint NOT NULL,
 PRIMARY KEY(organization_id,membership_id),
 UNIQUE(organization_id,ordinal)
);
CREATE TABLE zuse_workspace_seat_intents (
 operation_key text PRIMARY KEY,
 plan_id text NOT NULL,
 organization_id text NOT NULL,
 membership_id text NOT NULL,
 requested_role text,
 actor_id text NOT NULL,
 actor_membership_id text NOT NULL,
 actor_role text NOT NULL,
 expected_role text NOT NULL,
 roster_hash text NOT NULL,
 expires_at bigint NOT NULL,
 desired_count bigint NOT NULL CHECK(desired_count>=0),
 state text NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','paid','applied','cancelled')),
 created_at bigint NOT NULL
);
CREATE TABLE zuse_workspace_seat_revisions (
 organization_id text PRIMARY KEY,
 revision bigint NOT NULL,
 roster_hash text NOT NULL
);
CREATE TABLE zuse_workspace_native_chats (
 organization_id text NOT NULL,
 creator_user_id text NOT NULL,
 chat_id text NOT NULL,
 creator_membership_id text NOT NULL,
 created_at bigint NOT NULL,
 PRIMARY KEY(organization_id,creator_user_id,chat_id)
);
