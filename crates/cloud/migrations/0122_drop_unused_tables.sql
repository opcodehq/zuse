-- Tables no code has read or written since the server they were made for was
-- replaced. Every one is named, and nothing cascades: if something still
-- depends on a table here, the migration fails instead of taking it along.
-- `cloud_tasks` and `cloud_computers` go in a later migration, because the
-- server released before this one still looks a machine up in the latter.
DROP TABLE IF EXISTS
 api_agent_activity,
 api_api_keys,
 api_api_webhook_deliveries,
 api_api_webhooks,
 api_cloud_catalog_changes,
 api_cloud_catalog_heads,
 api_cloud_github_users,
 api_cloud_provider_connections,
 api_cloud_workspace_usage,
 api_master_ownership,
 api_model_connection_leases,
 api_model_connections,
 api_organization_domain_enrollments,
 api_organization_domains,
 api_platform_costs,
 api_provider_event_deliveries,
 api_provider_lifecycle_pairs,
 api_provider_statement_totals,
 api_slack_sessions,
 api_slack_state,
 api_stripe_subscription_migrations,
 api_workspace_settings,
 cloud_events,
 cloud_messages,
 cloud_operations,
 cloud_outbox,
 cloud_tool_results,
 zuse_rust_computer_comparisons,
 zuse_rust_computer_rollout,
 zuse_rust_computer_steps,
 zuse_rust_computer_switch,
 zuse_rust_computers;
