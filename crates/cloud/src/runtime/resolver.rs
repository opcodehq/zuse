//! Which workspaces run on the provider controller, and on which adapter.
//!
//! Two questions every runtime path asks, answered in one module so callers
//! stop restating them as raw JSON predicates:
//!
//! - [`Controller::of`]: the controller path of a workspace row, a pure
//!   function of its `provider` string and `request_config`, backed by the
//!   provider manifests.
//! - [`Resolver`]: the live adapter for a workspace (the managed connection
//!   or the account's own provider connection), and the adapters the worker
//!   sweeps (keep-running, machine reconciliation, cost checks).
//!
//! Managed resolution is an in-memory registry lookup. Connection resolution
//! reads the connection row and reuses the adapter cached by
//! `(connection, epoch)` in [`ProviderConnections`], next to the rotate and
//! remove paths that invalidate it.
use crate::{
    error::ApiError,
    provider_connections::ProviderConnections,
    providers::{contract::Provider, manifest, registry::Registry},
};
use serde_json::Value;
use std::sync::Arc;
use zuse_protocol::cloud_computers::ProviderId;

#[cfg(test)]
mod tests;

const NOT_CONFIGURED: &str = "cloud_provider_not_configured";

/// The provider connection a workspace's `request_config` or a build's
/// `settings` names, if any. No connection means the managed connection.
pub fn connection_id(settings: &Value) -> Option<&str> {
    settings["providerConnectionId"].as_str()
}

/// How the provider controller treats a workspace row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Controller<'a> {
    /// On the controller, through our own provider account.
    Managed(ProviderId),
    /// On the controller, naming the account's own provider connection. The
    /// controller does not yet allocate or delete these; callers refuse them.
    Connection {
        provider: ProviderId,
        connection_id: &'a str,
    },
    /// Not on the controller: an unknown provider string, or a row from
    /// before `rustProviderControllerVersion` on a provider whose manifest
    /// does not carry such rows.
    Legacy,
}
impl<'a> Controller<'a> {
    /// The controller path of a workspace row (`provider`, `request_config`).
    pub fn of(row: &'a Value) -> Self {
        let config = &row["request_config"];
        let Some(manifest) = row["provider"].as_str().and_then(manifest::by_name) else {
            return Self::Legacy;
        };
        if !manifest.legacy_controller && config["rustProviderControllerVersion"] != 1 {
            return Self::Legacy;
        }
        match connection_id(config) {
            Some(connection_id) => Self::Connection {
                provider: manifest.id,
                connection_id,
            },
            None => Self::Managed(manifest.id),
        }
    }
    /// The provider, for any row on the controller.
    pub fn provider(self) -> Option<ProviderId> {
        match self {
            Self::Managed(provider) | Self::Connection { provider, .. } => Some(provider),
            Self::Legacy => None,
        }
    }
    /// The provider, only for rows on a managed connection: the paths that
    /// allocate or delete computers refuse everything else, each with its
    /// own code.
    pub fn managed(self) -> Option<ProviderId> {
        match self {
            Self::Managed(provider) => Some(provider),
            _ => None,
        }
    }
    /// Whether the archive recovery capture may run on this row's computer.
    pub fn archive_recovery(self) -> bool {
        self.provider()
            .is_some_and(|provider| manifest::manifest(provider).archive_recovery)
    }
}

/// One adapter the worker's sweeps visit: one per (provider, connection).
/// Today only managed connections, since computers cannot be created on an
/// account's own connection yet.
pub struct Swept {
    pub provider: ProviderId,
    pub adapter: Arc<dyn Provider>,
}

/// Resolves workspaces and sweeps to live adapters. Cheap to build per call.
pub struct Resolver<'a> {
    managed: &'a Registry,
    /// Set only when [`crate::provider_connections::FLAG`] is on.
    connections: Option<&'a ProviderConnections>,
}
impl<'a> Resolver<'a> {
    pub fn new(managed: &'a Registry, connections: Option<&'a ProviderConnections>) -> Self {
        Self {
            managed,
            connections,
        }
    }

    /// The adapter for a workspace row (`account_id`, `provider`,
    /// `request_config`). It does not judge [`Controller`] eligibility; the
    /// paths that queue work have done that.
    ///
    /// A named connection is used only while connections are enabled; it
    /// must belong to the row's account, be ready and be of the row's
    /// provider, and is never replaced by the managed connection. With
    /// connections disabled, refuse the operation even during rollback:
    /// machine identifiers can collide across provider accounts.
    ///
    /// Errors: `cloud_provider_not_configured` (unknown provider or no
    /// managed adapter), the connection codes
    /// `cloud_provider_connection_{not_found,not_ready,mismatch,unavailable}`,
    /// and `cloud_database_unavailable`.
    pub async fn for_workspace(&self, row: &Value) -> Result<Arc<dyn Provider>, ApiError> {
        let not_configured = || ApiError::unavailable(NOT_CONFIGURED);
        let provider = row["provider"]
            .as_str()
            .and_then(manifest::by_name)
            .ok_or_else(not_configured)?
            .id;
        match (connection_id(&row["request_config"]), self.connections) {
            (Some(connection), Some(connections)) => {
                let account = row["account_id"].as_str().unwrap_or_default();
                connections.resolve(account, connection, provider).await
            }
            (Some(_), None) => Err(ApiError::unavailable(
                "cloud_provider_connection_unavailable",
            )),
            (None, _) => self.managed.get(provider).ok_or_else(not_configured),
        }
    }

    /// The adapters the worker's sweeps visit, in provider order.
    pub fn sweep(&self) -> Vec<Swept> {
        self.managed
            .configured_ids()
            .into_iter()
            .filter_map(|provider| {
                Some(Swept {
                    provider,
                    adapter: self.managed.get(provider)?,
                })
            })
            .collect()
    }
}

impl super::RuntimeControl {
    pub(crate) fn resolver<'a>(&'a self, managed: &'a Registry) -> Resolver<'a> {
        Resolver::new(managed, self.provider_connections.as_deref())
    }
}
