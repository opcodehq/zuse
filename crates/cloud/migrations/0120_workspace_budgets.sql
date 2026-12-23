-- Monthly money budgets for a workspace and its members, off until set.
-- Reaching one either only notifies or keeps new turns waiting (`pause`).
-- Spend itself is read from the ledger, model usage and agent usage; only
-- what members' own computers report is stored here.
CREATE TABLE IF NOT EXISTS api_cloud_budgets (
    account_id text PRIMARY KEY,
    revision bigint NOT NULL CHECK (revision > 0),
    limit_micros bigint CHECK (limit_micros BETWEEN 0 AND 1000000000000),
    at_limit text NOT NULL DEFAULT 'notify' CHECK (at_limit IN ('notify','pause')),
    updated_by text NOT NULL,
    updated_at bigint NOT NULL
);
CREATE TABLE IF NOT EXISTS api_cloud_member_budgets (
    account_id text NOT NULL REFERENCES api_cloud_budgets(account_id) ON DELETE CASCADE,
    membership_id text NOT NULL CHECK (length(membership_id) BETWEEN 1 AND 256),
    limit_micros bigint NOT NULL CHECK (limit_micros BETWEEN 0 AND 1000000000000),
    at_limit text NOT NULL DEFAULT 'notify' CHECK (at_limit IN ('notify','pause')),
    PRIMARY KEY (account_id, membership_id)
);
-- A member's estimated spend on one of their own computers in one UTC month,
-- sent only while the workspace has a budget. It never goes down.
CREATE TABLE IF NOT EXISTS api_cloud_local_spend (
    account_id text NOT NULL,
    membership_id text NOT NULL CHECK (length(membership_id) BETWEEN 1 AND 256),
    month text NOT NULL CHECK (month ~ '^[0-9]{4}-[0-9]{2}$'),
    device_id text NOT NULL CHECK (length(device_id) BETWEEN 1 AND 256),
    spent_micros bigint NOT NULL CHECK (spent_micros >= 0),
    updated_at bigint NOT NULL,
    PRIMARY KEY (account_id, month, membership_id, device_id)
);
DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.api_cloud_budgets, %I.api_cloud_member_budgets, %I.api_cloud_local_spend TO %I',schema_name,schema_name,schema_name,app_role);
 END IF;
END $grants$;
