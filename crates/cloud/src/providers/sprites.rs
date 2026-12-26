//! Sprites (`https://api.sprites.dev/v1`, version 2): Fly.io's sandboxes,
//! forked from a checkpoint of a template Sprite. A Sprite's name is its id.
//!
//! An artifact is `SPRITE@CHECKPOINT`.
use super::{
    ExecResult, ListedMachine, Machine, MachineState, ProviderError,
    contract::*,
    drivers::*,
    manifest::{ConfigField, ProviderManifest},
    transport::{Rest, text},
};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::Method;
use serde_json::{Value, json};
use std::time::Duration;
use zuse_protocol::cloud_computers::ProviderId;

const VERSION: &[(&str, &str)] = &[("Sprites-Api-Version", "2026-12-01")];
const MAX_PAGES: usize = 40;
/// Fork, start and stop stream their progress and end with the outcome.
const CHANGE_WAIT: Duration = Duration::from_secs(120);

/// No memory sleep: a Sprite over 16 GiB cannot be suspended, and Sprites
/// then stops it instead, losing the memory a memory sleep promises.
pub const MANIFEST: ProviderManifest = ProviderManifest::sandbox(
    ProviderId::Sprites,
    "Sprites",
    "https://fly.io/dashboard",
    &[ConfigField {
        label: "Token",
        ..ConfigField::api_key("SPRITES_TOKEN")
    }],
);

pub struct Sprites {
    pub(super) rest: Rest,
}

