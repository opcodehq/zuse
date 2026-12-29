//! Instabox sandboxes: Firecracker microVMs (`https://api.instabox.sh/v1`)
//! with memory-keeping suspend and activity leases.
use super::{
    ExecResult, ListedMachine, Machine, MachineState, ProviderError,
    contract::*,
    drivers::*,
    manifest::{ConfigField, ProviderManifest},
    transport::{Rest, text},
};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{Method, Url};
use serde_json::{Value, json};
use zuse_protocol::cloud_computers::ProviderId;

const LEASE_NAME: &str = "zuse";
const LEASE_TTL_SECONDS: u32 = 1800;
const MAX_PAGES: usize = 50;

pub const MANIFEST: ProviderManifest = ProviderManifest {
    memory_sleep: true,
    running_limit: true,
    ..ProviderManifest::sandbox(
        ProviderId::Instabox,
        "Instabox",
        "https://dashboard.instabox.sh/api-keys",
        &[ConfigField::api_key("INSTABOX_API_KEY")],
    )
};

pub struct Instabox {
    pub(super) rest: Rest,
}

impl Instabox {
    pub fn new(api_key: String) -> Result<Self, ProviderError> {
        Ok(Self {
            rest: Rest::new("https://api.instabox.sh/v1", api_key, "Authorization", true)?,
        })
    }

    pub fn from_config(config: &super::plugin::ProviderConfig) -> Result<Self, ProviderError> {
        Self::new(config.api_key_for(MANIFEST.id)?)
    }

    fn url(&self, segments: &[&str], query: &[(&str, &str)]) -> Result<Url, ProviderError> {
        let mut url = self.rest.route(segments)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    fn state(raw: &str) -> MachineState {
        match raw {
            "running" => MachineState::Running,
            "suspended" => MachineState::Paused,
            "stopped" => MachineState::Stopped,
            "creating" | "starting" | "stopping" | "suspending" | "resuming" => {
                MachineState::Starting
            }
            other => MachineState::Unknown(other.into()),
        }
    }

    fn machine(value: &Value) -> Result<Machine, ProviderError> {
        let id = text(value, "id")?;
        let name = value["metadata"][NAME_LABEL]
            .as_str()
            .or_else(|| value["name"].as_str())
            .unwrap_or(id);
        let state = Self::state(text(value, "state")?);
        let vcpu = value["vcpus"].as_u64().and_then(|n| u32::try_from(n).ok());
        let memory_bytes = value["memMiB"]
            .as_u64()
            .and_then(|n| n.checked_mul(1024 * 1024));
        Ok(Machine {
            id: id.into(),
            name: name.into(),
            state,
            vcpu,
            memory_bytes,
        })
    }

    /// Every live machine, all pages. A listing that does not end is an
    /// error: it proves nothing about what is absent.
    async fn all(&self) -> Result<Vec<Machine>, ProviderError> {
        let mut out = vec![];
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut query = vec![("limit", "100")];
            if let Some(cursor) = &cursor {
                query.push(("cursor", cursor));
            }
            let page = self
                .rest
                .request_headers(Method::GET, self.url(&["machines"], &query)?, None, &[])
                .await?;
            for row in page["machines"]
                .as_array()
                .ok_or(ProviderError::InvalidResponse)?
            {
                if !matches!(row["state"].as_str(), Some("deleting" | "deleted")) {
                    out.push(Self::machine(row)?);
                }
            }
            match page["nextCursor"].as_str() {
                None => return Ok(out),
                next if next == cursor.as_deref() => break,
                Some(next) => cursor = Some(next.into()),
            }
        }
        Err(ProviderError::InvalidResponse)
    }
}

