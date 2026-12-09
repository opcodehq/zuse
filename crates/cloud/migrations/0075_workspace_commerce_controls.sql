-- Explicit opt-in funding policy; payment/grant authority remains Brokeboy.
CREATE TABLE zuse_brokeboy_auto_reload (
 account_id text PRIMARY KEY,
 revision bigint NOT NULL,
 enabled boolean NOT NULL,
 threshold_cents bigint NOT NULL CHECK(threshold_cents>=0),
 target_cents bigint NOT NULL CHECK(target_cents>threshold_cents),
 monthly_cap_cents bigint CHECK(monthly_cap_cents>=0),
 blocked_reason text,
 updated_by text NOT NULL,
 updated_at bigint NOT NULL
);
CREATE TABLE zuse_brokeboy_reload_attempts (
 attempt_id text PRIMARY KEY,
 account_id text NOT NULL REFERENCES zuse_brokeboy_auto_reload(account_id),
 policy_revision bigint NOT NULL,
 amount_cents bigint NOT NULL CHECK(amount_cents>0),
 month_start bigint NOT NULL,
 state text NOT NULL CHECK(state IN ('pending','paid','failed')),
 retry_at bigint NOT NULL,
 tries bigint NOT NULL DEFAULT 0,
 last_error text,
 created_at bigint NOT NULL
);
CREATE UNIQUE INDEX zuse_brokeboy_reload_one_pending ON zuse_brokeboy_reload_attempts(account_id) WHERE state='pending';
CREATE TABLE zuse_workspace_model_policy (
 organization_id text PRIMARY KEY,
 revision bigint NOT NULL,
 allow_personal_keys boolean NOT NULL DEFAULT true,
 allowed_models jsonb NOT NULL DEFAULT '[]',
 updated_by text NOT NULL,
 updated_at bigint NOT NULL
);
CREATE TABLE zuse_workspace_model_connection_preferences (
 owner_id text NOT NULL,
 connection_id text NOT NULL,
 priority integer NOT NULL DEFAULT 0,
 allowed_models jsonb NOT NULL DEFAULT '[]',
 endpoint text,
 protocol text CHECK(protocol IN ('messages','responses','chat-completions')),
 PRIMARY KEY(owner_id,connection_id)
);