impl Sprites {
    pub fn from_config(config: &super::plugin::ProviderConfig) -> Result<Self, ProviderError> {
        Ok(Self {
            rest: Rest::new(
                "https://api.sprites.dev/v1",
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
            .request_headers(method, self.rest.route(segments)?, body, VERSION)
            .await
    }

    /// A streamed change: its events, once it has ended without an error.
    async fn stream(
        &self,
        segments: &[&str],
        body: &Value,
        wait: Duration,
    ) -> Result<Vec<Value>, ProviderError> {
        let url = self.rest.route(segments)?;
        let events = self
            .rest
            .request_lines(Method::POST, url, Some(body), VERSION, wait)
            .await?;
        if let Some(error) = events.iter().find(|event| event["type"] == "error") {
            tracing::warn!(code = ?error["error"]["code"].as_str(), "Sprites refused a change");
            return Err(match error["error"]["code"].as_str() {
                Some("not_found") => ProviderError::NotFound,
                Some("rate_limited" | "concurrency_limited") => ProviderError::RateLimited,
                _ => ProviderError::OutcomeUnknown,
            });
        }
        Ok(events)
    }

    fn machine(value: &Value) -> Result<Option<Machine>, ProviderError> {
        let name = text(value, "name")?;
        let state = match text(value, "status")? {
            "deleting" => return Ok(None),
            "running" => MachineState::Running,
            "suspended" => MachineState::Paused,
            "warm" | "cold" => MachineState::Stopped,
            other => MachineState::Unknown(other.into()),
        };
        Ok(Some(Machine {
            id: name.into(),
            name: name.into(),
            state,
            vcpu: value["config"]["max_cpus"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok()),
            memory_bytes: value["config"]["max_ram_gb"]
                .as_f64()
                .map(|gib| (gib * f64::from(1 << 30)) as u64),
        }))
    }

    fn template(artifact: &str) -> Result<(&str, &str), ProviderError> {
        match artifact.split_once('@') {
            Some((sprite, checkpoint)) if !sprite.is_empty() && !checkpoint.is_empty() => {
                Ok((sprite, checkpoint))
            }
            _ => Err(ProviderError::Rejected),
        }
    }
}

#[async_trait]
impl Provider for Sprites {
    fn id(&self) -> ProviderId {
        MANIFEST.id
    }

    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        match self.call(Method::GET, &["sprites", id], None).await {
            Ok(value) if text(&value, "name")? != id => Err(ProviderError::InvalidResponse),
            Ok(value) => Self::machine(&value),
            Err(ProviderError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn find_allocation(&self, name: &str) -> Result<Option<Machine>, ProviderError> {
        self.inspect(name).await
    }

    async fn list_machines(&self) -> Result<Option<Vec<ListedMachine>>, ProviderError> {
        let mut out = vec![];
        let mut token: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut url = self.rest.route(&["sprites"])?;
            url.query_pairs_mut().append_pair("max_results", "500");
            if let Some(token) = &token {
                url.query_pairs_mut()
                    .append_pair("continuation_token", token);
            }
            let page = self
                .rest
                .request_headers(Method::GET, url, None, VERSION)
                .await?;
            for row in page["sprites"]
                .as_array()
                .ok_or(ProviderError::InvalidResponse)?
            {
                if let Some(machine) = Self::machine(row)? {
                    out.push(ListedMachine {
                        id: machine.id,
                        name: machine.name,
                        state: machine.state,
                        created_at_ms: row["created_at_ms"].as_i64(),
                    });
                }
            }
            match page["next_continuation_token"].as_str() {
                None if page["has_more"] != true => return Ok(Some(out)),
                next if next.is_none() || next == token.as_deref() => break,
                next => token = next.map(str::to_owned),
            }
        }
        Err(ProviderError::InvalidResponse)
    }

    async fn verify_artifact(
        &self,
        artifact: &str,
        binding: Option<&super::artifact::ArtifactBinding>,
    ) -> Result<(), ProviderError> {
        check_artifact(artifact, binding)?;
        let (sprite, checkpoint) = Self::template(artifact)?;
        self.call(
            Method::GET,
            &["sprites", sprite, "checkpoints", checkpoint],
            None,
        )
        .await
        .map(|_| ())
    }

    async fn allocate(&self, request: &Allocation<'_>) -> Result<Machine, ProviderError> {
        request.validate()?;
        check_artifact(request.artifact, request.artifact_binding)?;
        let (sprite, checkpoint) = Self::template(request.artifact)?;
        let (vcpus, memory) = size(request.size)?;
        self.stream(
            &["sprites", sprite, "fork"],
            &json!({"id": checkpoint, "new_sprite_name": request.name}),
            CHANGE_WAIT,
        )
        .await?;
        // A fork takes its template's settings and starts out stopped. It is
        // of no use until it has its own size and stays awake while its
        // runtime works: background work does not count as use to Sprites.
        let configured = self
            .call(
                Method::PUT,
                &["sprites", request.name],
                Some(&json!({
                    "config": {
                        "auto_idle": false,
                        "max_cpus": vcpus,
                        "max_ram_gb": memory / 1024,
                    },
                })),
            )
            .await;
        let started = match configured {
            Ok(_) => {
                self.stream(&["sprites", request.name, "start"], &json!({}), CHANGE_WAIT)
                    .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = started {
            // Left behind, it would be found by name and used as it is.
            self.delete(request.name)
                .await
                .map_err(|_| ProviderError::OutcomeUnknown)?;
            return Err(error);
        }
        Ok(Machine {
            id: request.name.into(),
            name: request.name.into(),
            state: MachineState::Starting,
            vcpu: Some(vcpus),
            memory_bytes: Some(u64::from(memory) * 1024 * 1024),
        })
    }

    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.stream(&["sprites", id, "stop"], &json!({}), CHANGE_WAIT)
            .await?;
        Ok(receipt(id, DesiredState::Sleeping))
    }

    async fn resume(
        &self,
        id: &str,
        lifetime_seconds: u32,
    ) -> Result<ProviderOperation, ProviderError> {
        check_lifetime(lifetime_seconds)?;
        self.stream(&["sprites", id, "start"], &json!({}), CHANGE_WAIT)
            .await?;
        Ok(receipt(id, DesiredState::Running))
    }

    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        deleted(id, self.call(Method::DELETE, &["sprites", id], None).await)
    }

    async fn operation(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        inspected(receipt, Inspected::Any, self.inspect(&receipt.resource_id)).await
    }

    async fn execute(&self, id: &str, command: &str) -> Result<ExecResult, ProviderError> {
        check_command(command)?;
        let events = self
            .stream(
                &["sprites", id, "exec"],
                &json!({
                    "command": command,
                    "user": "root",
                    "stream": false,
                    "output_encoding": "base64",
                    "timeout_ms": COMMAND_SECONDS * 1000,
                }),
                COMMAND_WAIT,
            )
            .await?;
        let done = events
            .iter()
            .find(|event| event["type"] == "exec")
            .filter(|event| event["truncated"] != true)
            .ok_or(ProviderError::OutcomeUnknown)?;
        let output = |name: &str| {
            STANDARD
                .decode(done[name].as_str().unwrap_or_default())
                .map_err(|_| ProviderError::OutcomeUnknown)
        };
        exec_result(
            done["exit_status"].as_i64(),
            output("stdout")?,
            output("stderr")?,
        )
    }

    async fn upload(&self, id: &str, path: &str, contents: &[u8]) -> Result<(), ProviderError> {
        upload_by_shell(self, id, path, contents).await
    }
}

plugin!(Sprites);
