//! Hosted control plane. Runtime history stays with the execution engine.
/// Tests that need the literal `zuse_staging` schema (the code checks for
/// it) take turns: one holds this while it recreates and uses the schema.
#[cfg(test)]
pub(crate) static STAGING_SCHEMA_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
#[cfg(test)]
pub(crate) async fn reset_staging_test_schema(admin: &sqlx::PgPool) {
    sqlx::raw_sql(
        r#"DROP SCHEMA IF EXISTS zuse_staging CASCADE;
           DO $cleanup$ BEGIN
             IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'zuse_cloud_staging') THEN
               DROP OWNED BY zuse_cloud_staging;
               DROP ROLE zuse_cloud_staging;
             END IF;
           END $cleanup$;
           CREATE SCHEMA zuse_staging;"#,
    )
    .execute(admin)
    .await
    .unwrap();
}

/// Names the TLS library every connection of this process uses. Two are linked
/// into the server, and rustls panics on the first `wss://` dial that has to
/// choose between them.
pub fn choose_tls_provider() {
    // Err means the process already chose one.
    let _ = tokio_rustls::rustls::crypto::ring::default_provider().install_default();
}

pub mod access;
pub mod access_policy;
pub mod account_deletion;
pub mod archive;
pub mod auth;
pub mod computers;
pub mod config;
pub mod connections;
pub mod crypto;
pub mod db;
pub mod device_proof;
pub mod devices;
pub mod drive;
pub mod error;
pub mod events;
pub mod harness_bundles;
pub mod host_link;
pub(crate) mod intern_chat;
pub mod jobs;
#[cfg(feature = "local-acceptance")]
pub mod local_acceptance;
pub mod managed_bases;
pub mod model_catalog;
pub mod project_caches;
pub mod providers;
pub mod routes;
pub mod runtime;
pub mod runtime_releases;
pub mod shared_chats;
pub mod store;
pub mod tickets;
pub mod tunnels;

pub const REFERENCE_COMMIT: &str = "2016cf4f0cc240e6797916dd5cab1d8bebab89ae";

pub mod gateway;

pub mod billing;
pub mod boundless;
pub mod certification;

pub mod objects;
pub mod transcript;

pub mod phone_progress;
pub mod phone_relay;
pub mod phones;
pub mod projects;
pub mod provider_connections;

pub mod github;

pub mod images;
pub mod inference;

pub mod discord;
#[cfg(feature = "hosted-browser")]
pub mod hosted_browser;
pub mod personal_migration;
pub mod plugins;
pub mod slack;
