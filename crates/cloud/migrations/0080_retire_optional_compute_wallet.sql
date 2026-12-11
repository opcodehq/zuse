-- Reconcile the wallet retirement after either order of the managed and optional installs.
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
