//! Private cloud application preview provisioning. Connector credentials stay in the runtime.
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProvisionRequest {
    pub services: Vec<ServiceRequest>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceRequest {
    pub id: String,
    pub name: String,
    /// Dedicated loopback ingress listener owned by the preview runtime.
    pub port: u16,
    #[serde(default)]
    pub app_port: u16,
    #[serde(default)]
    pub active_at: Option<i64>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvisionResponse {
    pub services: Vec<ServiceGrant>,
    pub lease_expires_at: i64,
}
// Deliberately no Debug: connector credentials must never enter diagnostics.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceGrant {
    pub id: String,
    pub url: String,
    pub connector_token: String,
    #[serde(default)]
    pub access: Option<AccessScope>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccessScope {
    pub subjects: Vec<String>,
    pub audience: String,
    pub issuer: String,
}

/// One DNS label keeps wildcard TLS coverage while retaining the full workspace ID.
pub fn hostname_label(workspace: &str, route: &str) -> Option<String> {
    let id = workspace.strip_prefix("workspace_")?;
    let hex = |s: &str, len| {
        s.len() == len
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    (hex(id, 32) && hex(route, 16)).then(|| format!("workspace-{id}-{route}"))
}

/// A locator only: callers must still authorize access to the returned workspace.
pub fn workspace_from_hostname(hostname: &str, domain: &str) -> Option<String> {
    let label = hostname.strip_suffix(&format!(".{domain}"))?;
    let (id, route) = label.strip_prefix("workspace-")?.split_once('-')?;
    let workspace = format!("workspace_{id}");
    (hostname_label(&workspace, route)?.as_str() == label).then_some(workspace)
}

#[cfg(test)]
mod hostname_tests {
    use super::*;

    #[test]
    fn workspace_identity_round_trips_in_one_dns_label() {
        let workspace = "workspace_0123456789abcdef0123456789abcdef";
        let label = hostname_label(workspace, "0123456789abcdef").unwrap();
        assert!(label.len() <= 63);
        assert!(!label.contains('.'));
        assert_eq!(
            workspace_from_hostname(&format!("{label}.example.net"), "example.net").as_deref(),
            Some(workspace)
        );
        assert_ne!(Some(label), hostname_label(workspace, "abcdef0123456789"));
    }

    #[test]
    fn rejects_other_domains_and_malformed_machine_identifiers() {
        let label = "workspace-0123456789abcdef0123456789abcdef-0123456789abcdef";
        for host in [
            format!("{label}.evil.example"),
            format!("{label}.example.net.evil.example"),
            format!("extra.{label}.example.net"),
            format!("{label}.example.net:443"),
        ] {
            assert!(workspace_from_hostname(&host, "example.net").is_none());
        }
        assert!(hostname_label("workspace_short", "0123456789abcdef").is_none());
        assert!(
            hostname_label("workspace_0123456789abcdef0123456789abcdef", "not-a-route").is_none()
        );
    }
}
