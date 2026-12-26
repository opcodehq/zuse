//! Boat v1 control plane. Stops are reconciled by their original operation ID.
use super::{
    ExecResult, ListedMachine, Machine, MachineState, ProviderError,
    contract::*,
    transport::{Rest, text},
};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::Method;
use serde_json::{Value, json};
use zuse_protocol::cloud_computers::ProviderId;

/// The installed runtime runs: the restored disk serves the files a boot needs.
pub(crate) const RUNTIME_ANSWERS: &str = "/usr/local/bin/zuse-cloud-runtime --version";

/// Runs before the fresh boot loader: Boat swaps its lazily restored task
/// directories for the local disk shortly after create or a cold resume. The
/// settle step waits that out and replaces a supervisor whose lock was taken
/// before the swap; it prints nothing when settled, so the helper's receipt
/// stays the only output.
pub const SETTLE: &str = include_str!("../../../../infra/cloud/boat-machine-settle.py");
/// How long one provider command waits inside the computer for the swap
/// before answering `machine_disk_settling`.
pub const SETTLE_WAIT_SECONDS: u32 = 15;

/// The worker's positive-create receipt names exactly this Boat sandbox, its
/// saved snapshot and its allocation name. Only then may a fresh start accept
/// a sandbox whose original create labels are missing.
pub(crate) fn receipt_names_source(
    receipt: &VerifiedCreateSource,
    machine: &str,
    artifact: &str,
    name: &str,
) -> bool {
    let request = receipt.request();
    request.valid()
        && request.provider == ProviderId::Boat
        && request.source_machine_id == machine
        && receipt.artifact() == artifact
        && receipt.name() == name
}

pub const MANIFEST: super::manifest::ProviderManifest = super::manifest::ProviderManifest {
    config: &[super::manifest::ConfigField::api_key("BOAT_API_KEY")],
    id: zuse_protocol::cloud_computers::ProviderId::Boat,
    label: "Boat",
    keys_url: "https://boat.dev/dashboard?tab=api-keys",
    layout: super::manifest::MachineLayout::Root,
    memory_sleep: false,
    first_start: super::manifest::FirstStart::GuestStart,
    initial_bootstrap: Some("post-hydration-first-start-v1"),
    bootstrap_prelude: Some(super::manifest::BootstrapPrelude {
        script: SETTLE,
        wait_seconds: SETTLE_WAIT_SECONDS,
    }),
    artifact_binding: super::manifest::ArtifactBinding::Forbidden,
    project_preparation: None,
    images: super::manifest::ImageStrategy::Snapshot,
    running_limit: false,
    applies_size: false,
    legacy_controller: false,
    archive_recovery: true,
};

pub struct Boat {
    pub(super) rest: Rest,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedSnapshotState {
    Saving,
    Ready,
    Failed,
}
/// A named, reusable disk image saved from a sandbox (Boat "saved snapshot").
#[derive(Clone, Debug)]
pub struct SavedSnapshot {
    pub name: String,
    pub state: SavedSnapshotState,
    /// Boat's `snapshotId`; a new save under the same name gets a new one.
    pub version: Option<String>,
    pub source_machine_id: Option<String>,
}
#[derive(Clone, Debug)]
pub struct Sandbox {
    pub machine: Machine,
    /// Boat restores disks lazily; `true` once every block has arrived.
    pub hydrated: bool,
    /// The `zuse-source-artifact` label it was created with.
    pub source_artifact: Option<String>,
}
impl Boat {
    pub fn new(api_key: String) -> Result<Self, ProviderError> {
        Ok(Self {
            rest: Rest::new("https://boat.dev/api/v1", api_key, "Authorization", true)?,
        })
    }

