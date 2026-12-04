-- Additive Rust automation ownership. Legacy automation/Slack records are untouched.
CREATE TABLE IF NOT EXISTS zuse_rust_automation_registrations (
 workspace_id text NOT NULL, automation_id text NOT NULL, account_id text NOT NULL,
 revision bigint NOT NULL CHECK(revision>0), enabled boolean NOT NULL,
 sealed text NOT NULL, cursors jsonb NOT NULL, next_run_at bigint, updated_at bigint NOT NULL,
 PRIMARY KEY(workspace_id,automation_id)
);
CREATE INDEX IF NOT EXISTS zuse_rust_automation_deadlines ON zuse_rust_automation_registrations(next_run_at) WHERE enabled;
CREATE INDEX IF NOT EXISTS zuse_rust_automation_accounts ON zuse_rust_automation_registrations(account_id);
CREATE TABLE IF NOT EXISTS zuse_rust_automation_events (
 id text PRIMARY KEY, workspace_id text NOT NULL, automation_id text NOT NULL, account_id text NOT NULL,
 revision bigint NOT NULL, event_key text NOT NULL, sealed text NOT NULL,
 state text NOT NULL CHECK(state IN ('pending','admitted','completed','rejected')),
 run_id text, created_at bigint NOT NULL, expires_at bigint NOT NULL,
 next_attempt_at bigint NOT NULL, attempts integer NOT NULL DEFAULT 0, error_code text,
 UNIQUE(workspace_id,automation_id,event_key)
);
CREATE INDEX IF NOT EXISTS zuse_rust_automation_event_delivery ON zuse_rust_automation_events(workspace_id,state,created_at);
CREATE INDEX IF NOT EXISTS zuse_rust_automation_event_expiry ON zuse_rust_automation_events(expires_at);
CREATE TABLE IF NOT EXISTS zuse_rust_automation_outbox (
 id text PRIMARY KEY, workspace_id text NOT NULL, automation_id text NOT NULL, account_id text NOT NULL,
 run_id text NOT NULL, kind text NOT NULL CHECK(kind IN ('slack-result','slack','email')),
 destination text NOT NULL, sealed text NOT NULL, state text NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','sending','delivered','cancelled','failed')),
 next_attempt_at bigint NOT NULL, lease_token text, lease_until bigint,
 attempts integer NOT NULL DEFAULT 0, error_code text, created_at bigint NOT NULL, expires_at bigint NOT NULL,
 UNIQUE(workspace_id,automation_id,run_id,kind,destination)
);
CREATE INDEX IF NOT EXISTS zuse_rust_automation_outbox_deadline ON zuse_rust_automation_outbox(next_attempt_at) WHERE state IN ('pending','sending');
CREATE TABLE IF NOT EXISTS zuse_rust_automation_ingress (
 id text PRIMARY KEY, account_id text NOT NULL, source text NOT NULL CHECK(source IN ('slack','github')),
 event_key text NOT NULL, sealed text NOT NULL, state text NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','processing','completed','rejected')),
 next_attempt_at bigint NOT NULL, lease_token text, lease_until bigint, attempts integer NOT NULL DEFAULT 0,
 error_code text, created_at bigint NOT NULL, expires_at bigint NOT NULL,
 UNIQUE(account_id,source,event_key)
);
CREATE INDEX IF NOT EXISTS zuse_rust_automation_ingress_deadline ON zuse_rust_automation_ingress(next_attempt_at) WHERE state IN ('pending','processing');
ALTER TABLE zuse_rust_automation_events ADD COLUMN IF NOT EXISTS result_digest text;
-- Cancellation authority does not expire; expires_at is not a deletion deadline.
CREATE TABLE IF NOT EXISTS zuse_rust_automation_launch_cancellations (
 account_id text NOT NULL, launch_key text NOT NULL, run_id text NOT NULL,
 state text NOT NULL CHECK(state IN ('pending','completed')),
 next_attempt_at bigint NOT NULL, attempts integer NOT NULL DEFAULT 0,
 created_at bigint NOT NULL, expires_at bigint NOT NULL,
 PRIMARY KEY(account_id,launch_key)
);
-- Owner-wide admission budgets and deadline/retention queries must stay indexed.
CREATE INDEX IF NOT EXISTS zuse_rust_automation_event_owner_retention ON zuse_rust_automation_events(account_id,expires_at);
CREATE INDEX IF NOT EXISTS zuse_rust_automation_ingress_owner_retention ON zuse_rust_automation_ingress(account_id,expires_at);
CREATE INDEX IF NOT EXISTS zuse_rust_automation_outbox_owner_retention ON zuse_rust_automation_outbox(account_id,expires_at);
CREATE INDEX IF NOT EXISTS zuse_rust_automation_event_wake_deadline ON zuse_rust_automation_events(next_attempt_at) WHERE state='pending';
CREATE INDEX IF NOT EXISTS zuse_rust_automation_ingress_expiry ON zuse_rust_automation_ingress(expires_at);
CREATE INDEX IF NOT EXISTS zuse_rust_automation_outbox_expiry ON zuse_rust_automation_outbox(expires_at);
CREATE INDEX IF NOT EXISTS zuse_rust_automation_launch_cancel_deadline ON zuse_rust_automation_launch_cancellations(next_attempt_at) WHERE state='pending';

-- Match the control plane's schema-specific application roles. The worker
-- prunes retained events/outbox rows and removes superseded registrations.
DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_automation_registrations, %I.zuse_rust_automation_events, %I.zuse_rust_automation_outbox, %I.zuse_rust_automation_ingress, %I.zuse_rust_automation_launch_cancellations TO %I',schema_name,schema_name,schema_name,schema_name,schema_name,app_role);
 END IF;
END
$grants$;
