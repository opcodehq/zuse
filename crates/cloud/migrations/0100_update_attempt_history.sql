-- Attempts outlive the latest-offer slot. Refreshing an offer is not progress.
CREATE TABLE zuse_rust_update_attempts (
 workspace_id text NOT NULL REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE,
 component text NOT NULL,
 update_id text NOT NULL,
 target_sha256 text NOT NULL,
 state text NOT NULL,
 bytes_downloaded bigint NOT NULL DEFAULT 0,
 phase integer NOT NULL DEFAULT 0,
 progress_at bigint NOT NULL,
 deadline_at bigint NOT NULL,
 created_at bigint NOT NULL,
 error_code text,
 failure_counted boolean NOT NULL DEFAULT false,
 PRIMARY KEY(workspace_id,component,update_id)
);
CREATE INDEX zuse_update_attempt_deadlines ON zuse_rust_update_attempts(deadline_at) WHERE state='in-flight';
DO $install$
DECLARE schema_name text:=current_schema();
BEGIN
 EXECUTE format($definition$
CREATE FUNCTION %I.zuse_record_update_attempt() RETURNS trigger LANGUAGE plpgsql SET search_path = pg_catalog, %I AS $function$
DECLARE part text; status text; started bigint;
BEGIN
 part := CASE WHEN TG_TABLE_NAME='zuse_rust_runtime_updates' THEN 'runtime' ELSE to_jsonb(NEW)->>'agent' END;
 status := CASE WHEN NEW.state IN ('pending','downloading','offered') THEN 'in-flight'
                WHEN NEW.error_code IN ('runtime_update_timed_out','harness_update_timed_out') THEN 'expired'
                ELSE NEW.state END;
 started := COALESCE(NEW.offered_at,NEW.created_at);
 INSERT INTO %I.zuse_rust_update_attempts(workspace_id,component,update_id,target_sha256,state,progress_at,deadline_at,created_at,error_code)
 VALUES(NEW.workspace_id,part,NEW.update_id,NEW.target_sha256,status,started,started+1800000,started,NEW.error_code)
 ON CONFLICT(workspace_id,component,update_id) DO UPDATE SET
 state=CASE WHEN EXCLUDED.state='in-flight' THEN zuse_rust_update_attempts.state ELSE EXCLUDED.state END,
 error_code=CASE WHEN EXCLUDED.state='in-flight' THEN zuse_rust_update_attempts.error_code ELSE EXCLUDED.error_code END;
 RETURN NEW;
END $function$;
$definition$,schema_name,schema_name,schema_name);
END $install$;
CREATE TRIGGER zuse_runtime_attempt_history AFTER INSERT OR UPDATE ON zuse_rust_runtime_updates FOR EACH ROW EXECUTE FUNCTION zuse_record_update_attempt();
CREATE TRIGGER zuse_harness_attempt_history AFTER INSERT OR UPDATE ON zuse_rust_harness_updates FOR EACH ROW EXECUTE FUNCTION zuse_record_update_attempt();
-- Backfill existing attempts without granting another deadline on deployment.
UPDATE zuse_rust_runtime_updates SET updated_at=updated_at;
UPDATE zuse_rust_harness_updates SET updated_at=updated_at;
-- Existing explicit attestations already consumed the legacy failure budget.
UPDATE zuse_rust_update_attempts SET failure_counted=true WHERE state IN ('failed','rolled-back') AND error_code IS DISTINCT FROM 'runtime_update_timed_out' AND error_code IS DISTINCT FROM 'harness_update_timed_out';
DO $grants$
DECLARE app_role text := CASE current_schema() WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
BEGIN
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON zuse_rust_update_attempts TO %I',app_role);
 END IF;
END $grants$;
