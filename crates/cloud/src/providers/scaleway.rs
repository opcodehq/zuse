//! Scaleway dedicated Apple silicon control plane.
//!
//! Servers have a minimum lease and cannot hibernate through this API. This
//! client is registered separately from managed-workspace readiness: a macOS
//! runtime must be installed and certified before users can create workspaces.
//! API contract: scaleway-sdk-go/api/applesilicon/v1alpha1.
use super::{ProviderError, transport::Rest};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub struct Scaleway {
    rest: Rest,
    project: String,
    zone: String,
}

/// Connection metadata deliberately excludes sudo passwords and VNC credentials.
/// SSH readiness must be checked separately from provider delivery.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub project_id: String,
    #[serde(rename = "type")]
    pub server_type: String,
    pub status: String,
    pub delivered: bool,
    pub ip: Option<String>,
    pub ssh_username: String,
    pub deletable_at: Option<String>,
    pub deletion_scheduled: bool,
}
impl Server {
    pub fn delivered(&self) -> bool {
        self.delivered && self.status == "ready" && self.ip.is_some()
    }
}

fn uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok()
}

impl Scaleway {
    pub fn new(secret: String, project: String, zone: String) -> Result<Self, ProviderError> {
        if !uuid(&project) || !matches!(zone.as_str(), "fr-par-1" | "fr-par-3") {
            return Err(ProviderError::Rejected);
        }
        Ok(Self {
            rest: Rest::new(
                "https://api.scaleway.com/apple-silicon/v1alpha1/zones",
                secret,
                "X-Auth-Token",
                false,
            )?,
            project,
            zone,
        })
    }

    pub async fn server_types(&self) -> Result<Value, ProviderError> {
        self.call(Method::GET, &["server-types"], None).await
    }

    async fn call(
        &self,
        method: Method,
        parts: &[&str],
        body: Option<&Value>,
    ) -> Result<Value, ProviderError> {
        let mut segments = vec![self.zone.as_str()];
        segments.extend_from_slice(parts);
        self.rest
            .request(method, self.rest.route(&segments)?, body, None, None)
            .await
    }

    fn owned(&self, value: Value) -> Result<Server, ProviderError> {
        let server: Server =
            serde_json::from_value(value).map_err(|_| ProviderError::InvalidResponse)?;
        if !uuid(&server.id) || server.project_id != self.project {
            return Err(ProviderError::Rejected);
        }
        Ok(server)
    }

