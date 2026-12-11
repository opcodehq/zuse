-- A Zapper's worker threads run on their own cloud computers. A link records
-- which coordinator chat hears back; a report row waits for each finished turn
-- until it is posted into that chat, which wakes the coordinator's computer.
CREATE TABLE IF NOT EXISTS zuse_rust_zapper_threads (
 child_workspace text PRIMARY KEY REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE,
 parent_workspace text NOT NULL REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE,
 coordinator_chat text NOT NULL,
 zapper_id text NOT NULL,
 worker_chat text NOT NULL,
 name text NOT NULL,
 initial_delivery text NOT NULL,
 created_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS zuse_rust_zapper_threads_parent ON zuse_rust_zapper_threads(parent_workspace);
CREATE TABLE IF NOT EXISTS zuse_rust_zapper_thread_reports (
 child_workspace text NOT NULL REFERENCES zuse_rust_zapper_threads(child_workspace) ON DELETE CASCADE,
 command_id text NOT NULL,
 state text NOT NULL,
 error_code text,
 created_at bigint NOT NULL,
 attempts integer NOT NULL DEFAULT 0,
 due_at bigint NOT NULL,
 PRIMARY KEY(child_workspace,command_id)
);
CREATE INDEX IF NOT EXISTS zuse_rust_zapper_thread_reports_due ON zuse_rust_zapper_thread_reports(due_at);

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_zapper_threads, %I.zuse_rust_zapper_thread_reports TO %I',schema_name,schema_name,app_role);
 END IF;
END
$grants$;
