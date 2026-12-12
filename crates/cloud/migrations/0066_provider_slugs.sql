-- Provider ids are slugs validated in Rust against the provider plugins, so a
-- new provider needs no migration. Drops every CHECK that lists provider
-- names; the names are the ones PostgreSQL generated for the original inline
-- CHECKs (and the ones 0033 re-added). Project cache tables come from an
-- optional migration, and the provider connection table is legacy, so absent
-- tables are skipped.
ALTER TABLE IF EXISTS cloud_managed_bases DROP CONSTRAINT IF EXISTS cloud_managed_bases_provider_check;
ALTER TABLE IF EXISTS cloud_computers DROP CONSTRAINT IF EXISTS cloud_computers_provider_check;
ALTER TABLE IF EXISTS zuse_rust_computer_recreations DROP CONSTRAINT IF EXISTS zuse_rust_computer_recreations_provider_id_check;
ALTER TABLE IF EXISTS cloud_project_cache_capabilities DROP CONSTRAINT IF EXISTS cloud_project_cache_capabilities_provider_check;
ALTER TABLE IF EXISTS zuse_rust_project_cache_entries DROP CONSTRAINT IF EXISTS zuse_rust_project_cache_entries_provider_check;
ALTER TABLE IF EXISTS zuse_rust_project_cache_operations DROP CONSTRAINT IF EXISTS zuse_rust_project_cache_operations_provider_check;
ALTER TABLE IF EXISTS api_cloud_provider_connections DROP CONSTRAINT IF EXISTS cloud_provider_connection_provider;
