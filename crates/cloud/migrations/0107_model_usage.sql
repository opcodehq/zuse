-- Credit-model requests billed to the plan allowance. One row per request:
-- a hold while the request runs, then its settled charge or its release.
-- The charge itself is written to api_cloud_billing_ledger as `model-usage`.
CREATE TABLE IF NOT EXISTS api_cloud_model_usage (
 account_id text NOT NULL,
 request_id text NOT NULL,
 period_id text NOT NULL,
 chat_id text NOT NULL,
 model text NOT NULL,
 -- Workspace member the spend counts against, for per-member limits.
 membership_id text,
 estimate_micros bigint NOT NULL CHECK (estimate_micros > 0),
 held_micros bigint NOT NULL CHECK (held_micros >= estimate_micros),
 rate_basis_points bigint NOT NULL CHECK (rate_basis_points > 0),
 actual_micros bigint CHECK (actual_micros >= 0),
 charge_micros bigint CHECK (charge_micros >= 0),
 state text NOT NULL CHECK (state IN ('held','settled','released')),
 created_at bigint NOT NULL,
 expires_at bigint NOT NULL,
 finished_at bigint,
 PRIMARY KEY(account_id,request_id)
);
CREATE INDEX IF NOT EXISTS api_cloud_model_usage_held ON api_cloud_model_usage(period_id,expires_at) WHERE state='held';
DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.api_cloud_model_usage TO %I',schema_name,app_role);
 END IF;
END $grants$;
