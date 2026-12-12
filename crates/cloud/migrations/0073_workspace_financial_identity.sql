-- Host ownership can change; processor and Brokeboy customer identities cannot.
CREATE TABLE zuse_brokeboy_financial_bindings (
 workspace_owner text PRIMARY KEY,
 financial_owner text NOT NULL UNIQUE,
 creator_membership_id text NOT NULL,
 idempotency_key text NOT NULL UNIQUE,
 reason text NOT NULL,
 created_at bigint NOT NULL
);
-- Ownership rekey is one transaction, including dependent host request journals.
ALTER TABLE zuse_brokeboy_model_requests ALTER CONSTRAINT zuse_brokeboy_model_requests_account_id_fkey DEFERRABLE INITIALLY DEFERRED;
ALTER TABLE zuse_brokeboy_checkout_requests ALTER CONSTRAINT zuse_brokeboy_checkout_requests_account_id_fkey DEFERRABLE INITIALLY DEFERRED;
ALTER TABLE IF EXISTS zuse_brokeboy_compute_charges ALTER CONSTRAINT zuse_brokeboy_compute_charges_account_id_fkey DEFERRABLE INITIALLY DEFERRED;
