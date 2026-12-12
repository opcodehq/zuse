-- An account's own provider account ("bring your own cloud"). The config is
-- sealed with the server key under provider-connection:{account}:{id}:{epoch}
-- and opened only by the worker; public_config holds what clients may see
-- (non-secret values and which secret fields are set). Rotating bumps epoch;
-- removing sets revoked and drops the sealed config. Verification is leased
-- on the row itself.
CREATE TABLE IF NOT EXISTS zuse_rust_provider_connections (
 connection_id text PRIMARY KEY,
 account_id text NOT NULL,
 provider text NOT NULL,
 label text NOT NULL,
 sealed_config text,
 public_config jsonb NOT NULL,
 epoch bigint NOT NULL,
 status text NOT NULL CHECK(status IN ('verifying','ready','failed','revoked')),
 failure_code text,
 verified_at bigint,
 due_at bigint NOT NULL,
 attempts integer NOT NULL DEFAULT 0,
 lease_id text,
 lease_expires_at bigint,
 created_at bigint NOT NULL,
 updated_at bigint NOT NULL,
 CHECK((status='revoked')=(sealed_config IS NULL))
);
CREATE INDEX IF NOT EXISTS zuse_rust_provider_connections_account ON zuse_rust_provider_connections(account_id,created_at) WHERE status<>'revoked';
CREATE INDEX IF NOT EXISTS zuse_rust_provider_connections_verifying ON zuse_rust_provider_connections(due_at) WHERE status='verifying';

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_provider_connections TO %I',schema_name,app_role);
 END IF;
END
$grants$;
