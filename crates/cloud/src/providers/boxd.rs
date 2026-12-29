//! Direct Boxd gRPC-web adapter, compatible with SDK 0.2.14.
//! No mutation retries: allocation/command outcomes belong to the leased reconciler.
use super::{
    ExecResult, Machine, MachineState, ProviderError, boxd_wire as wire, transport::beginning,
};
use futures::StreamExt;
use prost::Message;
use serde::Deserialize;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;

const SERVICE: &str = "boxd.api.v1.BoxdApi";
const MAX_RESPONSE: usize = 8 * 1024 * 1024;

struct Token {
    value: String,
    expires_at: u64,
}

pub const MANIFEST: super::manifest::ProviderManifest = super::manifest::ProviderManifest {
    config: &[
        super::manifest::ConfigField::api_key("BOXD_API_KEY"),
        super::manifest::ConfigField::optional("organization", "Organization", "BOXD_ORG"),
        super::manifest::ConfigField {
            // Managed base snapshots live in one cluster; the default endpoint
            // answers NOT_FOUND for them, so every create would be rejected.
            managed_preflight: Some("BOXD_BASE_URL is required when BOXD_API_KEY is set"),
            ..super::manifest::ConfigField::optional("base_url", "API address", "BOXD_BASE_URL")
        },
        super::manifest::ConfigField::optional("sleep_mode", "Sleep mode", SleepMode::ENV),
    ],
    id: zuse_protocol::cloud_computers::ProviderId::Boxd,
    label: "Boxd",
    keys_url: "https://app.boxd.sh",
    layout: super::manifest::MachineLayout::Root,
    memory_sleep: true,
    first_start: super::manifest::FirstStart::SnapshotResume,
    initial_bootstrap: Some("stopped-memory-snapshot-v1"),
    bootstrap_prelude: None,
    artifact_binding: super::manifest::ArtifactBinding::Forbidden,
    images: super::manifest::ImageStrategy::Snapshot,
    project_preparation: Some(super::manifest::ProjectPreparation {
        not_configured: "project_preparation_boxd_not_configured",
    }),
    running_limit: false,
    applies_size: true,
    legacy_controller: true,
    archive_recovery: true,
};

/// Infrastructure credentials stay server-side and are deliberately not Debug/Serialize.
pub struct Boxd {
    http: reqwest::Client,
    api_key: String,
    organization: String,
    endpoint: String,
    exchange_url: String,
    token: Mutex<Option<Token>>,
    /// Machines found outside `endpoint` (created before a cluster override),
    /// by ID; their calls go where they live.
    regions: std::sync::Mutex<std::collections::HashMap<String, String>>,
    /// The cluster to search when an override does not know a machine.
    default_endpoint: String,
    /// How many times, and how far apart, allocation re-reads a resized
    /// machine before giving up on it reaching its plan size.
    pub(crate) size_checks: (u32, Duration),
    /// How a computer whose runtime parked in memory goes to sleep.
    memory_sleep: SleepMode,
}

/// How Boxd keeps a parked runtime's memory while its computer sleeps.
///
/// Hibernate writes memory to disk and `WakeVm` restores it: the same
/// processes continue on the same boot, and while asleep only disk is billed.
/// Standby (`SuspendVm`) keeps memory resident and bills RAM for the whole
/// sleep, for a wake that is not measurably faster (staging matrix
/// 2026-12-03, 1 to 60 minutes asleep). Standby stays selectable so a rollback
/// needs no code deploy: `ZUSE_CLOUD_BOXD_SLEEP_MODE=standby`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SleepMode {
    #[default]
    Hibernate,
    Standby,
}
impl SleepMode {
    pub const ENV: &'static str = "ZUSE_CLOUD_BOXD_SLEEP_MODE";
    /// Unset or blank is the default; anything unrecognised is refused.
    pub fn parse(raw: Option<&str>) -> Result<Self, ProviderError> {
        match raw.map(str::trim) {
            None | Some("") => Ok(Self::default()),
            Some(value) if value.eq_ignore_ascii_case("hibernate") => Ok(Self::Hibernate),
            Some(value) if value.eq_ignore_ascii_case("standby") => Ok(Self::Standby),
            Some(_) => Err(ProviderError::Rejected),
        }
    }
}

/// Boxd's default cluster, where machines created without an override live.
const DEFAULT_ENDPOINT: &str = "https://boxd.sh:9443";

#[derive(Clone, Debug)]
pub struct Usage {
    pub machine_id: String,
    pub vcpu: u32,
    pub memory_bytes: u64,
    pub cost_micros: i64,
    pub complete: bool,
    /// Seconds spent running (not standby, hibernated or stopped).
    pub running_seconds: u64,
    /// Seconds spent in standby (`suspended`): memory resident and billed.
    pub standby_seconds: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotState {
    Pending,
    Ready,
    Failed,
}
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub id: String,
    pub name: String,
    pub version: u64,
    pub state: SnapshotState,
    pub size_bytes: u64,
    pub vcpu: u32,
    pub memory_bytes: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}
