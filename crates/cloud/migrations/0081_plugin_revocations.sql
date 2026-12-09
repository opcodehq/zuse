-- Keep the executor reference until the executor acknowledges revocation.
CREATE TABLE IF NOT EXISTS zuse_plugin_revocations (
    tenant_id text NOT NULL,
    connection_id text NOT NULL,
    credential_tenant text NOT NULL,
    executor_ref text,
    retry_at bigint NOT NULL,
    PRIMARY KEY (tenant_id, connection_id)
);
CREATE INDEX IF NOT EXISTS zuse_plugin_revocations_due
    ON zuse_plugin_revocations (retry_at, tenant_id, connection_id);
DO $grants$
DECLARE app_role text := 'zuse_cloud_' || split_part(current_schema(), '_', 2);
BEGIN
    IF current_schema() IN ('zuse_staging', 'zuse_production')
       AND EXISTS (SELECT FROM pg_roles WHERE rolname=app_role) THEN
        EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON zuse_plugin_revocations TO %I', app_role);
    END IF;
END $grants$;
