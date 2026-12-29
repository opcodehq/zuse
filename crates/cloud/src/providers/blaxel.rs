//! Blaxel sandboxes (`https://api.blaxel.ai/v0`): microVMs that drop to
//! memory-keeping standby when idle and resume on the next request.
use super::{
    ExecResult, ListedMachine, Machine, MachineState, ProviderError,
    contract::*,
    drivers::*,
    manifest::{ConfigField, ProviderManifest},
    transport::{Rest, read, text},
};
use async_trait::async_trait;
use reqwest::{Method, Url};
use serde_json::{Value, json};
use std::time::Duration;
use zuse_protocol::cloud_computers::ProviderId;

const API_VERSION: &str = "2026-09-22";
const DEFAULT_REGION: &str = "us-pdx-1";

pub const WORKSPACE_FIELD: &str = "workspace";
pub const REGION_FIELD: &str = "region";

pub const MANIFEST: ProviderManifest = ProviderManifest {
    memory_sleep: true,
    ..ProviderManifest::sandbox(
        ProviderId::Blaxel,
        "Blaxel",
        "https://app.blaxel.ai/profile/security",
        &[
            ConfigField::api_key("BLAXEL_API_KEY"),
            ConfigField::required(WORKSPACE_FIELD, "Workspace", "BLAXEL_WORKSPACE"),
            ConfigField::optional(REGION_FIELD, "Region", "BLAXEL_REGION"),
        ],
    )
};

pub struct Blaxel {
    pub(super) rest: Rest,
    workspace: String,
    region: String,
    run_origin: String,
}

impl Blaxel {
    pub fn new(
        api_key: String,
        workspace: String,
        region: Option<String>,
    ) -> Result<Self, ProviderError> {
        if workspace.is_empty()
            || workspace.len() > 128
            || !workspace
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(ProviderError::Rejected);
        }
        let region = region
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| DEFAULT_REGION.into());
        if region.len() > 64
            || !region
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(ProviderError::Rejected);
        }
        Ok(Self {
            rest: Rest::new("https://api.blaxel.ai/v0", api_key, "Authorization", true)?,
            workspace,
            region,
            run_origin: "https://run.blaxel.ai".into(),
        })
    }

    pub fn from_config(config: &super::plugin::ProviderConfig) -> Result<Self, ProviderError> {
        let workspace = config
            .get(WORKSPACE_FIELD)
            .ok_or(ProviderError::Rejected)?
            .to_owned();
        let region = config.get(REGION_FIELD).map(str::to_owned);
        Self::new(config.api_key_for(MANIFEST.id)?, workspace, region)
    }

    fn headers(&self) -> [(&'static str, &str); 2] {
        [
            ("X-Blaxel-Workspace", self.workspace.as_str()),
            ("Blaxel-Version", API_VERSION),
        ]
    }

    fn machine(value: &Value) -> Result<Machine, ProviderError> {
        let name = text(&value["metadata"], "name")?;
        let state = match value["status"].as_str() {
            Some("DEPLOYED") => match value["state"].as_str() {
                Some("STANDBY") => MachineState::Standby,
                _ => MachineState::Running,
            },
            Some("ARCHIVED" | "ARCHIVING" | "UNARCHIVING" | "DEACTIVATED" | "DEACTIVATING") => {
                MachineState::Stopped
            }
            Some(other) => MachineState::Unknown(other.into()),
            None => MachineState::Starting,
        };
        let memory_bytes = value["spec"]["runtime"]["memory"]
            .as_u64()
            .and_then(|mb| mb.checked_mul(1024 * 1024));
        Ok(Machine {
            id: name.into(),
            name: name.into(),
            state,
            vcpu: None,
            memory_bytes,
        })
    }

    fn sandbox_url(&self, id: &str, segment: &str) -> Result<Url, ProviderError> {
        let mut url = Url::parse(&self.run_origin).map_err(|_| ProviderError::Rejected)?;
        url.path_segments_mut()
            .map_err(|_| ProviderError::Rejected)?
            .pop_if_empty()
            .extend([&self.workspace, "sandboxes", id, segment]);
        Ok(url)
    }
}