    pub async fn inspect(&self, id: &str) -> Result<Option<Server>, ProviderError> {
        if !uuid(id) {
            return Err(ProviderError::Rejected);
        }
        match self.call(Method::GET, &["servers", id], None).await {
            Ok(value) => self.owned(value).map(Some),
            Err(ProviderError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Exhaust every page before treating a name as absent. Duplicate names are
    /// ambiguous and must be reconciled by ID instead of selecting one.
    pub async fn find(&self, name: &str) -> Result<Option<Server>, ProviderError> {
        let mut found = None;
        let mut seen = std::collections::BTreeSet::new();
        for page in 1..=1000 {
            let mut url = self.rest.route(&[&self.zone, "servers"])?;
            url.query_pairs_mut()
                .append_pair("project_id", &self.project)
                .append_pair("page_size", "100")
                .append_pair("page", &page.to_string());
            let value = self
                .rest
                .request(Method::GET, url, None, None, None)
                .await?;
            let servers = value["servers"]
                .as_array()
                .ok_or(ProviderError::InvalidResponse)?;
            let total = value["total_count"]
                .as_u64()
                .ok_or(ProviderError::InvalidResponse)?;
            for value in servers {
                let server = self.owned(value.clone())?;
                if !seen.insert(server.id.clone()) {
                    return Err(ProviderError::Conflict);
                }
                if server.name == name && found.replace(server).is_some() {
                    return Err(ProviderError::Conflict);
                }
            }
            if seen.len() as u64 >= total {
                return Ok(found);
            }
            if servers.is_empty() {
                return Err(ProviderError::InvalidResponse);
            }
        }
        Err(ProviderError::InvalidResponse)
    }

    /// A paid, non-idempotent mutation. Call once per durable allocation intent.
    /// After OutcomeUnknown, reconcile using find; never blindly retry create.
    /// The caller must serialize allocation intents for this workspace name.
    pub async fn create(
        &self,
        name: &str,
        server_type: &str,
        os: Option<&str>,
    ) -> Result<Server, ProviderError> {
        if !name.starts_with("zuse-")
            || name.len() > 63
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !matches!(
                server_type,
                "M1-M" | "M2-M" | "M2-L" | "M4-S" | "M4-M" | "M4-XL"
            )
            || os.is_some_and(|id| !uuid(id))
        {
            return Err(ProviderError::Rejected);
        }
        if self.find(name).await?.is_some() {
            return Err(ProviderError::Conflict);
        }
        let mut body = json!({
            "name": name, "type": server_type, "project_id": self.project,
            "commitment_type": "duration_24h", "enable_vpc": false
        });
        if let Some(os) = os {
            body["os_id"] = json!(os);
        }
        let value = self.call(Method::POST, &["servers"], Some(&body)).await?;
        self.owned(value).map_err(|_| ProviderError::OutcomeUnknown)
    }

    /// Schedule release at the provider's earliest permitted deletion time.
    /// The worker must continue inspecting until a 404 confirms deletion.
    pub async fn schedule_delete(&self, id: &str) -> Result<Server, ProviderError> {
        self.inspect(id).await?.ok_or(ProviderError::NotFound)?;
        self.owned(
            self.call(
                Method::PATCH,
                &["servers", id],
                Some(&json!({"schedule_deletion": true})),
            )
            .await?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bootstrap_requires_verified_arm64_macos_and_retains_verified_bytes() {
        use sha2::{Digest, Sha256};
        let file = tempfile::NamedTempFile::new().unwrap();
        let binary = [0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1];
        std::fs::write(file.path(), binary).unwrap();
        let make = || {
            WorkspaceMac::new(
                Scaleway::new(
                    "secret".into(),
                    "00000000-0000-4000-8000-000000000001".into(),
                    "fr-par-1".into(),
                )
                .unwrap(),
                file.path().into(),
                file.path().into(),
            )
            .unwrap()
        };
        assert!(
            make()
                .with_bootstrap(file.path().into(), &"0".repeat(64))
                .is_err()
        );
        let hash = format!("{:x}", Sha256::digest(binary));
        let mac = make().with_bootstrap(file.path().into(), &hash).unwrap();
        std::fs::write(file.path(), b"replaced").unwrap();
        assert_eq!(mac.bootstrap.as_ref().unwrap().as_ref(), binary);
    }

    #[tokio::test]
    async fn allocation_reconciles_names_before_a_paid_create() {
        use axum::{Json, Router, extract::Query, http::HeaderMap, routing::get};
        use std::collections::HashMap;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let mut client = Scaleway::new(
            "secret".into(),
            "00000000-0000-4000-8000-000000000001".into(),
            "fr-par-1".into(),
        )
        .unwrap();
        client.rest.test_endpoint(base);
        let app = Router::new().route("/fr-par-1/servers", get(
            |headers: HeaderMap, Query(query): Query<HashMap<String, String>>| async move {
                assert_eq!(headers["x-auth-token"], "secret");
                assert_eq!(query["project_id"], "00000000-0000-4000-8000-000000000001");
                assert_eq!(query["page_size"], "100");
                let page = query["page"].parse::<usize>().unwrap();
                assert!(page <= 2);
                Json(json!({"total_count": 2, "servers": [{
                    "id": format!("00000000-0000-4000-8000-{:012}", page + 1),
                    "project_id": query["project_id"], "name": if page == 2 { "zuse-test" } else { "other" },
                    "type": "M4-S", "status": "ready", "delivered": true,
                    "ip": "192.0.2.1", "ssh_username": "m1", "deletion_scheduled": false
                }]}))
            }));
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let task = tokio_util::task::AbortOnDropHandle::new(task);
        let server = client.find("zuse-test").await.unwrap().unwrap();
        assert_eq!(server.id, "00000000-0000-4000-8000-000000000003");
        assert!(matches!(
            client.create("zuse-test", "M4-S", None).await,
            Err(ProviderError::Conflict)
        ));
        drop(task);
    }

    #[test]
    fn metadata_excludes_provider_credentials_and_checks_ownership() {
        let client = Scaleway::new(
            "secret".into(),
            "00000000-0000-4000-8000-000000000001".into(),
            "fr-par-1".into(),
        )
        .unwrap();
        let value = json!({
            "id": "00000000-0000-4000-8000-000000000002",
            "project_id": client.project, "name": "zuse-test", "type": "M4-S",
            "status": "ready", "delivered": true, "ip": "192.0.2.1",
            "ssh_username": "m1", "deletion_scheduled": false,
            "sudo_password": "never serialize", "vnc_url": "vnc://private"
        });
        let server = client.owned(value.clone()).unwrap();
        assert!(server.delivered());
        let serialized = serde_json::to_string(&server).unwrap();
        assert!(!serialized.contains("never serialize"));
        assert!(!serialized.contains("vnc://"));
        let mut foreign = value;
        foreign["project_id"] = json!("00000000-0000-4000-8000-000000000003");
        assert!(matches!(
            client.owned(foreign),
            Err(ProviderError::Rejected)
        ));
    }
}

/// Workspace transport for a prepared dedicated Mac. SSH trusts only an
/// operator-provisioned known_hosts file; provider responses cannot enroll keys.
pub struct WorkspaceMac {
    pub api: Scaleway,
    key: std::path::PathBuf,
    known_hosts: std::path::PathBuf,
    bootstrap: Option<std::sync::Arc<[u8]>>,
}
impl WorkspaceMac {
    pub fn new(
        api: Scaleway,
        key: std::path::PathBuf,
        known_hosts: std::path::PathBuf,
    ) -> Result<Self, ProviderError> {
        if !key.is_absolute()
            || !known_hosts.is_absolute()
            || !key.is_file()
            || !known_hosts.is_file()
        {
            return Err(ProviderError::Rejected);
        }
        Ok(Self {
            api,
            key,
            known_hosts,
            bootstrap: None,
        })
    }

    /// The operator supplies an already verified macOS arm64 release binary.
    /// Hash it here before any remote mutation and retain its immutable bytes.
    pub fn with_bootstrap(
        mut self,
        path: std::path::PathBuf,
        sha256: &str,
    ) -> Result<Self, ProviderError> {
        use sha2::{Digest, Sha256};
        let bytes = std::fs::read(&path).map_err(|_| ProviderError::Rejected)?;
        if bytes.len() > 256 * 1024 * 1024
            || format!("{:x}", Sha256::digest(&bytes)) != sha256
            || bytes.get(..4) != Some(&[0xcf, 0xfa, 0xed, 0xfe])
            || bytes.get(4..8) != Some(&[12, 0, 0, 1])
        {
            return Err(ProviderError::Rejected);
        }
        self.bootstrap = Some(bytes.into());
        Ok(self)
    }

    async fn prepare(&self, id: &str) -> Result<bool, ProviderError> {
        use super::contract::Provider;
        let Some(binary) = &self.bootstrap else {
            return Ok(false);
        };
        let directory = self
            .ssh(id, "umask 077; mktemp -d /tmp/zuse-macos.XXXXXXXX\n")
            .await?;
        if directory.exit_code != 0 {
            return Err(ProviderError::Rejected);
        }
        let directory = std::str::from_utf8(&directory.stdout)
            .map_err(|_| ProviderError::InvalidResponse)?
            .trim();
        if !directory.starts_with("/tmp/zuse-macos.")
            || !directory
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/.-".contains(&b))
        {
            return Err(ProviderError::InvalidResponse);
        }
        for (name, bytes) in [
            ("runtime", binary.as_ref()),
            (
                "install-macos.sh",
                include_bytes!("../../../../infra/cloud/scaleway/install-macos.sh").as_slice(),
            ),
            (
                "launch-runtime.sh",
                include_bytes!("../../../../infra/cloud/launch-runtime.sh").as_slice(),
            ),
            (
                "launch-recovery.sh",
                include_bytes!("../../../../infra/cloud/launch-recovery.sh").as_slice(),
            ),
            (
                "runtime-supervisor.py",
                include_bytes!("../../../../infra/cloud/runtime-supervisor.py").as_slice(),
            ),
        ] {
            Provider::upload(self, id, &format!("{directory}/{name}"), bytes).await?;
        }
        let value = self.api.call(Method::GET, &["servers", id], None).await?;
        let password = zeroize::Zeroizing::new(
            value["sudo_password"]
                .as_str()
                .ok_or(ProviderError::InvalidResponse)?
                .to_owned(),
        );
        if password.contains(['\n', '\r', '\0']) {
            return Err(ProviderError::InvalidResponse);
        }
        let quoted = password.replace('\'', "'\\''");
        let command = zeroize::Zeroizing::new(format!(
            "chmod 700 {directory}/runtime\nprintf '%s\\n' '{quoted}' | sudo -S -p '' /bin/bash {directory}/install-macos.sh {directory}/runtime {directory}\n"
        ));
        if self.ssh(id, &command).await?.exit_code != 0 {
            return Err(ProviderError::Rejected);
        }
        // Contains no credentials, but reclaim the uploaded executable.
        self.ssh(id, &format!("rm -rf -- '{directory}'\n")).await?;
        Ok(true)
    }

    async fn ssh(&self, id: &str, command: &str) -> Result<super::ExecResult, ProviderError> {
        use tokio::io::AsyncWriteExt;
        let server = self.api.inspect(id).await?.ok_or(ProviderError::NotFound)?;
        if !server.delivered() {
            return Err(ProviderError::Unavailable);
        }
        let ip: std::net::IpAddr = server
            .ip
            .as_deref()
            .unwrap()
            .parse()
            .map_err(|_| ProviderError::InvalidResponse)?;
        if server.ssh_username.is_empty()
            || !server
                .ssh_username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(ProviderError::InvalidResponse);
        }
        let mut child = tokio::process::Command::new("ssh")
            .args([
                "-F",
                "/dev/null",
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ConnectionAttempts=1",
                "-o",
                "ForwardAgent=no",
                "-o",
                "ClearAllForwardings=yes",
                "-o",
                "ProxyCommand=none",
                "-o",
                "ProxyJump=none",
                "-o",
                "GlobalKnownHostsFile=/dev/null",
            ])
            .arg("-o")
            .arg(format!("UserKnownHostsFile={}", self.known_hosts.display()))
            .arg("-i")
            .arg(&self.key)
            .arg("-l")
            .arg(&server.ssh_username)
            .arg(ip.to_string())
            .arg("bash -se")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| ProviderError::Unavailable)?;
        let mut stdin = child.stdin.take().ok_or(ProviderError::Unavailable)?;
        stdin
            .write_all(command.as_bytes())
            .await
            .map_err(|_| ProviderError::OutcomeUnknown)?;
        stdin
            .shutdown()
            .await
            .map_err(|_| ProviderError::OutcomeUnknown)?;
        drop(stdin);
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(120),
            child.wait_with_output(),
        )
        .await
        .map_err(|_| ProviderError::OutcomeUnknown)?
        .map_err(|_| ProviderError::OutcomeUnknown)?;
        Ok(super::ExecResult {
            stdout: output.stdout,
            stderr: output.stderr,
            exit_code: output.status.code().unwrap_or(255),
        })
    }

    fn machine(server: Server) -> super::Machine {
        let delivered = server.delivered();
        super::Machine {
            id: server.id,
            name: server.name,
            state: if delivered {
                super::MachineState::Running
            } else {
                super::MachineState::Starting
            },
            vcpu: None,
            memory_bytes: None,
        }
    }
}

#[async_trait::async_trait]
impl super::contract::Provider for WorkspaceMac {
    fn id(&self) -> zuse_protocol::cloud_computers::ProviderId {
        zuse_protocol::cloud_computers::ProviderId::Scaleway
    }
    async fn inspect(&self, id: &str) -> Result<Option<super::Machine>, ProviderError> {
        Ok(self.api.inspect(id).await?.map(Self::machine))
    }
    async fn find_allocation(&self, name: &str) -> Result<Option<super::Machine>, ProviderError> {
        Ok(self.api.find(name).await?.map(Self::machine))
    }
    async fn allocate(
        &self,
        request: &super::contract::Allocation<'_>,
    ) -> Result<super::Machine, ProviderError> {
        request.validate()?;
        Ok(Self::machine(
            self.api
                .create(request.name, request.size, Some(request.artifact))
                .await?,
        ))
    }
    async fn runtime_ready(&self, id: &str) -> Result<bool, ProviderError> {
        if !self.api.inspect(id).await?.is_some_and(|s| s.delivered()) {
            return Ok(false);
        }
        if self
            .ssh(id, "test -f /usr/local/lib/zuse/macos-base-installed\n")
            .await?
            .exit_code
            == 0
        {
            return Ok(true);
        }
        self.prepare(id).await
    }
    async fn sleep(&self, _: &str) -> Result<super::contract::ProviderOperation, ProviderError> {
        // Dedicated Macs keep billing and have no provider pause/wake API.
        Err(ProviderError::Rejected)
    }
    async fn resume(
        &self,
        id: &str,
        _: u32,
    ) -> Result<super::contract::ProviderOperation, ProviderError> {
        self.api.inspect(id).await?.ok_or(ProviderError::NotFound)?;
        Ok(super::contract::ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: super::contract::DesiredState::Running,
        })
    }
    async fn delete(&self, id: &str) -> Result<super::contract::ProviderOperation, ProviderError> {
        if self.api.inspect(id).await?.is_some() {
            self.api.schedule_delete(id).await?;
        }
        Ok(super::contract::ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: super::contract::DesiredState::Deleted,
        })
    }
    async fn operation(
        &self,
        receipt: &super::contract::ProviderOperation,
    ) -> Result<super::contract::OperationState, ProviderError> {
        use super::contract::Provider;
        let machine = Provider::inspect(self, &receipt.resource_id).await?;
        Ok(super::contract::observed(receipt, machine.as_ref()))
    }
    async fn execute(&self, id: &str, command: &str) -> Result<super::ExecResult, ProviderError> {
        let value = self.api.call(Method::GET, &["servers", id], None).await?;
        let password = zeroize::Zeroizing::new(
            value["sudo_password"]
                .as_str()
                .ok_or(ProviderError::InvalidResponse)?
                .to_owned(),
        );
        if password.contains(['\n', '\r', '\0']) {
            return Err(ProviderError::InvalidResponse);
        }
        let password = password.replace('\'', "'\\''");
        let command = command.replace('\'', "'\\''");
        let script = zeroize::Zeroizing::new(format!(
            "printf '%s\\n' '{password}' | sudo -S -p '' /bin/bash -c '{command}'\n"
        ));
        self.ssh(id, &script).await
    }
    async fn upload(&self, id: &str, path: &str, contents: &[u8]) -> Result<(), ProviderError> {
        use base64::Engine;
        if !path.starts_with('/') || path.contains(['\n', '\r', '\0']) {
            return Err(ProviderError::Rejected);
        }
        let path = format!("'{}'", path.replace('\'', "'\\''"));
        let encoded = base64::engine::general_purpose::STANDARD.encode(contents);
        let command = format!(
            "umask 077\npython3 -c 'import base64,sys;open(sys.argv[1],\"wb\").write(base64.b64decode(sys.stdin.buffer.read()))' {path} <<'ZUSE_BASE64'\n{encoded}\nZUSE_BASE64\n"
        );
        if self.ssh(id, &command).await?.exit_code != 0 {
            return Err(ProviderError::Rejected);
        }
        Ok(())
    }
}
