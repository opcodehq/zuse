-- Immutable terms and append-only workspace assignments. No financial balances move here.
CREATE TABLE zuse_brokeboy_agreement_terms (
 plan_id text PRIMARY KEY,
 terms jsonb NOT NULL,
 created_at bigint NOT NULL
);
CREATE TABLE zuse_brokeboy_workspace_agreements (
 account_id text NOT NULL,
 revision bigint NOT NULL CHECK(revision > 0),
 plan_id text NOT NULL REFERENCES zuse_brokeboy_agreement_terms(plan_id),
 effective_at bigint NOT NULL CHECK(effective_at >= 0),
 ends_at bigint CHECK(ends_at > effective_at),
 idempotency_key text NOT NULL,
 request jsonb NOT NULL,
 reason text NOT NULL,
 created_at bigint NOT NULL,
 PRIMARY KEY(account_id,revision),
 UNIQUE(account_id,idempotency_key),
 UNIQUE(account_id,effective_at)
);
CREATE INDEX zuse_brokeboy_workspace_agreement_effective ON zuse_brokeboy_workspace_agreements(account_id,effective_at DESC);

-- Single resumable processor change per billing owner; different intents cannot race.
CREATE TABLE zuse_brokeboy_agreement_changes (
 account_id text PRIMARY KEY,
 request jsonb NOT NULL,
 created_at bigint NOT NULL
);
