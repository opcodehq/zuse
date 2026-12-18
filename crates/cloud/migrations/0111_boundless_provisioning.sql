-- Per-account Boundless virtual user provisioning and durable sync outbox.

-- The add-on is an entitlement of its own kind (Stripe or manual comp).
ALTER TABLE api_entitlements DROP CONSTRAINT IF EXISTS api_entitlements_kind_check;
ALTER TABLE api_entitlements ADD CONSTRAINT api_entitlements_kind_check
 CHECK (kind IN ('persistent-machine','cloud-workspace','usage-credits','boundless-inference'));

CREATE TABLE IF NOT EXISTS zuse_boundless_accounts (
 account_id text PRIMARY KEY,
 boundless_user_id text NOT NULL UNIQUE,
 boundless_key_id text,
 encrypted_api_key text,
 plan_id text,
 status text NOT NULL CHECK(status IN ('provisioning','active','canceling','suspended','deleted')),
 concurrency_limit integer,
 current_period_end text,
 created_at bigint NOT NULL,
 updated_at bigint NOT NULL,
 last_synced_at bigint
);
CREATE INDEX IF NOT EXISTS zuse_boundless_accounts_status ON zuse_boundless_accounts(status,updated_at);

CREATE TABLE IF NOT EXISTS zuse_boundless_sync_jobs (
 job_id bigserial PRIMARY KEY,
 account_id text NOT NULL,
 action text NOT NULL CHECK(action IN ('set_plan','cancel_plan','delete_user','rotate_key')),
 target_plan text,
 idempotency_key text NOT NULL UNIQUE,
 attempts integer NOT NULL DEFAULT 0,
 next_attempt_at bigint NOT NULL DEFAULT 0,
 last_error text,
 created_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS zuse_boundless_sync_jobs_due ON zuse_boundless_sync_jobs(next_attempt_at,job_id) WHERE attempts < 10;

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_boundless_accounts TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_boundless_sync_jobs TO %I',schema_name,app_role);
  EXECUTE format('GRANT USAGE,SELECT ON SEQUENCE %I.zuse_boundless_sync_jobs_job_id_seq TO %I',schema_name,app_role);
 END IF;
END $grants$;
