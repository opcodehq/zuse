//! Provider operations acknowledge intent; the durable controller reconciles completion.
use super::{ExecResult, ListedMachine, Machine, MachineState, MachineUsage, ProviderError};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use zuse_protocol::cloud_computers::ProviderId;

pub struct Allocation<'a> {
    pub artifact: &'a str,
    pub artifact_binding: Option<&'a super::artifact::ArtifactBinding>,
    pub name: &'a str,
    pub operation_id: &'a str,
    pub size: &'a str,
    pub lifetime_seconds: u32,
}
impl Allocation<'_> {
    pub fn validate(&self) -> Result<(), ProviderError> {
        if self.artifact.is_empty()
            || self.artifact.len() > 512
            || self.artifact.chars().any(char::is_control)
            || self.name.is_empty()
            || self.name.len() > 63
            || !self
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || self.operation_id.is_empty()
            || self.operation_id.len() > 160
            || !self
                .operation_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
            || !(60..=86400).contains(&self.lifetime_seconds)
        {
            return Err(ProviderError::Rejected);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesiredState {
    Sleeping,
    Running,
    Deleted,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderOperation {
    pub resource_id: String,
    pub operation_id: Option<String>,
    pub desired: DesiredState,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationState {
    Pending,
    /// Provider still owns a retrying operation. Do not submit another mutation.
    Retrying,
    Completed,
    Superseded,
}

/// Opaque authority minted only after the allocation worker validates its durable
/// direct-create receipt under the current source, generation and job lease.
/// It cannot be deserialized from a client, provider response or guest payload.
pub struct VerifiedCreateSource {
    request: crate::managed_bases::bootstrap::Request,
    artifact: String,
    name: String,
}
impl VerifiedCreateSource {
    pub(crate) fn from_fenced_positive_create(
        request: &crate::managed_bases::bootstrap::Request,
        artifact: &str,
        name: &str,
    ) -> Self {
        Self {
            request: request.clone(),
            artifact: artifact.into(),
            name: name.into(),
        }
    }
    pub(crate) fn matches_request(
        &self,
        request: &crate::managed_bases::bootstrap::Request,
        artifact: &str,
        name: &str,
    ) -> bool {
        self.request == *request
            && request.valid()
            && self.artifact == artifact
            && self.name == name
    }
    pub(crate) fn matches_operation_label(&self, value: &serde_json::Value) -> bool {
        value.as_str() == Some(self.request.operation_id.as_str())
    }
    /// The request the receipt was minted for. Adapters read it to decide
    /// whether the receipt names the machine they are verifying.
    pub(crate) fn request(&self) -> &crate::managed_bases::bootstrap::Request {
        &self.request
    }
    /// The artifact the worker created the machine from.
    pub(crate) fn artifact(&self) -> &str {
        &self.artifact
    }
    /// The allocation name the worker created the machine under.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn id(&self) -> ProviderId;

    #[cfg(feature = "local-acceptance")]
    async fn launch_local(
        &self,
        _machine: &str,
        _launch: &crate::runtime::allocation::RuntimeLaunch,
    ) -> Option<Result<(), ProviderError>> {
        None
    }

    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError>;
    /// Separate task-runtime readiness from generic running/stop reconciliation.
    /// Providers with a materialization boundary override this without adding
    /// an extra inspection to the other providers' launch paths.
    async fn runtime_ready(&self, _id: &str) -> Result<bool, ProviderError> {
        Ok(true)
    }
    /// Verify that this fresh machine came from this artifact under this
    /// allocation name. Only an explicitly opted-in fresh managed image may
    /// enter this path; adapters that do not override it refuse.
    ///
    /// `receipt` is the allocation worker's opaque positive-create authority
    /// when it has one. An adapter may use it only to relax checks it decides
    /// the receipt makes redundant; without a receipt the strict check applies.
    async fn verify_initial_source(
        &self,
        _machine: &str,
        _artifact: &str,
        _name: &str,
        _receipt: Option<&VerifiedCreateSource>,
    ) -> Result<(), ProviderError> {
        Err(ProviderError::Rejected)
    }
    /// A fully exhausted listing can establish absence; an incomplete listing cannot.
    async fn find_allocation(&self, name: &str) -> Result<Option<Machine>, ProviderError>;
    async fn verify_artifact(
        &self,
        artifact: &str,
        binding: Option<&super::artifact::ArtifactBinding>,
    ) -> Result<(), ProviderError> {
        let _ = artifact;
        if binding.is_some() {
            Err(ProviderError::Rejected)
        } else {
            Ok(())
        }
    }
    async fn allocate(&self, request: &Allocation<'_>) -> Result<Machine, ProviderError>;
    /// Bring an existing machine to its plan size and confirm the provider
    /// reports it. Providers that size machines only at create (manifest
    /// `applies_size` false) refuse.
    async fn apply_size(&self, _id: &str, _size: &str) -> Result<(), ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError>;
    /// Whether a machine the provider reports in `state` has finished the
    /// sleep this adapter submits ([`Self::sleep_memory`] for a memory sleep,
    /// otherwise [`Self::sleep`]). Every check that a sleep is done asks
    /// this, so an adapter whose sleep can stop short in a state that still
    /// looks asleep (and still bills) keeps that sleep pending instead.
    fn completes_sleep(&self, state: &MachineState, _memory: bool) -> bool {
        asleep_state(state)
    }
    /// Only an authenticated, checked-flushed in-process park may request RAM
    /// preservation, and only where the manifest states `memory_sleep`.
    async fn sleep_memory(&self, _id: &str) -> Result<ProviderOperation, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn memory_operation(
        &self,
        _receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn resume(
        &self,
        id: &str,
        lifetime_seconds: u32,
    ) -> Result<ProviderOperation, ProviderError>;
    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError>;
    async fn operation(&self, receipt: &ProviderOperation)
    -> Result<OperationState, ProviderError>;
    async fn execute(&self, id: &str, command: &str) -> Result<ExecResult, ProviderError>;
    async fn upload(&self, id: &str, path: &str, contents: &[u8]) -> Result<(), ProviderError>;
    /// Push back a provider-side running limit for a computer that is still in
    /// use. The worker calls this only where the manifest states a
    /// `running_limit`; other providers keep this no-op.
    async fn keep_running(&self, _id: &str) -> Result<(), ProviderError> {
        Ok(())
    }
    /// Every machine this provider account can see, asleep ones included, for
    /// the reconciliation pass. `Ok(None)`: this adapter cannot list machines.
    /// The account may be shared with another environment; callers decide
    /// ownership from their own database, never from this listing.
    async fn list_machines(&self) -> Result<Option<Vec<ListedMachine>>, ProviderError> {
        Ok(None)
    }
    /// Per-machine running time and cost over `[start_ms, end_ms)`.
    /// `Ok(None)`: this adapter has no usage report.
    async fn usage_report(
        &self,
        _start_ms: i64,
        _end_ms: i64,
    ) -> Result<Option<Vec<MachineUsage>>, ProviderError> {
        Ok(None)
    }
}

/// Any state a sleep may leave a machine in. The default for
/// [`Provider::completes_sleep`].
pub(crate) fn asleep_state(state: &MachineState) -> bool {
    matches!(
        state,
        MachineState::Standby | MachineState::Paused | MachineState::Stopped
    )
}

/// The one rule for whether an operation receipt is done, judged from the
/// machine the provider reports now (`None`: no such machine). A sleep is
/// done in any [`asleep_state`]; see [`observed_by`] for an adapter that
/// narrows it.
pub(crate) fn observed(receipt: &ProviderOperation, machine: Option<&Machine>) -> OperationState {
    observed_by(receipt, machine, asleep_state)
}

/// [`observed`], with a sleep done only in a state `slept` accepts.
pub(crate) fn observed_by(
    receipt: &ProviderOperation,
    machine: Option<&Machine>,
    slept: impl Fn(&MachineState) -> bool,
) -> OperationState {
    let done = match (receipt.desired, machine) {
        (DesiredState::Deleted, None) => true,
        (DesiredState::Running, Some(machine)) => machine.state == MachineState::Running,
        (DesiredState::Sleeping, Some(machine)) => slept(&machine.state),
        _ => false,
    };
    if done {
        OperationState::Completed
    } else {
        OperationState::Pending
    }
}

/// Which receipts without a provider operation id an adapter judges by
/// inspecting the machine. Completion itself is always [`observed`]; these
/// only narrow which receipts reach it.
#[derive(Clone, Copy)]
pub(crate) enum Inspected {
    /// Every desired state, completed exactly as [`observed`] says.
    Any,
    /// Only receipts for this desired state; any other is invalid.
    Only(DesiredState),
    /// Sleep and wake receipts (retained lifecycle): a Deleted receipt is
    /// accepted but never completes, even once the machine is gone.
    NeverDeleted,
}

/// Completion of a receipt that carries no provider operation id, judged from
/// the machine `inspect` reports. A receipt with an id belongs to the
/// provider's own [`Provider::operation`] and is invalid here. `inspect` is
/// awaited only once the receipt is accepted.
pub(crate) async fn inspected(
    receipt: &ProviderOperation,
    accepts: Inspected,
    inspect: impl std::future::Future<Output = Result<Option<Machine>, ProviderError>>,
) -> Result<OperationState, ProviderError> {
    inspected_by(receipt, accepts, inspect, asleep_state).await
}

/// [`inspected`], with a sleep done only in a state `slept` accepts.
pub(crate) async fn inspected_by(
    receipt: &ProviderOperation,
    accepts: Inspected,
    inspect: impl std::future::Future<Output = Result<Option<Machine>, ProviderError>>,
    slept: impl Fn(&MachineState) -> bool,
) -> Result<OperationState, ProviderError> {
    if receipt.operation_id.is_some()
        || matches!(accepts, Inspected::Only(desired) if receipt.desired != desired)
    {
        return Err(ProviderError::InvalidResponse);
    }
    let machine = inspect.await?;
    if matches!(accepts, Inspected::NeverDeleted) && receipt.desired == DesiredState::Deleted {
        return Ok(OperationState::Pending);
    }
    Ok(observed_by(receipt, machine.as_ref(), slept))
}
