-- Which campaign link brought an account that paid (crates/cloud/src/billing/campaigns.rs).
--
-- `offer_id` is what they first bought and `first_paid_at` when they first paid
-- for a plan, so the $1 week alone leaves it NULL. Labels only: no click ids.
CREATE TABLE IF NOT EXISTS zuse_rust_signup_campaigns (
    checkout_id text PRIMARY KEY,
    account_id text NOT NULL,
    offer_id text NOT NULL,
    source text NOT NULL,
    medium text,
    campaign text,
    content text,
    clicked_at bigint NOT NULL,
    subscribed_at bigint NOT NULL,
    first_paid_at bigint
);
CREATE INDEX IF NOT EXISTS zuse_rust_signup_campaigns_account
  ON zuse_rust_signup_campaigns (account_id);

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_signup_campaigns TO %I',schema_name,app_role);
 END IF;
END $grants$;