#[async_trait]
impl Provider for Blaxel {
    fn id(&self) -> ProviderId {
        ProviderId::Blaxel
    }

    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        match self
            .rest
            .request_headers(
                Method::GET,
                self.rest.route(&["sandboxes", id])?,
                None,
                &self.headers(),
            )
            .await
        {
            Ok(value) => {
                if matches!(value["status"].as_str(), Some("DELETING" | "TERMINATED")) {
                    return Ok(None);
                }
                Ok(Some(Self::machine(&value)?))
            }
            Err(ProviderError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn find_allocation(&self, name: &str) -> Result<Option<Machine>, ProviderError> {
        self.inspect(name).await
    }

    async fn list_machines(&self) -> Result<Option<Vec<ListedMachine>>, ProviderError> {
        let value = self
            .rest
            .request_headers(
                Method::GET,
                self.rest.route(&["sandboxes"])?,
                None,
                &self.headers(),
            )
            .await?;
        let items = value.as_array().ok_or(ProviderError::InvalidResponse)?;
        let mut out = Vec::new();
        for item in items {
            if matches!(item["status"].as_str(), Some("DELETING" | "TERMINATED")) {
                continue;
            }
            let machine = Self::machine(item)?;
            out.push(ListedMachine {
                id: machine.id,
                name: machine.name,
                state: machine.state,
                created_at_ms: None,
            });
        }
        Ok(Some(out))
    }

    async fn verify_artifact(
        &self,
        artifact: &str,
        binding: Option<&super::artifact::ArtifactBinding>,
    ) -> Result<(), ProviderError> {
        check_artifact(artifact, binding)
    }

    async fn allocate(&self, request: &Allocation<'_>) -> Result<Machine, ProviderError> {
        request.validate()?;
        self.verify_artifact(request.artifact, request.artifact_binding)
            .await?;
        // Blaxel ties CPU to memory.
        let (_, memory) = size(request.size)?;
        let body = json!({
            "metadata": {
                "name": request.name,
                "labels": {
                    NAME_LABEL: request.name,
                    OPERATION_LABEL: request.operation_id,
                },
            },
            "spec": {
                "region": self.region,
                "runtime": {
                    "image": request.artifact,
                    "memory": memory,
                    "generation": "mk3",
                },
            },
        });
        let value = self
            .rest
            .request_headers(
                Method::POST,
                self.rest.route(&["sandboxes"])?,
                Some(&body),
                &self.headers(),
            )
            .await?;
        Self::machine(&value).or_else(|_| {
            Ok(Machine {
                id: request.name.into(),
                name: request.name.into(),
                state: MachineState::Starting,
                vcpu: None,
                memory_bytes: Some(u64::from(memory) * 1024 * 1024),
            })
        })
    }

    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        // Blaxel automatically transitions idle microVMs to memory-keeping standby.
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Sleeping,
        })
    }

    /// Standby is Blaxel's only sleep, and it keeps memory.
    async fn sleep_memory(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.sleep(id).await
    }

    async fn memory_operation(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        inspected(
            receipt,
            Inspected::Only(DesiredState::Sleeping),
            self.inspect(&receipt.resource_id),
        )
        .await
    }

    async fn resume(
        &self,
        id: &str,
        lifetime_seconds: u32,
    ) -> Result<ProviderOperation, ProviderError> {
        check_lifetime(lifetime_seconds)?;
        let _ = self.execute(id, "true").await?;
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Running,
        })
    }

    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        match self
            .rest
            .request_headers(
                Method::DELETE,
                self.rest.route(&["sandboxes", id])?,
                None,
                &self.headers(),
            )
            .await
        {
            Ok(_) | Err(ProviderError::NotFound) => Ok(ProviderOperation {
                resource_id: id.into(),
                operation_id: None,
                desired: DesiredState::Deleted,
            }),
            Err(error) => Err(error),
        }
    }

    async fn operation(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        if receipt.operation_id.is_some() {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(super::contract::observed(
            receipt,
            self.inspect(&receipt.resource_id).await?.as_ref(),
        ))
    }

    async fn execute(&self, id: &str, command: &str) -> Result<ExecResult, ProviderError> {
        check_command(command)?;
        let url = self.sandbox_url(id, "process")?;
        let mut req = self
            .rest
            .trusted_request(Method::POST, url, &[self.run_origin.as_str()])?;
        for (name, value) in self.headers() {
            req = req.header(name, value);
        }
        let response = req
            .json(&json!({
                "command": command,
                "waitForCompletion": true,
                "timeout": 60,
            }))
            .timeout(Duration::from_secs(70))
            .send()
            .await
            .map_err(|_| ProviderError::OutcomeUnknown)?;
        if response.status().as_u16() == 409 || response.status().as_u16() == 503 {
            return Err(ProviderError::Unavailable);
        }
        if !response.status().is_success() {
            return Err(ProviderError::OutcomeUnknown);
        }
        let bytes = read(response, 8 * 1024 * 1024)
            .await
            .map_err(|_| ProviderError::OutcomeUnknown)?;
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|_| ProviderError::OutcomeUnknown)?;
        let exit_code = value["exitCode"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or(ProviderError::OutcomeUnknown)?;
        let stdout = value["stdout"]
            .as_str()
            .or_else(|| value["logs"].as_str())
            .unwrap_or("")
            .as_bytes()
            .to_vec();
        let stderr = value["stderr"].as_str().unwrap_or("").as_bytes().to_vec();
        Ok(ExecResult {
            exit_code,
            stdout,
            stderr,
        })
    }

    async fn upload(&self, id: &str, path: &str, contents: &[u8]) -> Result<(), ProviderError> {
        upload_by_shell(self, id, path, contents).await
    }
}

plugin!(Blaxel);
