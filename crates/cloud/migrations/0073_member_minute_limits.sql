-- Workspaces share one machine-minute plan. Owners, admins and billing members
-- may limit how many machine minutes each member uses per billing period:
-- off by default, a workspace-wide default per member, and per-member
-- overrides (an override with NULL minutes means no limit for that member).
CREATE TABLE IF NOT EXISTS api_cloud_member_limit_policies (
    account_id text PRIMARY KEY,
    revision bigint NOT NULL CHECK (revision > 0),
    default_machine_minutes bigint CHECK (default_machine_minutes BETWEEN 0 AND 10000000),
    updated_by text NOT NULL,
    updated_at bigint NOT NULL
);
CREATE TABLE IF NOT EXISTS api_cloud_member_limits (
    account_id text NOT NULL REFERENCES api_cloud_member_limit_policies(account_id) ON DELETE CASCADE,
    membership_id text NOT NULL CHECK (length(membership_id) BETWEEN 1 AND 256),
    machine_minutes bigint CHECK (machine_minutes BETWEEN 0 AND 10000000),
    PRIMARY KEY (account_id, membership_id)
);

-- Machine time each member's computers used in a period, valued like the
-- period's ledger (credit micros at the list rate). `held` is recomputed when
-- usage settles or the limits change; it pauses only that member's computers.
CREATE TABLE IF NOT EXISTS api_cloud_member_usage (
    period_id text NOT NULL REFERENCES api_cloud_billing_periods(period_id),
    membership_id text NOT NULL,
    account_id text NOT NULL,
    used_micros bigint NOT NULL DEFAULT 0 CHECK (used_micros >= 0),
    held boolean NOT NULL DEFAULT false,
    updated_at bigint NOT NULL,
    PRIMARY KEY (period_id, membership_id)
);
CREATE INDEX IF NOT EXISTS api_cloud_member_usage_held_idx
  ON api_cloud_member_usage (period_id, membership_id) WHERE held;

-- Wake the runtime worker when a member hold turns on (same hint as 0054).
DROP TRIGGER IF EXISTS zuse_cloud_member_hold_wake ON api_cloud_member_usage;
CREATE TRIGGER zuse_cloud_member_hold_wake
AFTER UPDATE OF held ON api_cloud_member_usage
FOR EACH ROW WHEN (NEW.held AND NOT COALESCE(OLD.held, false))
EXECUTE FUNCTION zuse_cloud_notify_work('idle_sleep');
DROP TRIGGER IF EXISTS zuse_cloud_member_hold_insert_wake ON api_cloud_member_usage;
CREATE TRIGGER zuse_cloud_member_hold_insert_wake
AFTER INSERT ON api_cloud_member_usage
FOR EACH ROW WHEN (NEW.held)
EXECUTE FUNCTION zuse_cloud_notify_work('idle_sleep');

-- The original $40 plan and its shared credit wallet for compute are gone.
-- Drop what only served them when an operator had installed it (optional
-- migrations 0033, 0047 and the automatic reload tables of 0059).
DROP TRIGGER IF EXISTS zuse_cloud_billing_hold_wake ON api_cloud_billing_periods;
DROP TABLE IF EXISTS zuse_brokeboy_compute_charges;
DROP TABLE IF EXISTS zuse_brokeboy_reload_attempts;
DROP TABLE IF EXISTS zuse_brokeboy_auto_reload;
ALTER TABLE api_cloud_billing_periods DROP COLUMN IF EXISTS shared_credit_hold;
ALTER TABLE api_cloud_billing_periods DROP COLUMN IF EXISTS shared_credit_account;

-- Negotiated agreements include machine minutes per month instead of credits,
-- at the list rate ($20 buys 33,600 machine minutes).
DO $agreements$
BEGIN
 IF to_regclass('zuse_brokeboy_agreement_terms') IS NOT NULL THEN
  UPDATE zuse_brokeboy_agreement_terms
     SET terms = (terms - 'includedCreditsMicros' - 'creditReset')
       || jsonb_build_object('includedMachineMinutes',
            round(COALESCE((terms->>'includedCreditsMicros')::numeric, 0) * 33600 / 20000000)::bigint)
   WHERE terms ? 'includedCreditsMicros';
  DELETE FROM zuse_brokeboy_workspace_agreements WHERE plan_id = 'cloud-workspace-standard-v1';
  DELETE FROM zuse_brokeboy_agreement_terms WHERE plan_id = 'cloud-workspace-standard-v1';
 END IF;
END $agreements$;

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.api_cloud_member_limit_policies TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.api_cloud_member_limits TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.api_cloud_member_usage TO %I',schema_name,app_role);
 END IF;
END $grants$;