    pub fn from_config(config: &super::plugin::ProviderConfig) -> Result<Self, ProviderError> {
        Self::new(config.api_key_for(MANIFEST.id)?)
    }
    fn machine(value: &Value) -> Result<Machine, ProviderError> {
        let state = text(value, "state")?;
        Ok(Machine {
            id: text(value, "id")?.into(),
            name: value["name"].as_str().unwrap_or("").into(),
            state: match state {
                "ready" | "idle" | "running" => MachineState::Running,
                "archived" | "stopped" => MachineState::Stopped,
                "init" | "provisioning" | "provisioned" | "cloning" | "archiving" | "resuming" => {
                    MachineState::Starting
                }
                other => MachineState::Unknown(other.into()),
            },
            vcpu: None,
            memory_bytes: None,
        })
    }
    async fn call(
        &self,
        method: Method,
        segments: &[&str],
        body: Option<&Value>,
    ) -> Result<Value, ProviderError> {
        self.rest
            .request(method, self.rest.route(segments)?, body, None, None)
            .await
    }
    /// Save a credential-free prepared computer only. Never capture a task's live credentials.
    pub async fn save_prepared_snapshot(
        &self,
        id: &str,
        name: &str,
    ) -> Result<String, ProviderError> {
        let value = self
            .call(
                Method::POST,
                &["saved-snapshots"],
                Some(&json!({"sandboxId":id,"name":name})),
            )
            .await?;
        text(&value["snapshot"], "name")
            .map(str::to_owned)
            .map_err(|_| ProviderError::OutcomeUnknown)
    }
    /// A saved snapshot by name. `version` is Boat's `snapshotId`, which
    /// changes when a name is saved again, so it pins the exact disk.
    pub async fn saved_snapshot(&self, name: &str) -> Result<Option<SavedSnapshot>, ProviderError> {
        let value = match self
            .call(Method::GET, &["saved-snapshots", name], None)
            .await
        {
            Ok(value) => value,
            Err(ProviderError::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        let snapshot = &value["snapshot"];
        if text(snapshot, "name")? != name {
            return Err(ProviderError::InvalidResponse);
        }
        let state = match text(snapshot, "status")? {
            "saving" => SavedSnapshotState::Saving,
            "ready" => SavedSnapshotState::Ready,
            "failed" => SavedSnapshotState::Failed,
            _ => return Err(ProviderError::InvalidResponse),
        };
        Ok(Some(SavedSnapshot {
            name: name.into(),
            state,
            version: text(snapshot, "snapshotId").ok().map(str::to_owned),
            source_machine_id: text(snapshot, "sourceSandboxId").ok().map(str::to_owned),
        }))
    }
    /// Delete a saved snapshot by name; an absent one is already deleted.
    pub async fn delete_saved_snapshot(&self, name: &str) -> Result<(), ProviderError> {
        match self
            .call(Method::DELETE, &["saved-snapshots", name], None)
            .await
        {
            Ok(_) | Err(ProviderError::NotFound) => Ok(()),
            Err(error) => Err(error),
        }
    }
    /// A sandbox with the provider facts an image builder checks: hydration
    /// and the labels it was created with.
    pub async fn sandbox(&self, id: &str) -> Result<Option<Sandbox>, ProviderError> {
        let value = match self.call(Method::GET, &["sandboxes", id], None).await {
            Ok(value) => value,
            Err(ProviderError::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        let sandbox = Self::sandbox_view(&value["sandbox"])?;
        if sandbox.machine.id != id {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(Some(sandbox))
    }
    /// The one sandbox with this exact name, if any.
    pub async fn find_sandbox(&self, name: &str) -> Result<Option<Sandbox>, ProviderError> {
        match self.find_allocation(name).await? {
            Some(machine) => self.sandbox(&machine.id).await,
            None => Ok(None),
        }
    }
    /// Start a private, no-environment sandbox from a saved snapshot. The name
    /// is the idempotency key, so a lost reply is found by name, not repeated.
    pub async fn create_from_saved_snapshot(
        &self,
        snapshot: &str,
        name: &str,
        lifetime_seconds: u32,
    ) -> Result<Sandbox, ProviderError> {
        if !(60..=86400).contains(&lifetime_seconds) {
            return Err(ProviderError::Rejected);
        }
        let value = self
            .rest
            .request(
                Method::POST,
                self.rest.route(&["sandboxes"])?,
                Some(&json!({"name":name,"from":snapshot,"type":"small",
                    "ttlSeconds":lifetime_seconds,"noEnv":true,"visibility":"private",
                    "labels":{"zuse-source-artifact":snapshot,"zuse-allocation-name":name}})),
                Some(name),
                None,
            )
            .await?;
        Self::sandbox_view(&value["sandbox"]).map_err(|_| ProviderError::OutcomeUnknown)
    }
    fn sandbox_view(value: &Value) -> Result<Sandbox, ProviderError> {
        Ok(Sandbox {
            machine: Self::machine(value)?,
            hydrated: value["hydrated"].as_bool().unwrap_or(false),
            source_artifact: value["labels"]["zuse-source-artifact"]
                .as_str()
                .map(str::to_owned),
        })
    }
    pub async fn snapshot_state(&self, name: &str) -> Result<Option<String>, ProviderError> {
        match self
            .call(Method::GET, &["saved-snapshots", name], None)
            .await
        {
            Ok(value) => match text(&value["snapshot"], "status")? {
                state @ ("saving" | "ready" | "failed") => Ok(Some(state.into())),
                _ => Err(ProviderError::InvalidResponse),
            },
            Err(ProviderError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }
}
#[async_trait]
impl Provider for Boat {
    fn id(&self) -> ProviderId {
        ProviderId::Boat
    }
    async fn runtime_ready(&self, id: &str) -> Result<bool, ProviderError> {
        let value = self.call(Method::GET, &["sandboxes", id], None).await?;
        let sandbox = &value["sandbox"];
        let machine = Self::machine(sandbox)?;
        if machine.id != id {
            return Err(ProviderError::InvalidResponse);
        }
        let hydrated = sandbox["hydrated"]
            .as_bool()
            .ok_or(ProviderError::InvalidResponse)?;
        if machine.state != MachineState::Running {
            return Ok(false);
        }
        if hydrated {
            return Ok(true);
        }
        // Boat restores disks lazily: full hydration took 11–21 s after create
        // or cold resume, while the installed runtime answered after 2–9 s.
        // Reads block until their blocks arrive and earlier writes survive
        // hydration and a cold restore (verified live, November 10, 2026), so
        // a runtime that answers is enough to deliver the boot credential.
        Ok(matches!(
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                self.execute(id, RUNTIME_ANSWERS),
            )
            .await,
            Ok(Ok(result)) if result.exit_code == 0
        ))
    }
    async fn verify_initial_source(
        &self,
        id: &str,
        artifact: &str,
        name: &str,
        receipt: Option<&VerifiedCreateSource>,
    ) -> Result<(), ProviderError> {
        let snapshot = self
            .call(Method::GET, &["saved-snapshots", artifact], None)
            .await?;
        if snapshot["snapshot"]["name"] != artifact || snapshot["snapshot"]["status"] != "ready" {
            return Err(ProviderError::Rejected);
        }
        let value = self.call(Method::GET, &["sandboxes", id], None).await?;
        let sandbox = &value["sandbox"];
        let machine = Self::machine(sandbox)?;
        // These are original create-request labels, not immutable provider
        // attestation. The helper independently verifies the actual image SRI.
        if machine.id != id
            || machine.name != name
            || machine.state != MachineState::Running
            || !sandbox["hydrated"].is_boolean()
        {
            return Err(ProviderError::Rejected);
        }
        let labels = sandbox["labels"]
            .as_object()
            .ok_or(ProviderError::Rejected)?;
        let authoritative = receipt.is_some_and(|r| receipt_names_source(r, id, artifact, name));
        if let (Some(receipt), Some(value)) = (receipt, labels.get("zuse-allocation-operation")) {
            if !receipt.matches_operation_label(value) {
                return Err(ProviderError::Rejected);
            }
        }
        for (key, expected) in [
            ("zuse-source-artifact", artifact),
            ("zuse-allocation-name", name),
        ] {
            match labels.get(key) {
                Some(value) if value.as_str() == Some(expected) => {}
                None if authoritative => {}
                _ => return Err(ProviderError::Rejected),
            }
        }
        Ok(())
    }
    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        match self.call(Method::GET, &["sandboxes", id], None).await {
            Ok(value) => {
                let machine = Self::machine(&value["sandbox"])?;
                if machine.id != id {
                    return Err(ProviderError::InvalidResponse);
                }
                Ok(Some(machine))
            }
            Err(ProviderError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }
    async fn find_allocation(&self, name: &str) -> Result<Option<Machine>, ProviderError> {
        let mut cursor = None::<String>;
        let mut seen = std::collections::HashSet::new();
        let mut found = None;
        for _ in 0..100 {
            let mut url = self.rest.route(&["sandboxes"])?;
            url.query_pairs_mut().append_pair("limit", "100").append_pair("state", "init,provisioning,provisioned,cloning,ready,idle,running,archiving,archived,stopped,resuming");
            if let Some(cursor) = &cursor {
                url.query_pairs_mut().append_pair("cursor", cursor);
            }
            let value = self
                .rest
                .request(Method::GET, url, None, None, None)
                .await?;
            let list = value["sandboxes"]
                .as_array()
                .ok_or(ProviderError::InvalidResponse)?;
            for item in list.iter().filter(|v| v["name"] == name) {
                let machine = Self::machine(item)?;
                if found
                    .as_ref()
                    .is_some_and(|prior: &Machine| prior.id != machine.id)
                {
                    return Err(ProviderError::Conflict);
                }
                found = Some(machine);
            }
            match value["pageInfo"]["nextCursor"].as_str() {
                None => return Ok(found),
                Some(next) if next.is_empty() || !seen.insert(next.to_owned()) => {
                    return Err(ProviderError::InvalidResponse);
                }
                Some(next) => cursor = Some(next.into()),
            }
        }
        // An exhausted scan budget is not evidence of absence after an uncertain create.
        Err(ProviderError::Unavailable)
    }
    async fn allocate(&self, request: &Allocation<'_>) -> Result<Machine, ProviderError> {
        request.validate()?;
        self.verify_artifact(request.artifact, request.artifact_binding)
            .await?;
        if !matches!(request.size, "small" | "default" | "large") {
            return Err(ProviderError::Rejected);
        }
        let value = self
            .rest
            .request(
                Method::POST,
                self.rest.route(&["sandboxes"])?,
                Some(
                    &json!({"name":request.name,"from":request.artifact,"type":request.size,
                "ttlSeconds":request.lifetime_seconds,"noEnv":true,"visibility":"private",
                "labels":{"zuse-source-artifact":request.artifact,"zuse-allocation-name":request.name,"zuse-allocation-operation":request.operation_id}}),
                ),
                Some(request.operation_id),
                None,
            )
            .await?;
        Self::machine(&value["sandbox"]).map_err(|_| ProviderError::OutcomeUnknown)
    }
    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        let value = self
            .call(Method::POST, &["sandboxes", id, "stop"], Some(&json!({})))
            .await?;
        let operation = value
            .get("stop")
            .filter(|v| !v.is_null())
            .or_else(|| value["sandbox"].get("stop"))
            .ok_or(ProviderError::OutcomeUnknown)?;
        let operation_id = text(operation, "id").map_err(|_| ProviderError::OutcomeUnknown)?;
        if !matches!(
            operation["status"].as_str(),
            Some("pending" | "failing" | "completed" | "superseded")
        ) {
            return Err(ProviderError::OutcomeUnknown);
        }
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: Some(operation_id.into()),
            desired: DesiredState::Sleeping,
        })
    }
    async fn resume(
        &self,
        id: &str,
        lifetime_seconds: u32,
    ) -> Result<ProviderOperation, ProviderError> {
        if !(60..=86400).contains(&lifetime_seconds) {
            return Err(ProviderError::Rejected);
        }
        self.call(
            Method::POST,
            &["sandboxes", id, "resume"],
            Some(&json!({"ttlSeconds":lifetime_seconds})),
        )
        .await?;
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Running,
        })
    }
    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        match self
            .rest
            .request(
                Method::DELETE,
                self.rest.route(&["sandboxes", id])?,
                None,
                None,
                Some(id),
            )
            .await
        {
            Ok(_) | Err(ProviderError::NotFound) => {}
            Err(error) => return Err(error),
        }
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Deleted,
        })
    }
    async fn operation(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        if receipt.desired == DesiredState::Sleeping {
            let operation = receipt
                .operation_id
                .as_deref()
                .ok_or(ProviderError::InvalidResponse)?;
            let value = self
                .call(
                    Method::GET,
                    &["sandboxes", &receipt.resource_id, "stops", operation],
                    None,
                )
                .await?;
            let stop = &value["stop"];
            if text(stop, "id")? != operation {
                return Err(ProviderError::InvalidResponse);
            }
            match text(stop, "status")? {
                "pending" => return Ok(OperationState::Pending),
                "failing" => return Ok(OperationState::Retrying),
                "superseded" => return Ok(OperationState::Superseded),
                "completed" => {}
                _ => return Err(ProviderError::InvalidResponse),
            }
        }
        Ok(super::contract::observed(
            receipt,
            self.inspect(&receipt.resource_id).await?.as_ref(),
        ))
    }
    async fn execute(&self, id: &str, command: &str) -> Result<ExecResult, ProviderError> {
        if command.len() > 131072 || command.contains('\0') {
            return Err(ProviderError::Rejected);
        }
        let value = self
            .call(
                Method::POST,
                &["sandboxes", id, "commands"],
                Some(&json!({"command":command,"timeoutSeconds":60})),
            )
            .await?;
        if value["timedOut"] == true {
            return Err(ProviderError::OutcomeUnknown);
        }
        let exit_code = value["exitCode"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or(ProviderError::OutcomeUnknown)?;
        let stdout = value["stdout"]
            .as_str()
            .ok_or(ProviderError::OutcomeUnknown)?
            .as_bytes()
            .to_vec();
        let stderr = value["stderr"]
            .as_str()
            .ok_or(ProviderError::OutcomeUnknown)?
            .as_bytes()
            .to_vec();
        Ok(ExecResult {
            stdout,
            stderr,
            exit_code,
        })
    }
    async fn upload(&self, id: &str, path: &str, contents: &[u8]) -> Result<(), ProviderError> {
        if contents.len() > 1024 * 1024
            || !path.starts_with('/')
            || path.contains(['\r', '\n', '\0'])
        {
            return Err(ProviderError::Rejected);
        }
        self.call(
            Method::PUT,
            &["sandboxes", id, "files"],
            Some(&json!({"path":path,"content":STANDARD.encode(contents),"encoding":"base64"})),
        )
        .await?;
        Ok(())
    }
    /// Live sandboxes (every state the allocation lookup scans). An exhausted
    /// page budget fails the listing rather than returning part of it.
    async fn list_machines(&self) -> Result<Option<Vec<ListedMachine>>, ProviderError> {
        let mut cursor = None::<String>;
        let mut seen = std::collections::HashSet::new();
        let mut ids = std::collections::HashSet::new();
        let mut machines = Vec::new();
        for _ in 0..100 {
            let mut url = self.rest.route(&["sandboxes"])?;
            url.query_pairs_mut().append_pair("limit", "100").append_pair("state", "init,provisioning,provisioned,cloning,ready,idle,running,archiving,archived,stopped,resuming");
            if let Some(cursor) = &cursor {
                url.query_pairs_mut().append_pair("cursor", cursor);
            }
            let value = self
                .rest
                .request(Method::GET, url, None, None, None)
                .await?;
            for item in value["sandboxes"]
                .as_array()
                .ok_or(ProviderError::InvalidResponse)?
            {
                let machine = Self::machine(item)?;
                if ids.insert(machine.id.clone()) {
                    machines.push(ListedMachine {
                        id: machine.id,
                        name: machine.name,
                        state: machine.state,
                        created_at_ms: item["createdAt"]
                            .as_str()
                            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                            .map(|at| at.timestamp_millis()),
                    });
                }
            }
            match value["pageInfo"]["nextCursor"].as_str() {
                None => return Ok(Some(machines)),
                Some(next) if next.is_empty() || !seen.insert(next.to_owned()) => {
                    return Err(ProviderError::InvalidResponse);
                }
                Some(next) => cursor = Some(next.into()),
            }
        }
        Err(ProviderError::Unavailable)
    }
}

pub struct Plugin;
pub static PLUGIN: Plugin = Plugin;
impl super::plugin::ProviderPlugin for Plugin {
    fn manifest(&self) -> &'static super::manifest::ProviderManifest {
        &MANIFEST
    }
    fn connect(
        &self,
        config: &super::plugin::ProviderConfig,
    ) -> Result<std::sync::Arc<dyn super::contract::Provider>, ProviderError> {
        Ok(std::sync::Arc::new(Boat::from_config(config)?))
    }
    fn user_images(
        &self,
        config: &super::plugin::ProviderConfig,
    ) -> Result<
        Option<std::sync::Arc<dyn crate::project_caches::user_images::UserImageBackend>>,
        ProviderError,
    > {
        Ok(Some(std::sync::Arc::new(
            crate::project_caches::user_images::boat::BoatUserImages::on(Boat::from_config(
                config,
            )?),
        )))
    }
}
