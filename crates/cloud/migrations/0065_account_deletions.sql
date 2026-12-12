-- A person's request to delete their account. The row is written before the
-- request is acknowledged; a background pass then removes what the account
-- owns and sets completed_at. `done` lists the steps at other services that
-- never need repeating.
CREATE TABLE IF NOT EXISTS zuse_rust_account_deletions (
 account_id text PRIMARY KEY CHECK(account_id <> '' AND account_id NOT LIKE 'organization:%'),
 requested_at bigint NOT NULL,
 next_attempt_at bigint NOT NULL,
 attempts bigint NOT NULL DEFAULT 0,
 done text[] NOT NULL DEFAULT '{}',
 waiting_on text,
 last_error_code text,
 completed_at bigint
);
CREATE INDEX IF NOT EXISTS zuse_rust_account_deletions_due ON zuse_rust_account_deletions(next_attempt_at) WHERE completed_at IS NULL;

DO $grants$
DECLARE schema_name text := current_schema(); app_role text; name text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NULL OR NOT EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN RETURN; END IF;
 EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_account_deletions TO %I',schema_name,app_role);
 -- Everything an account deletion removes rows from.
 FOREACH name IN ARRAY ARRAY[
  'api_agent_activity','api_api_keys','api_api_webhook_deliveries','api_api_webhooks','api_bridge_computers','api_bridge_request_ids','api_bridge_tasks',
  'api_cloud_auth_authorities','api_cloud_catalog_changes','api_cloud_catalog_heads','api_cloud_github_installations','api_cloud_github_users',
  'api_cloud_provider_connections','api_cloud_snapshot_leases','api_cloud_workspace_api_messages','api_cloud_workspace_launch_intents','api_devices',
  'api_environment_credentials','api_environments','api_github_enrollments','api_github_identities','api_link_challenges','api_master_ownership',
  'api_model_connection_leases','api_model_connections','api_organization_domain_enrollments','api_slack_installations','api_slack_members','api_slack_sessions',
  'api_workspace_settings','cloud_agent_connections','cloud_auth_operations','cloud_computers','cloud_environment_versions','cloud_events','cloud_machine_images',
  'cloud_machine_setup_proposals','cloud_machine_versions','cloud_messages','cloud_operations','cloud_outbox','cloud_tasks','cloud_tool_results',
  'zuse_cloud_agent_usage_sessions','zuse_plugin_attempts','zuse_rust_account_event_cursors','zuse_rust_account_event_outbox','zuse_rust_account_event_summaries',
  'zuse_rust_account_events','zuse_rust_automation_events','zuse_rust_automation_ingress','zuse_rust_automation_launch_cancellations','zuse_rust_automation_outbox',
  'zuse_rust_automation_registrations','zuse_rust_chat_handoffs','zuse_rust_computer_recreations','zuse_rust_credential_rotations','zuse_rust_github_installations',
  'zuse_rust_github_operations','zuse_rust_github_scopes','zuse_rust_github_users','zuse_rust_image_operations','zuse_rust_harness_bindings','zuse_rust_harness_update_failures','zuse_rust_harness_updates','zuse_rust_project_cache_entries','zuse_rust_project_cache_operations',
  'zuse_rust_project_preparation_keys','zuse_rust_project_preparation_requests','zuse_rust_provider_grant_receipts','zuse_rust_pull_request_inbox','zuse_rust_pull_request_mentions',
  'zuse_rust_pull_request_owners','zuse_rust_runtime_repairs','zuse_rust_runtime_update_failures','zuse_rust_runtime_updates','zuse_rust_slack_links','zuse_rust_slack_members','zuse_rust_slack_pending','zuse_rust_slack_threads','zuse_rust_workload_secrets'
 ] LOOP
  IF to_regclass(format('%I.%I',schema_name,name)) IS NOT NULL THEN
   EXECUTE format('GRANT SELECT,DELETE ON TABLE %I.%I TO %I',schema_name,name,app_role);
  END IF;
 END LOOP;
END $grants$;
