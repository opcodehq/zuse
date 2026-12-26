//! Vercel Sandbox (`https://api.vercel.com`): named sandboxes that save their
//! disk when they stop. A sandbox's name is its id; commands go to its
//! current session, and each wake starts a new one.
use super::{
    ExecResult, ListedMachine, Machine, MachineState, ProviderError,
    contract::*,
    drivers::*,
    manifest::{ConfigField, ProviderManifest},
    transport::{Rest, text},
};
use async_trait::async_trait;
use reqwest::{Method, Url};
use serde_json::{Value, json};
use zuse_protocol::cloud_computers::ProviderId;

const PROJECT_FIELD: &str = "project";
const TEAM_FIELD: &str = "team";
const MAX_PAGES: usize = 200;
/// What a session starts with. Every plan allows this much; more depends on
/// the plan, so a computer in use is extended instead.
const SESSION_MS: i64 = 45 * 60 * 1000;
/// Extend a session once less than this is left, well above the interval of
/// the worker that asks.
const EXTEND_BELOW_MS: i64 = 35 * 60 * 1000;
const EXTEND_BY_MS: i64 = 15 * 60 * 1000;

pub const MANIFEST: ProviderManifest = ProviderManifest {
    running_limit: true,
    ..ProviderManifest::sandbox(
        ProviderId::Vercel,
        "Vercel Sandbox",
        "https://vercel.com/account/settings/tokens",
        &[
            ConfigField {
                label: "Access token",
                ..ConfigField::api_key("VERCEL_SANDBOX_TOKEN")
            },
            ConfigField::required(PROJECT_FIELD, "Project ID", "VERCEL_SANDBOX_PROJECT"),
            ConfigField::optional(TEAM_FIELD, "Team ID", "VERCEL_SANDBOX_TEAM"),
        ],
    )
};

pub struct Vercel {
    pub(super) rest: Rest,
    project: String,
    team: Option<String>,
}

impl Vercel {
    pub fn from_config(config: &super::plugin::ProviderConfig) -> Result<Self, ProviderError> {
        let plain = |value: &str| {
            value.len() <= 128
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        };
        let project = config.get(PROJECT_FIELD).ok_or(ProviderError::Rejected)?;
        let team = config.get(TEAM_FIELD).filter(|team| !team.is_empty());
        if !plain(project) || !team.is_none_or(plain) {
            return Err(ProviderError::Rejected);
        }
        Ok(Self {
            rest: Rest::new(
                "https://api.vercel.com",
                config.api_key_for(MANIFEST.id)?,
                "Authorization",
                true,
            )?,
            project: project.into(),
            team: team.map(str::to_owned),
        })
    }