#[async_trait]
impl Provider for Instabox {
    fn id(&self) -> ProviderId {
        ProviderId::Instabox
    }

    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        match self
            .rest
            .request(
                Method::GET,
                self.url(&["machines", id], &[])?,
                None,
                None,
                None,
            )
            .await
        {
            Ok(value) => {
                let machine = value.get("machine").unwrap_or(&value);
                if text(machine, "id")? != id {
                    return Err(ProviderError::InvalidResponse);
                }
                if matches!(machine["state"].as_str(), Some("deleting" | "deleted")) {
                    return Ok(None);
                }
                Ok(Some(Self::machine(machine)?))
            }
            Err(ProviderError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn find_allocation(&self, name: &str) -> Result<Option<Machine>, ProviderError> {
        let all = self.all().await?.into_iter();
        only(all.filter(|machine| machine.name == name).collect())
    }

    async fn list_machines(&self) -> Result<Option<Vec<ListedMachine>>, ProviderError> {
        let all = self.all().await?.into_iter();
        Ok(Some(
            all.map(|machine| ListedMachine {
                id: machine.id,
                name: machine.name,
                state: machine.state,
                created_at_ms: None,
            })
            .collect(),
        ))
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
        let (vcpus, memory) = size(request.size)?;
        let body = json!({
            "name": request.name,
            "templateId": request.artifact,
            "vcpus": vcpus,
            "memMiB": memory,
            "metadata": {
                NAME_LABEL: request.name,
                OPERATION_LABEL: request.operation_id,
            },
        });
        let value = self
            .rest
            .request_headers(
                Method::POST,
                self.url(&["machines"], &[])?,
                Some(&body),
                &[("Idempotency-Key", request.operation_id)],
            )
            .await?;
        if let Some(machine_id) = value["machineId"].as_str() {
            return Ok(Machine {
                id: machine_id.into(),
                name: request.name.into(),
                state: MachineState::Starting,
                vcpu: None,
                memory_bytes: None,
            });
        }
        let machine = Self::machine(value.get("machine").unwrap_or(&value))
            .map_err(|_| ProviderError::OutcomeUnknown)?;
        Ok(machine)
    }

    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        let key = format!("zuse-suspend-{}", uuid::Uuid::new_v4().simple());
        let value = self
            .rest
            .request_headers(
                Method::POST,
                self.url(&["machines", id, "suspend"], &[])?,
                Some(&json!({})),
                &[("Idempotency-Key", &key)],
            )
            .await?;
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: value["id"].as_str().map(str::to_owned),
            desired: DesiredState::Sleeping,
        })
    }

    /// Suspend is Instabox's only sleep, and it keeps memory.
    async fn sleep_memory(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.sleep(id).await
    }

    async fn memory_operation(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        if receipt.desired != DesiredState::Sleeping {
            return Err(ProviderError::InvalidResponse);
        }
        self.operation(receipt).await
    }

    async fn resume(
        &self,
        id: &str,
        lifetime_seconds: u32,
    ) -> Result<ProviderOperation, ProviderError> {
        check_lifetime(lifetime_seconds)?;
        let action = match self.inspect(id).await? {
            Some(m) if matches!(m.state, MachineState::Paused | MachineState::Standby) => "resume",
            Some(_) => "start",
            None => return Err(ProviderError::NotFound),
        };
        let key = format!("zuse-{action}-{}", uuid::Uuid::new_v4().simple());
        let value = self
            .rest
            .request_headers(
                Method::POST,
                self.url(&["machines", id, action], &[])?,
                Some(&json!({})),
                &[("Idempotency-Key", &key)],
            )
            .await?;
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: value["id"].as_str().map(str::to_owned),
            desired: DesiredState::Running,
        })
    }

    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        let key = format!("zuse-delete-{}", uuid::Uuid::new_v4().simple());
        match self
            .rest
            .request_headers(
                Method::DELETE,
                self.url(&["machines", id], &[])?,
                None,
                &[("Idempotency-Key", &key), ("X-Confirm-Delete", id)],
            )
            .await
        {
            Ok(value) => Ok(ProviderOperation {
                resource_id: id.into(),
                operation_id: value["id"].as_str().map(str::to_owned),
                desired: DesiredState::Deleted,
            }),
            Err(ProviderError::NotFound) => Ok(ProviderOperation {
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
        if let Some(op_id) = receipt.operation_id.as_deref() {
            let value = self
                .rest
                .request(
                    Method::GET,
                    self.url(&["operations", op_id], &[])?,
                    None,
                    None,
                    None,
                )
                .await?;
            return match value["state"].as_str() {
                Some("queued" | "running") => Ok(OperationState::Pending),
                Some("succeeded") => Ok(OperationState::Completed),
                Some("failed") => Ok(OperationState::Superseded),
                _ => Err(ProviderError::InvalidResponse),
            };
        }
        Ok(super::contract::observed(
            receipt,
            self.inspect(&receipt.resource_id).await?.as_ref(),
        ))
    }

    async fn execute(&self, id: &str, command: &str) -> Result<ExecResult, ProviderError> {
        check_command(command)?;
        let value = self
            .rest
            .request(
                Method::POST,
                self.url(&["machines", id, "exec"], &[])?,
                Some(&json!({"cmd": command, "timeoutSeconds": 60})),
                None,
                None,
            )
            .await?;
        let exit_code = value["exitCode"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or(ProviderError::OutcomeUnknown)?;
        Ok(ExecResult {
            exit_code,
            stdout: value["stdout"].as_str().unwrap_or("").as_bytes().to_vec(),
            stderr: value["stderr"].as_str().unwrap_or("").as_bytes().to_vec(),
        })
    }

    async fn upload(&self, id: &str, path: &str, contents: &[u8]) -> Result<(), ProviderError> {
        check_upload(path, contents)?;
        let encoded = STANDARD.encode(contents);
        let quoted = format!("'{}'", path.replace('\'', "'\\''"));
        let cmd = format!("mkdir -p \"$(dirname {quoted})\" && base64 -d > {quoted}");
        let value = self
            .rest
            .request(
                Method::POST,
                self.url(&["machines", id, "exec"], &[])?,
                Some(&json!({"cmd": cmd, "stdin": encoded, "timeoutSeconds": 60})),
                None,
                None,
            )
            .await?;
        if value["exitCode"].as_i64() != Some(0) {
            return Err(ProviderError::OutcomeUnknown);
        }
        Ok(())
    }

    async fn keep_running(&self, id: &str) -> Result<(), ProviderError> {
        self.rest
            .request(
                Method::PUT,
                self.url(&["machines", id, "activity-leases", LEASE_NAME], &[])?,
                Some(&json!({"ttlSeconds": LEASE_TTL_SECONDS})),
                None,
                None,
            )
            .await
            .map(|_| ())
    }
}

plugin!(Instabox);