#[derive(Clone, Debug)]
pub struct SnapshotCapture {
    pub id: String,
    pub name: String,
    pub version: u64,
    pub state: SnapshotState,
}
impl Boxd {
    /// SDK-compatible cluster override; infrastructure secrets never follow redirects.
    pub fn with_base_url(mut self, base: &str) -> Result<Self, ProviderError> {
        let mut url = reqwest::Url::parse(base).map_err(|_| ProviderError::Rejected)?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(ProviderError::Rejected);
        }
        self.endpoint = url.as_str().trim_end_matches('/').to_owned();
        let host = url.host_str().ok_or(ProviderError::Rejected)?.to_owned();
        let single = host == "localhost"
            || host.starts_with("app.")
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok();
        if !single {
            url.set_host(Some(&format!("app.{host}")))
                .map_err(|_| ProviderError::Rejected)?;
            url.set_port(None).map_err(|_| ProviderError::Rejected)?;
        }
        url.set_path("/api/v1/auth/token");
        self.exchange_url = url.into();
        Ok(self)
    }

    pub async fn organization_usage(
        &self,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<Vec<Usage>, ProviderError> {
        let (since, until) = usage_bounds(start_ms, end_ms)?;
        let report: wire::OrgUsageResponse = self
            .unary(
                "GetOrgUsage",
                wire::OrgUsageRequest {
                    org: self.organization.clone(),
                    since,
                    until,
                },
                false,
            )
            .await?;
        validate_usage_period(
            report.period_start,
            report.period_end,
            &report.currency,
            since,
            until,
        )?;
        if report.total_cost_micro < 0 {
            return Err(ProviderError::InvalidResponse);
        }
        report.vms.into_iter().map(usage).collect()
    }

    pub async fn machine_usage(
        &self,
        id: &str,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<Usage, ProviderError> {
        machine_id(id)?;
        let (since, until) = usage_bounds(start_ms, end_ms)?;
        let report: wire::VmUsageResponse = self
            .unary_on(
                id,
                "GetVmUsage",
                wire::VmUsageRequest {
                    vm_id: id.to_owned(),
                    org: self.organization.clone(),
                    since,
                    until,
                },
                false,
            )
            .await?;
        validate_usage_period(
            report.period_start,
            report.period_end,
            &report.currency,
            since,
            until,
        )?;
        let report = usage(report.usage.ok_or(ProviderError::InvalidResponse)?)?;
        if report.machine_id != id || !report.complete {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(report)
    }

    #[cfg(test)]
    pub(crate) fn set_test_default_endpoint(&mut self, endpoint: String) {
        self.default_endpoint = endpoint;
    }

    #[cfg(test)]
    pub(crate) fn set_test_endpoint(&mut self, endpoint: String) {
        // No fallback cluster unless a test sets one.
        self.default_endpoint = endpoint.clone();
        self.exchange_url = format!("{endpoint}/token");
        self.endpoint = endpoint;
    }

    #[cfg(feature = "local-acceptance")]
    pub fn with_local_usage_endpoint(mut self) -> anyhow::Result<Self> {
        let directory = crate::local_acceptance::directory_origin()?;
        let endpoint = directory.join("boxd/")?;
        self.endpoint = endpoint.as_str().trim_end_matches('/').to_owned();
        self.default_endpoint = self.endpoint.clone();
        self.exchange_url = endpoint.join("token")?.into();
        Ok(self)
    }

    pub fn new(api_key: String, organization: Option<String>) -> Result<Self, ProviderError> {
        if api_key.is_empty() || api_key.len() > 4096 {
            return Err(ProviderError::Rejected);
        }
        Ok(Self {
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(60))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| ProviderError::Unavailable)?,
            api_key,
            organization: organization.unwrap_or_default(),
            endpoint: DEFAULT_ENDPOINT.into(),
            exchange_url: "https://app.boxd.sh/api/v1/auth/token".into(),
            token: Mutex::new(None),
            regions: Default::default(),
            default_endpoint: DEFAULT_ENDPOINT.into(),
            size_checks: (10, Duration::from_millis(500)),
            memory_sleep: SleepMode::default(),
        })
    }

    /// The adapter for a connection: API key, organization and endpoint.
    /// Sleep mode is a lifecycle setting, applied by [`PLUGIN`] only.
    pub fn from_config(config: &super::plugin::ProviderConfig) -> Result<Self, ProviderError> {
        let provider = Self::new(
            config.api_key_for(MANIFEST.id)?,
            config.get("organization").map(str::to_owned),
        )?;
        match config.get("base_url") {
            Some(base) => provider.with_base_url(base),
            None => Ok(provider),
        }
    }

    pub fn with_sleep_mode(mut self, mode: SleepMode) -> Self {
        self.memory_sleep = mode;
        self
    }
    pub fn sleep_mode(&self) -> SleepMode {
        self.memory_sleep
    }

    async fn token(&self) -> Result<String, ProviderError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ProviderError::Unavailable)?
            .as_secs();
        let mut cached = self.token.lock().await;
        if let Some(token) = cached
            .as_ref()
            .filter(|token| token.expires_at > now.saturating_add(300))
        {
            return Ok(token.value.clone());
        }
        let response = self
            .http
            .post(&self.exchange_url)
            .timeout(Duration::from_secs(15))
            .json(&serde_json::json!({"api_key":self.api_key}))
            .send()
            .await
            .map_err(|_| ProviderError::Unavailable)?;
        match response.status().as_u16() {
            200 => {}
            401 | 403 => return Err(ProviderError::Rejected),
            429 => {
                refused("token", &beginning(response).await);
                return Err(ProviderError::RateLimited);
            }
            _ => return Err(ProviderError::Unavailable),
        }
        #[derive(Deserialize)]
        struct Exchange {
            token: String,
            expires_at: u64,
        }
        let body = read_body(response, 64 * 1024).await?;
        let token: Exchange =
            serde_json::from_slice(&body).map_err(|_| ProviderError::InvalidResponse)?;
        if token.token.is_empty() || token.token.len() > 16384 || token.expires_at <= now {
            return Err(ProviderError::InvalidResponse);
        }
        let value = token.token.clone();
        *cached = Some(Token {
            value: token.token,
            expires_at: token.expires_at,
        });
        Ok(value)
    }

    /// Where calls about `machine` go: its recorded cluster, else the configured one.
    fn endpoint_for(&self, machine: &str) -> String {
        self.regions
            .lock()
            .ok()
            .and_then(|regions| regions.get(machine).cloned())
            .unwrap_or_else(|| self.endpoint.clone())
    }

    async fn call(
        &self,
        method: &str,
        message: impl Message,
        mutation: bool,
    ) -> Result<Vec<Vec<u8>>, ProviderError> {
        let endpoint = self.endpoint.clone();
        self.call_at(&endpoint, method, message, mutation).await
    }

    async fn call_at(
        &self,
        endpoint: &str,
        method: &str,
        message: impl Message,
        mutation: bool,
    ) -> Result<Vec<Vec<u8>>, ProviderError> {
        let payload = message.encode_to_vec();
        if payload.len() > MAX_RESPONSE {
            return Err(ProviderError::Rejected);
        }
        let token = self.token().await?;
        let response = self
            .http
            .post(format!("{endpoint}/{SERVICE}/{method}"))
            .header("content-type", "application/grpc-web+proto")
            .header("x-grpc-web", "1")
            .bearer_auth(token)
            .body(frame(&payload))
            .send()
            .await
            .map_err(|_| {
                if mutation {
                    ProviderError::OutcomeUnknown
                } else {
                    ProviderError::Unavailable
                }
            })?;
        if let Some(status) = response.headers().get("grpc-status") {
            let status = status
                .to_str()
                .map_err(|_| ProviderError::InvalidResponse)?;
            check_status(
                status.parse().map_err(|_| ProviderError::InvalidResponse)?,
                mutation,
            )
            .inspect_err(|error| {
                if *error == ProviderError::RateLimited {
                    let said = response.headers().get("grpc-message");
                    refused(method, said.and_then(|v| v.to_str().ok()).unwrap_or(""));
                }
            })?;
        }
        match response.status().as_u16() {
            200 => {}
            401 | 403 => return Err(ProviderError::Rejected),
            429 => {
                refused(method, &beginning(response).await);
                return Err(ProviderError::RateLimited);
            }
            _ => {
                return Err(if mutation {
                    ProviderError::OutcomeUnknown
                } else {
                    ProviderError::Unavailable
                });
            }
        }
        let header_status = response
            .headers()
            .get("grpc-status")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse().ok());
        let body = read_body(response, MAX_RESPONSE).await.map_err(|error| {
            if mutation
                && matches!(
                    error,
                    ProviderError::Unavailable | ProviderError::InvalidResponse
                )
            {
                ProviderError::OutcomeUnknown
            } else {
                error
            }
        })?;
        parse_frames(&body, header_status, mutation).map_err(|error| {
            if error == ProviderError::RateLimited {
                refused(method, &trailer_message(&body));
            }
            if mutation && error == ProviderError::InvalidResponse {
                ProviderError::OutcomeUnknown
            } else {
                error
            }
        })
    }

    async fn unary<T: Message + Default>(
        &self,
        method: &str,
        request: impl Message,
        mutation: bool,
    ) -> Result<T, ProviderError> {
        let endpoint = self.endpoint.clone();
        self.unary_at(&endpoint, method, request, mutation).await
    }

    /// [`Self::unary`] for a call about one machine, sent to its cluster.
    async fn unary_on<T: Message + Default>(
        &self,
        machine: &str,
        method: &str,
        request: impl Message,
        mutation: bool,
    ) -> Result<T, ProviderError> {
        let endpoint = self.endpoint_for(machine);
        self.unary_at(&endpoint, method, request, mutation).await
    }

    async fn unary_at<T: Message + Default>(
        &self,
        endpoint: &str,
        method: &str,
        request: impl Message,
        mutation: bool,
    ) -> Result<T, ProviderError> {
        let mut messages = self.call_at(endpoint, method, request, mutation).await?;
        if messages.len() != 1 {
            return Err(if mutation {
                ProviderError::OutcomeUnknown
            } else {
                ProviderError::InvalidResponse
            });
        }
        T::decode(messages.pop().unwrap().as_slice()).map_err(|_| {
            if mutation {
                ProviderError::OutcomeUnknown
            } else {
                ProviderError::InvalidResponse
            }
        })
    }

    /// One capture attempt only. Reusing a name bumps its version at the provider;
    /// reconcilers must inspect a build-unique name after any uncertain result.
    pub async fn create_snapshot(
        &self,
        machine: &str,
        name: &str,
    ) -> Result<SnapshotCapture, ProviderError> {
        machine_id(machine)?;
        snapshot_reference(name)?;
        let captured: wire::CreateSnapshotResponse = self
            .unary_on(
                machine,
                "CreateSnapshot",
                wire::CreateSnapshotRequest {
                    vm: machine.into(),
                    name: name.into(),
                },
                true,
            )
            .await?;
        if captured.snapshot_id.is_empty()
            || captured.name != name
            || captured.version == 0
            || captured.version > 9_007_199_254_740_991
        {
            return Err(ProviderError::OutcomeUnknown);
        }
        let state = snapshot_state(&captured.status).map_err(|_| ProviderError::OutcomeUnknown)?;
        Ok(SnapshotCapture {
            id: captured.snapshot_id,
            name: captured.name,
            version: captured.version,
            state,
        })
    }
    /// Metadata reads neither wake a machine nor retry snapshot capture.
    pub async fn inspect_snapshot(
        &self,
        reference: &str,
    ) -> Result<Option<Snapshot>, ProviderError> {
        snapshot_reference(reference)?;
        let response: wire::SnapshotResponse = match self
            .unary(
                "GetSnapshot",
                wire::SnapshotRequest {
                    name: reference.into(),
                    org: self.organization.clone(),
                },
                false,
            )
            .await
        {
            Err(ProviderError::NotFound) => return Ok(None),
            other => other?,
        };
        let Some(snapshot) = response.snapshot else {
            return Ok(None);
        };
        if snapshot.snapshot_id.is_empty()
            || (snapshot.snapshot_id != reference && snapshot.name != reference)
            || snapshot.name.is_empty()
            || snapshot.version > 9_007_199_254_740_991
            || snapshot.created_at < 0
            || snapshot.updated_at < snapshot.created_at
        {
            return Err(ProviderError::InvalidResponse);
        }
        let state = snapshot_state(&snapshot.status)?;
        if state == SnapshotState::Ready && snapshot.version == 0 {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(Some(Snapshot {
            id: snapshot.snapshot_id,
            name: snapshot.name,
            version: snapshot.version,
            state,
            size_bytes: snapshot.size_bytes,
            vcpu: snapshot.vcpu,
            memory_bytes: snapshot.memory_bytes,
            created_at_ms: snapshot.created_at,
            updated_at_ms: snapshot.updated_at,
        }))
    }
    pub async fn delete_snapshot(&self, reference: &str) -> Result<(), ProviderError> {
        snapshot_reference(reference)?;
        match self
            .unary::<wire::Empty>(
                "DeleteSnapshot",
                wire::SnapshotRequest {
                    name: reference.into(),
                    org: self.organization.clone(),
                },
                true,
            )
            .await
        {
            Ok(_) | Err(ProviderError::NotFound) => Ok(()),
            Err(error) => Err(error),
        }
    }
    /// Check the created machine's recorded provenance, not just the current
    /// snapshot head. This detects a capture/version change racing allocation.
    pub async fn verify_initial_snapshot_source(
        &self,
        machine: &str,
        artifact: &str,
        name: &str,
    ) -> Result<(), ProviderError> {
        let snapshot = self
            .inspect_snapshot(artifact)
            .await?
            .ok_or(ProviderError::Rejected)?;
        if snapshot.state != SnapshotState::Ready || snapshot.version == 0 {
            return Err(ProviderError::Rejected);
        }
        let details: wire::MachineDetails = self
            .unary_on(machine, "GetVm", machine_id(machine)?, false)
            .await?;
        let source = details.source_info.ok_or(ProviderError::Rejected)?;
        if details.vm_id != machine
            || details.name != name
            || details.status != "running"
            || source.kind != "snapshot"
            || source.id != snapshot.id
            || source.version != snapshot.version
        {
            return Err(ProviderError::Rejected);
        }
        Ok(())
    }
    pub async fn verify_snapshot_source(
        &self,
        machine: &str,
        snapshot: &str,
        version: u64,
    ) -> Result<(), ProviderError> {
        machine_id(machine)?;
        snapshot_reference(snapshot)?;
        if version == 0 || version > 9_007_199_254_740_991 {
            return Err(ProviderError::Rejected);
        }
        let details: wire::MachineDetails = self
            .unary_on(machine, "GetVm", machine_id(machine)?, false)
            .await?;
        let source = details.source_info.ok_or(ProviderError::Rejected)?;
        if details.vm_id != machine
            || source.kind != "snapshot"
            || source.id != snapshot
            || source.version != version
        {
            return Err(ProviderError::Rejected);
        }
        Ok(())
    }

    pub async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        let mut found = self
            .unary_on::<wire::MachineDetails>(id, "GetVm", machine_id(id)?, false)
            .await;
        // A cluster override only sees its own machines. One created before
        // it (in the default cluster) is not missing: find it there and keep
        // sending its calls there.
        let fallback = self.default_endpoint.clone();
        if matches!(found, Err(ProviderError::NotFound)) && self.endpoint_for(id) != fallback {
            found = self
                .unary_at::<wire::MachineDetails>(&fallback, "GetVm", machine_id(id)?, false)
                .await;
            if found.is_ok() {
                if let Ok(mut regions) = self.regions.lock() {
                    regions.insert(id.to_owned(), fallback);
                }
            }
        }
        match found {
            Err(ProviderError::NotFound) => Ok(None),
            Ok(machine) if !machine.vm_id.is_empty() => Ok(Some(Machine {
                id: machine.vm_id,
                name: machine.name,
                state: machine_state(machine.status),
                vcpu: (machine.vcpu > 0).then_some(machine.vcpu),
                memory_bytes: (machine.memory_bytes > 0).then_some(machine.memory_bytes),
            })),
            Ok(_) => Err(ProviderError::InvalidResponse),
            Err(error) => Err(error),
        }
    }

    /// Every machine visible to this key in its organization: the configured
    /// cluster and, under a cluster override, the default cluster too (where
    /// machines created before the override live). Either cluster failing
    /// fails the listing, so callers never act on a partial view.
    pub async fn list_machines(&self) -> Result<Vec<super::ListedMachine>, ProviderError> {
        let mut endpoints = vec![self.endpoint.clone()];
        if self.default_endpoint != self.endpoint {
            endpoints.push(self.default_endpoint.clone());
        }
        let mut seen = std::collections::HashSet::new();
        let mut machines = Vec::new();
        for endpoint in endpoints {
            let listing: wire::ListMachinesResponse = self
                .unary_at(
                    &endpoint,
                    "ListVms",
                    wire::ListMachinesRequest {
                        org: self.organization.clone(),
                        all_contexts: false,
                    },
                    false,
                )
                .await?;
            for machine in listing.vms {
                if machine.vm_id.is_empty() || machine_id(&machine.vm_id).is_err() {
                    return Err(ProviderError::InvalidResponse);
                }
                if !seen.insert(machine.vm_id.clone()) {
                    continue;
                }
                if endpoint != self.endpoint
                    && let Ok(mut regions) = self.regions.lock()
                {
                    regions.insert(machine.vm_id.clone(), endpoint.clone());
                }
                machines.push(super::ListedMachine {
                    created_at_ms: created_at_ms(machine.created_at),
                    id: machine.vm_id,
                    name: machine.name,
                    state: machine_state(machine.status),
                });
            }
        }
        Ok(machines)
    }

    /// A deterministic name lets the reconciler inspect an ambiguous create response.
    /// Snapshot sizing is retained; explicit resize is a separate provider operation.
    pub async fn create_from_snapshot(
        &self,
        snapshot: &str,
        name: &str,
        isolated: bool,
    ) -> Result<Machine, ProviderError> {
        if snapshot.is_empty()
            || snapshot.len() > 512
            || name.is_empty()
            || name.len() > 63
            || !name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return Err(ProviderError::Rejected);
        }
        let created: wire::CreatedMachine = self
            .unary(
                "CreateVmFromSnapshot",
                wire::CreateFromSnapshot {
                    snapshot: snapshot.into(),
                    name: name.into(),
                    config: Some(wire::VmConfig {
                        srf: Some(wire::SrfConfig {
                            auto_suspend_timeout_secs: Some(0),
                            auto_destroy_timeout_secs: 0,
                        }),
                    }),
                    org: self.organization.clone(),
                    isolated,
                },
                true,
            )
            .await?;
        if created.vm_id.is_empty() {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(Machine {
            id: created.vm_id,
            name: created.name,
            state: machine_state(created.status),
            vcpu: None,
            memory_bytes: None,
        })
    }

    async fn action(&self, method: &str, id: &str) -> Result<(), ProviderError> {
        self.unary_on::<wire::Empty>(id, method, machine_id(id)?, true)
            .await
            .map(|_| ())
    }
    pub async fn start(&self, id: &str) -> Result<(), ProviderError> {
        self.action("StartVm", id).await
    }
    pub async fn suspend(&self, id: &str) -> Result<(), ProviderError> {
        self.action("SuspendVm", id).await
    }
    pub async fn hibernate(&self, id: &str) -> Result<(), ProviderError> {
        self.action("HibernateVm", id).await
    }
    /// Powers the machine off. Its disk stays; its memory does not.
    pub async fn stop(&self, id: &str) -> Result<(), ProviderError> {
        self.action("StopVm", id).await
    }
    pub async fn wake(&self, id: &str) -> Result<(), ProviderError> {
        self.action("WakeVm", id).await
    }
    pub async fn destroy(&self, id: &str) -> Result<(), ProviderError> {
        self.action("DestroyVm", id).await
    }
    pub async fn resume(&self, id: &str) -> Result<u64, ProviderError> {
        Ok(self
            .unary_on::<wire::ResumeResult>(id, "ResumeVm", machine_id(id)?, true)
            .await?
            .resume_us)
    }
    pub async fn activate(&self, id: &str, state: &MachineState) -> Result<(), ProviderError> {
        match state {
            MachineState::Standby => self.resume(id).await.map(|_| ()),
            MachineState::Paused => self.wake(id).await,
            MachineState::Stopped => self.start(id).await,
            _ => Err(ProviderError::Conflict),
        }
    }
    /// Change a machine's vCPU and memory. A running machine reboots.
    /// Returns the size Boxd persisted; `None` from servers that omit it.
    pub async fn resize(
        &self,
        id: &str,
        vcpu: u32,
        memory_bytes: u64,
    ) -> Result<Option<(u32, u64)>, ProviderError> {
        if !(1..=64).contains(&vcpu) || !(1 << 30..=256 << 30).contains(&memory_bytes) {
            return Err(ProviderError::Rejected);
        }
        let resized: wire::Resized = self
            .unary_on(
                id,
                "ResizeVm",
                wire::Resize {
                    vm_id: machine_id(id)?.vm_id,
                    vcpu,
                    memory_bytes,
                },
                true,
            )
            .await?;
        Ok((resized.vcpu > 0 && resized.memory_bytes > 0)
            .then_some((resized.vcpu, resized.memory_bytes)))
    }
    pub async fn set_auto_hibernate(&self, id: &str, seconds: u32) -> Result<(), ProviderError> {
        if seconds > 2592000 {
            return Err(ProviderError::Rejected);
        }
        self.unary_on::<wire::Empty>(
            id,
            "SetAutoHibernateTimeout",
            wire::HibernateTimeout {
                vm_id: machine_id(id)?.vm_id,
                timeout_secs: seconds,
            },
            true,
        )
        .await
        .map(|_| ())
    }

    /// Bounded bootstrap/maintenance command. Interactive PTYs use guest RPC.
    pub async fn exec(&self, id: &str, command: &str) -> Result<ExecResult, ProviderError> {
        if command.is_empty() || command.len() > 65536 {
            return Err(ProviderError::Rejected);
        }
        let endpoint = self.endpoint_for(id);
        let messages = self
            .call_at(
                &endpoint,
                "Exec",
                wire::ExecChunk {
                    vm_id: machine_id(id)?.vm_id,
                    command: command.into(),
                    ..Default::default()
                },
                true,
            )
            .await?;
        let mut result = ExecResult {
            stdout: Vec::new(),
            stderr: Vec::new(),
            exit_code: -1,
        };
        for message in messages {
            let chunk = wire::ExecChunk::decode(message.as_slice())
                .map_err(|_| ProviderError::InvalidResponse)?;
            if chunk.is_stderr {
                result.stderr.extend_from_slice(&chunk.data);
            } else {
                result.stdout.extend_from_slice(&chunk.data);
            }
            result.exit_code = chunk.exit_code;
        }
        Ok(result)
    }

    /// Bootstrap secrets/config only. Runtime file RPC handles user workspace files.
    pub async fn upload(&self, id: &str, path: &str, data: &[u8]) -> Result<(), ProviderError> {
        if !path.starts_with('/')
            || path.len() > 4096
            || path.contains('\0')
            || data.len() > 3 * 1024 * 1024
        {
            return Err(ProviderError::Rejected);
        }
        let result: wire::Uploaded = self
            .unary_on(
                id,
                "UploadFile",
                wire::UploadFile {
                    vm_id: machine_id(id)?.vm_id,
                    path: path.into(),
                    data: data.to_vec(),
                },
                true,
            )
            .await?;
        if result.bytes_written != data.len() as u64 {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(())
    }
}