    fn url(&self, segments: &[&str], query: &[(&str, &str)]) -> Result<Url, ProviderError> {
        let mut url = self.rest.route(segments)?;
        let team = self.team.as_deref().map(|team| ("teamId", team));
        if team.is_some() || !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query).extend_pairs(team);
        }
        Ok(url)
    }

    async fn call(
        &self,
        method: Method,
        segments: &[&str],
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Value, ProviderError> {
        self.rest
            .request_headers(method, self.url(segments, query)?, body, &[])
            .await
    }

    /// The sandbox and its session. `resume` starts a stopped one.
    async fn get(&self, id: &str, resume: bool) -> Result<Value, ProviderError> {
        let mut query = vec![("projectId", self.project.as_str())];
        if resume {
            query.push(("resume", "true"));
        }
        let value = self
            .call(Method::GET, &["v2", "sandboxes", id], &query, None)
            .await?;
        if text(&value["sandbox"], "name")? != id {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(value)
    }

    /// The session commands go to. A sandbox that is not running has none.
    async fn session(&self, id: &str) -> Result<String, ProviderError> {
        let value = self.get(id, false).await?;
        if value["sandbox"]["status"] != "running" {
            return Err(ProviderError::Unavailable);
        }
        Ok(text(&value["sandbox"], "currentSessionId")?.into())
    }

    fn machine(sandbox: &Value, session: &Value) -> Result<Machine, ProviderError> {
        let name = text(sandbox, "name")?;
        let state = match text(sandbox, "status")? {
            "running" if session["status"] == "pending" => MachineState::Starting,
            "running" => MachineState::Running,
            "stopping" => MachineState::Starting,
            "stopped" => MachineState::Stopped,
            other => MachineState::Unknown(other.into()),
        };
        Ok(Machine {
            id: name.into(),
            name: name.into(),
            state,
            vcpu: sandbox["vcpus"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok()),
            memory_bytes: sandbox["memory"]
                .as_u64()
                .and_then(|mib| mib.checked_mul(1024 * 1024)),
        })
    }
}

#[async_trait]
impl Provider for Vercel {
    fn id(&self) -> ProviderId {
        MANIFEST.id
    }

    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        match self.get(id, false).await {
            Ok(value) => Self::machine(&value["sandbox"], &value["session"]).map(Some),
            Err(ProviderError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn find_allocation(&self, name: &str) -> Result<Option<Machine>, ProviderError> {
        self.inspect(name).await
    }

    async fn list_machines(&self) -> Result<Option<Vec<ListedMachine>>, ProviderError> {
        let mut out = vec![];
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut query = vec![("project", self.project.as_str()), ("limit", "50")];
            if let Some(cursor) = &cursor {
                query.push(("cursor", cursor));
            }
            let page = self
                .call(Method::GET, &["v2", "sandboxes"], &query, None)
                .await?;
            for row in page["sandboxes"]
                .as_array()
                .ok_or(ProviderError::InvalidResponse)?
            {
                let machine = Self::machine(row, &Value::Null)?;
                out.push(ListedMachine {
                    id: machine.id,
                    name: machine.name,
                    state: machine.state,
                    created_at_ms: row["createdAt"].as_i64(),
                });
            }
            match page["pagination"]["next"].as_str() {
                None => return Ok(Some(out)),
                next if next == cursor.as_deref() => break,
                next => cursor = next.map(str::to_owned),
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
        let value = self
            .call(
                Method::GET,
                &["v2", "sandboxes", "snapshots", artifact],
                &[],
                None,
            )
            .await?;
        if value["snapshot"]["status"] == "created" {
            Ok(())
        } else {
            Err(ProviderError::Rejected)
        }
    }

    async fn allocate(&self, request: &Allocation<'_>) -> Result<Machine, ProviderError> {
        request.validate()?;
        check_artifact(request.artifact, request.artifact_binding)?;
        let (_, memory) = size(request.size)?;
        let value = self
            .call(
                Method::POST,
                &["v3", "sandboxes"],
                &[],
                Some(&json!({
                    "name": request.name,
                    "projectId": self.project,
                    "source": {"type": "snapshot", "snapshotId": request.artifact},
                    // Vercel gives exactly 2 GiB for each vCPU.
                    "resources": {"vcpus": memory / 2048, "memory": memory},
                    "timeout": SESSION_MS,
                    // Its disk is the computer: keep the newest save forever.
                    "persistent": true,
                    "snapshotExpiration": 0,
                    "keepLastSnapshots": {"count": 1},
                    "tags": {OPERATION_LABEL: request.operation_id},
                })),
            )
            .await?;
        Self::machine(&value["sandbox"], &value["session"])
            .map_err(|_| ProviderError::OutcomeUnknown)
    }

    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        let value = self.get(id, false).await?;
        if value["sandbox"]["status"] == "running" {
            let session = text(&value["sandbox"], "currentSessionId")?;
            self.call(
                Method::POST,
                &["v2", "sandboxes", "sessions", session, "stop"],
                &[],
                None,
            )
            .await?;
        }
        Ok(receipt(id, DesiredState::Sleeping))
    }

    async fn resume(
        &self,
        id: &str,
        lifetime_seconds: u32,
    ) -> Result<ProviderOperation, ProviderError> {
        check_lifetime(lifetime_seconds)?;
        // A GET, but one that starts a machine: a lost answer is unknown.
        self.get(id, true).await.map_err(|error| match error {
            ProviderError::Unavailable | ProviderError::InvalidResponse => {
                ProviderError::OutcomeUnknown
            }
            error => error,
        })?;
        Ok(receipt(id, DesiredState::Running))
    }

    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        deleted(
            id,
            self.call(
                Method::DELETE,
                &["v2", "sandboxes", id],
                &[
                    ("projectId", self.project.as_str()),
                    ("deleteOrphanSnapshots", "true"),
                ],
                None,
            )
            .await,
        )
    }

    async fn operation(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        inspected(receipt, Inspected::Any, self.inspect(&receipt.resource_id)).await
    }

    async fn execute(&self, id: &str, command: &str) -> Result<ExecResult, ProviderError> {
        check_command(command)?;
        let session = self.session(id).await?;
        let events = self
            .rest
            .request_lines(
                Method::POST,
                self.url(&["v2", "sandboxes", "sessions", &session, "cmd"], &[])?,
                Some(&json!({
                    "command": "/bin/sh",
                    "args": ["-c", command],
                    "sudo": true,
                    "wait": true,
                    "logs": true,
                    "timeout": COMMAND_SECONDS * 1000,
                })),
                &[("Accept", "application/x-ndjson")],
                COMMAND_WAIT,
            )
            .await?;
        let (mut stdout, mut stderr, mut exit_code) = (vec![], vec![], None);
        for event in &events {
            match event["stream"].as_str() {
                Some("stdout") => stdout.extend(event["data"].as_str().unwrap_or("").bytes()),
                Some("stderr") => stderr.extend(event["data"].as_str().unwrap_or("").bytes()),
                Some(_) => return Err(ProviderError::OutcomeUnknown),
                // Told when the command starts, without a code, and at its end.
                None => exit_code = event["command"]["exitCode"].as_i64().or(exit_code),
            }
        }
        exec_result(exit_code, stdout, stderr)
    }

    async fn upload(&self, id: &str, path: &str, contents: &[u8]) -> Result<(), ProviderError> {
        upload_by_shell(self, id, path, contents).await
    }

    async fn keep_running(&self, id: &str) -> Result<(), ProviderError> {
        let value = self.get(id, false).await?;
        let sandbox = &value["sandbox"];
        let left = sandbox["expiresAt"]
            .as_i64()
            .map(|at| at - chrono::Utc::now().timestamp_millis());
        if sandbox["status"] != "running" || left.is_some_and(|left| left > EXTEND_BELOW_MS) {
            return Ok(());
        }
        let session = text(sandbox, "currentSessionId")?;
        self.call(
            Method::POST,
            &["v2", "sandboxes", "sessions", session, "extend-timeout"],
            &[],
            Some(&json!({"duration": EXTEND_BY_MS})),
        )
        .await
        .map(|_| ())
    }
}

plugin!(Vercel);
