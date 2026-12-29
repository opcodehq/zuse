//! Morph Cloud instances (`https://cloud.morph.so/api`): VMs started from
//! snapshots, whose pause keeps memory.
use super::{
    ExecResult, ListedMachine, Machine, MachineState, ProviderError,
    contract::*,
    drivers::*,
    manifest::{ConfigField, ProviderManifest},
    transport::{Rest, text},
};
use async_trait::async_trait;
use reqwest::Method;
use serde_json::{Value, json};
use zuse_protocol::cloud_computers::ProviderId;

pub const MANIFEST: ProviderManifest = ProviderManifest {
    memory_sleep: true,
    ..ProviderManifest::sandbox(
        ProviderId::Morph,
        "Morph",
        "https://cloud.morph.so/web/keys",
        &[ConfigField::api_key("MORPH_API_KEY")],
    )
};

pub struct Morph {
    pub(super) rest: Rest,
}

impl Morph {
    pub fn from_config(config: &super::plugin::ProviderConfig) -> Result<Self, ProviderError> {
        Ok(Self {
            rest: Rest::new(
                "https://cloud.morph.so/api",
                config.api_key_for(MANIFEST.id)?,
                "Authorization",
                true,
            )?,
        })
    }

    async fn call(
        &self,
        method: Method,
        segments: &[&str],
        body: Option<&Value>,
    ) -> Result<Value, ProviderError> {
        self.rest
            .request_headers(method, self.rest.route(segments)?, body, &[])
            .await
    }

    fn machine(value: &Value) -> Result<Machine, ProviderError> {
        let id = text(value, "id")?;
        // `paused` is Morph's stored answer; `status` can lag behind it.
        let state = match value["status"].as_str() {
            _ if value["paused"] == true => MachineState::Paused,
            Some("paused") => MachineState::Paused,
            Some("ready") => MachineState::Running,
            Some("pending" | "saving") => MachineState::Starting,
            Some(other) => MachineState::Unknown(other.into()),
            None => return Err(ProviderError::InvalidResponse),
        };
        Ok(Machine {
            id: id.into(),
            name: value["metadata"][NAME_LABEL].as_str().unwrap_or(id).into(),
            state,
            vcpu: value["spec"]["vcpus"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok()),
            memory_bytes: value["spec"]["memory"]
                .as_u64()
                .and_then(|mib| mib.checked_mul(1024 * 1024)),
        })
    }

    /// Morph answers with every instance at once.
    async fn all(&self) -> Result<Vec<(Machine, Option<i64>)>, ProviderError> {
        self.call(Method::GET, &["instance"], None).await?["data"]
            .as_array()
            .ok_or(ProviderError::InvalidResponse)?
            .iter()
            .map(|row| {
                let created = row["created"].as_i64().and_then(|s| s.checked_mul(1000));
                Ok((Self::machine(row)?, created))
            })
            .collect()
    }
}

#[async_trait]
impl Provider for Morph {
    fn id(&self) -> ProviderId {
        MANIFEST.id
    }

    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        match self.call(Method::GET, &["instance", id], None).await {
            Ok(value) if text(&value, "id")? != id => Err(ProviderError::InvalidResponse),
            Ok(value) => Self::machine(&value).map(Some),
            Err(ProviderError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn find_allocation(&self, name: &str) -> Result<Option<Machine>, ProviderError> {
        let all = self.all().await?.into_iter().map(|(machine, _)| machine);
        only(all.filter(|machine| machine.name == name).collect())
    }

    async fn list_machines(&self) -> Result<Option<Vec<ListedMachine>>, ProviderError> {
        let all = self.all().await?.into_iter();
        Ok(Some(
            all.map(|(machine, created_at_ms)| ListedMachine {
                id: machine.id,
                name: machine.name,
                state: machine.state,
                created_at_ms,
            })
            .collect(),
        ))
    }

    async fn verify_artifact(
        &self,
        artifact: &str,
        binding: Option<&super::artifact::ArtifactBinding>,
    ) -> Result<(), ProviderError> {
        check_artifact(artifact, binding)?;
        let snapshot = self
            .call(Method::GET, &["snapshot", artifact], None)
            .await?;
        match snapshot["status"].as_str() {
            Some("ready") => Ok(()),
            Some("pending") => Err(ProviderError::Unavailable),
            _ => Err(ProviderError::Rejected),
        }
    }

    async fn allocate(&self, request: &Allocation<'_>) -> Result<Machine, ProviderError> {
        request.validate()?;
        check_artifact(request.artifact, request.artifact_binding)?;
        let (vcpus, memory) = size(request.size)?;
        // `boot` sets the size; a plain start keeps the snapshot's own.
        let value = self
            .call(
                Method::POST,
                &["snapshot", request.artifact, "boot"],
                Some(&json!({
                    "vcpus": vcpus,
                    "memory": memory,
                    "metadata": {
                        NAME_LABEL: request.name,
                        OPERATION_LABEL: request.operation_id,
                    },
                })),
            )
            .await?;
        Self::machine(&value).map_err(|_| ProviderError::OutcomeUnknown)
    }

    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.call(Method::POST, &["instance", id, "pause"], None)
            .await?;
        Ok(receipt(id, DesiredState::Sleeping))
    }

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
        self.call(Method::POST, &["instance", id, "resume"], None)
            .await?;
        Ok(receipt(id, DesiredState::Running))
    }

    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        deleted(id, self.call(Method::DELETE, &["instance", id], None).await)
    }

    async fn operation(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        inspected(receipt, Inspected::Any, self.inspect(&receipt.resource_id)).await
    }

    async fn execute(&self, id: &str, command: &str) -> Result<ExecResult, ProviderError> {
        check_command(command)?;
        let value = self
            .rest
            .request_within(
                Method::POST,
                self.rest.route(&["instance", id, "exec"])?,
                // One string, run by the machine's shell, as Morph's SDK does.
                Some(&json!({"command": [command]})),
                &[],
                Some(COMMAND_WAIT),
            )
            .await?;
        exec_result(
            value["exit_code"].as_i64(),
            value["stdout"].as_str().unwrap_or_default(),
            value["stderr"].as_str().unwrap_or_default(),
        )
    }

    async fn upload(&self, id: &str, path: &str, contents: &[u8]) -> Result<(), ProviderError> {
        upload_by_shell(self, id, path, contents).await
    }
}

plugin!(Morph);