fn machine_id(id: &str) -> Result<wire::MachineId, ProviderError> {
    if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        return Err(ProviderError::Rejected);
    }
    Ok(wire::MachineId { vm_id: id.into() })
}
/// `createdAt` in seconds or milliseconds since the epoch; zero or negative is absent.
fn created_at_ms(raw: i64) -> Option<i64> {
    match raw {
        ..=0 => None,
        // Before 2286 in seconds; after 1970-04 in milliseconds.
        1..10_000_000_000 => raw.checked_mul(1000),
        _ => Some(raw),
    }
}
fn machine_state(status: String) -> MachineState {
    match status.as_str() {
        "running" => MachineState::Running,
        "suspended" => MachineState::Standby,
        "hibernated" => MachineState::Paused,
        "stopped" => MachineState::Stopped,
        "starting" | "creating" | "pending" => MachineState::Starting,
        _ => MachineState::Unknown(status),
    }
}

async fn read_body(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, ProviderError> {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| ProviderError::Unavailable)?;
        if body.len() + chunk.len() > limit {
            return Err(ProviderError::InvalidResponse);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
fn trailer_message(body: &[u8]) -> String {
    let body = String::from_utf8_lossy(body);
    let said = body
        .split_once("grpc-message:")
        .map_or("", |(_, said)| said);
    said.split("\r\n").next().unwrap_or("").to_owned()
}
#[cfg(test)]
#[test]
fn a_refused_create_keeps_the_providers_words_for_the_log() {
    let mut body = frame(b"grpc-status: 8\r\ngrpc-message: no%20room\r\n");
    body[0] = 0x80;
    assert_eq!(
        parse_frames(&body, None, true),
        Err(ProviderError::RateLimited)
    );
    assert_eq!(
        super::transport::refusal(&trailer_message(&body)),
        "no room"
    );
}
/// Without the provider's words "no room" and "too many requests" look alike.
fn refused(method: &str, said: &str) {
    tracing::warn!(method, said = %super::transport::refusal(said), "Provider refuses for now");
}
fn frame(message: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(message.len() + 5);
    bytes.push(0);
    bytes.extend_from_slice(&(message.len() as u32).to_be_bytes());
    bytes.extend_from_slice(message);
    bytes
}
fn check_status(code: u32, mutation: bool) -> Result<(), ProviderError> {
    match code {
        0 => Ok(()),
        5 => Err(ProviderError::NotFound),
        3 | 7 | 16 => Err(ProviderError::Rejected),
        6 | 9 | 10 => Err(ProviderError::Conflict),
        8 => Err(ProviderError::RateLimited),
        _ => Err(if mutation {
            ProviderError::OutcomeUnknown
        } else {
            ProviderError::Unavailable
        }),
    }
}
fn parse_frames(
    mut body: &[u8],
    mut status: Option<u32>,
    mutation: bool,
) -> Result<Vec<Vec<u8>>, ProviderError> {
    let mut messages = Vec::new();
    let mut trailers = false;
    while !body.is_empty() {
        if body.len() < 5 || trailers {
            return Err(ProviderError::InvalidResponse);
        }
        let size = u32::from_be_bytes(body[1..5].try_into().unwrap()) as usize;
        if size > MAX_RESPONSE || body.len() - 5 < size {
            return Err(ProviderError::InvalidResponse);
        }
        let payload = &body[5..5 + size];
        match body[0] {
            0 => messages.push(payload.to_vec()),
            0x80 => {
                trailers = true;
                for line in std::str::from_utf8(payload)
                    .map_err(|_| ProviderError::InvalidResponse)?
                    .split("\r\n")
                {
                    if let Some((key, value)) = line.split_once(':')
                        && key.eq_ignore_ascii_case("grpc-status")
                    {
                        status = Some(
                            value
                                .trim()
                                .parse()
                                .map_err(|_| ProviderError::InvalidResponse)?,
                        );
                    }
                }
            }
            _ => return Err(ProviderError::InvalidResponse),
        }
        body = &body[5 + size..];
    }
    check_status(status.ok_or(ProviderError::InvalidResponse)?, mutation)?;
    Ok(messages)
}

fn usage_bounds(start: i64, end: i64) -> Result<(i64, i64), ProviderError> {
    if start <= 0 || end <= start || end > 9_007_199_254_740_000 || end - start > 366 * 86_400_000 {
        return Err(ProviderError::Rejected);
    }
    Ok(((start + 999) / 1000, (end + 999) / 1000))
}
fn validate_usage_period(
    start: i64,
    end: i64,
    currency: &str,
    since: i64,
    until: i64,
) -> Result<(), ProviderError> {
    if start != since || end != until || !currency.eq_ignore_ascii_case("usd") {
        return Err(ProviderError::InvalidResponse);
    }
    Ok(())
}
fn usage(report: wire::VmUsage) -> Result<Usage, ProviderError> {
    if report.vm_id.is_empty() || report.cost_micro < 0 || report.cost_micro > 9_007_199_254_740_991
    {
        return Err(ProviderError::InvalidResponse);
    }
    Ok(Usage {
        machine_id: report.vm_id,
        vcpu: report.vcpu,
        memory_bytes: report.memory_bytes,
        cost_micros: report.cost_micro,
        complete: report.complete,
        running_seconds: report.seconds.as_ref().map_or(0, |seconds| seconds.running),
        standby_seconds: report.seconds.as_ref().map_or(0, |seconds| seconds.standby),
    })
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
        let mode = SleepMode::parse(config.get("sleep_mode"))?;
        Ok(std::sync::Arc::new(
            Boxd::from_config(config)?.with_sleep_mode(mode),
        ))
    }
    fn user_images(
        &self,
        config: &super::plugin::ProviderConfig,
    ) -> Result<
        Option<std::sync::Arc<dyn crate::project_caches::user_images::UserImageBackend>>,
        ProviderError,
    > {
        Ok(Some(std::sync::Arc::new(
            crate::project_caches::user_images::boxd::BoxdUserImages::on(Boxd::from_config(
                config,
            )?),
        )))
    }
    fn project_preparation(
        &self,
        config: &super::plugin::ProviderConfig,
        context: &crate::project_caches::worker::PreparationContext,
    ) -> Result<
        Option<std::sync::Arc<dyn crate::project_caches::worker::PreparationBackend>>,
        ProviderError,
    > {
        Ok(Some(std::sync::Arc::new(
            crate::project_caches::boxd::BoxdPreparation::new(
                context.pool.clone(),
                std::sync::Arc::new(Boxd::from_config(config)?),
                context.bundles.clone(),
            ),
        )))
    }
}

#[cfg(test)]
mod usage_configuration_tests {
    use super::*;
    #[test]
    fn retained_states_preserve_the_required_resume_operation() {
        assert_eq!(machine_state("suspended".into()), MachineState::Standby);
        assert_eq!(machine_state("hibernated".into()), MachineState::Paused);
        assert_eq!(machine_state("stopped".into()), MachineState::Stopped);
        assert_eq!(
            machine_state("hibernating".into()),
            MachineState::Unknown("hibernating".into())
        );
    }
    #[test]
    fn usage_keeps_standby_seconds_apart_from_running_seconds() {
        let report = usage(wire::VmUsage {
            vm_id: "vm-1".into(),
            vcpu: 4,
            memory_bytes: 16 << 30,
            disk_bytes: 0,
            seconds: Some(wire::UsageSeconds {
                running: 600,
                standby: 7200,
                hibernated: 3600,
                stopped: 0,
            }),
            cost_micro: 42,
            complete: true,
        })
        .unwrap();
        assert_eq!(
            (report.running_seconds, report.standby_seconds),
            (600, 7200)
        );
        let report = usage(wire::VmUsage {
            vm_id: "vm-1".into(),
            seconds: None,
            ..wire::VmUsage::default()
        })
        .unwrap();
        assert_eq!((report.running_seconds, report.standby_seconds), (0, 0));
    }
}

fn snapshot_reference(reference: &str) -> Result<(), ProviderError> {
    if reference.is_empty() || reference.len() > 512 || reference.chars().any(char::is_control) {
        return Err(ProviderError::Rejected);
    }
    Ok(())
}
fn snapshot_state(state: &str) -> Result<SnapshotState, ProviderError> {
    match state {
        "pending" => Ok(SnapshotState::Pending),
        "ready" => Ok(SnapshotState::Ready),
        "failed" => Ok(SnapshotState::Failed),
        _ => Err(ProviderError::InvalidResponse),
    }
}
