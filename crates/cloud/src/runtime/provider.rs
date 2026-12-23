//! Connect the runtime controller to a provider selected from the workspace's durable identity.
use super::allocation::{
    AllocationProvider, RuntimeLaunch,
    guest_start::{GuestStart, PreparedGuestStart},
    launch_command, launch_lines,
};
use super::deletion::DeletionProvider;
use super::lifecycle::RetainedProvider;
use crate::providers::contract::Allocation;
use crate::providers::{
    Machine, MachineState, ProviderError,
    contract::{OperationState, Provider, ProviderOperation},
};
use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;
use zuse_protocol::cloud_lifecycle::Directive;
#[cfg(test)]
mod tests;

pub struct RuntimeProvider {
    pub(super) provider: Arc<dyn Provider>,
    pub(super) size: String,
    startup_timings: super::allocation::timings::Observations,
    pub(super) artifact_binding: Option<crate::providers::artifact::ArtifactBinding>,
    fast_start: bool,
}
impl super::RuntimeControl {
    /// The adapter for the machine of one workspace.
    pub(super) async fn provider_for_workspace(
        &self,
        registry: &crate::providers::registry::Registry,
        workspace: &str,
    ) -> Result<RuntimeProvider, crate::error::ApiError> {
        let row: Option<Value> = sqlx::query_scalar(
            "SELECT jsonb_build_object('account_id',account_id,'provider',provider,'request_config',request_config) FROM api_cloud_workspaces WHERE workspace_id=$1",
        )
        .bind(workspace)
        .fetch_optional(&self.pool)
        .await?;
        match row {
            None => Err(crate::error::ApiError::unavailable(
                "cloud_provider_not_configured",
            )),
            Some(row) => match self.resolver(registry).for_workspace(&row).await {
                Ok(provider) => {
                    let config = &row["request_config"];
                    let binding = config
                        .get("providerArtifactBinding")
                        .filter(|v| !v.is_null())
                        .map(|v| serde_json::from_value(v.clone()))
                        .transpose()
                        .map_err(|_| {
                            crate::error::ApiError::conflict(
                                "cloud_provider_artifact_binding_invalid",
                            )
                        })?;
                    let mut adapter = RuntimeProvider::new(
                        provider,
                        config["computerSizeId"]
                            .as_str()
                            .unwrap_or("default")
                            .into(),
                    );
                    adapter.artifact_binding = binding;
                    adapter.fast_start = config["rustFastStartVersion"] == 1;
                    Ok(adapter)
                }
                Err(error) => Err(error),
            },
        }
    }
    pub(super) async fn provider_for_job(
        &self,
        registry: &crate::providers::registry::Registry,
        job: &crate::jobs::Job,
    ) -> Result<RuntimeProvider, crate::error::ApiError> {
        let code = match self
            .provider_for_workspace(registry, &job.resource_id)
            .await
        {
            Ok(adapter) => return Ok(adapter),
            // Neither is the job's fault, so neither uses up one of its tries.
            Err(error)
                if matches!(
                    error.code,
                    "cloud_database_unavailable" | "cloud_provider_artifact_binding_invalid"
                ) =>
            {
                return Err(error);
            }
            Err(error) => error.code,
        };
        if crate::jobs::retry(&self.pool, job, chrono::Utc::now().timestamp_millis(), code).await? {
            sqlx::query("UPDATE api_cloud_workspaces w SET status_code=$3,revision=revision+1 WHERE workspace_id=$1 AND state NOT IN ('deleted','archived','paused') AND EXISTS(SELECT 1 FROM zuse_rust_control_owners o WHERE o.resource_kind='workspace' AND o.resource_id=w.workspace_id AND o.backend='rust' AND o.generation=$2)")
                .bind(&job.resource_id).bind(job.generation).bind(code).execute(&self.pool).await?;
        }
        Err(crate::error::ApiError::unavailable(code))
    }
}
impl RuntimeProvider {
    pub fn new(provider: Arc<dyn Provider>, size: String) -> Self {
        Self {
            provider,
            size,
            artifact_binding: None,
            fast_start: false,
            startup_timings: Default::default(),
        }
    }
    /// The workspace's bound image, once it is valid for this provider and
    /// the provider confirms the artifact; `None` when nothing is bound.
    async fn verified_binding(
        &self,
    ) -> Result<Option<&crate::providers::artifact::ArtifactBinding>, ProviderError> {
        let Some(binding) = &self.artifact_binding else {
            return Ok(None);
        };
        binding.validate(self.provider.id(), &binding.artifact_id)?;
        self.startup_timings
            .measure(
                "launchArtifactVerification",
                self.provider
                    .verify_artifact(&binding.artifact_id, Some(binding)),
            )
            .await?;
        Ok(Some(binding))
    }
    /// The source fence both fresh-start paths share, before anything runs on
    /// the machine: the request is valid and names this machine on this
    /// provider, a receipt (if any) was minted for exactly this request,
    /// artifact and name, and the adapter confirms the machine came from the
    /// artifact.
    async fn verify_fresh_source(
        &self,
        machine: &str,
        artifact: &str,
        name: &str,
        request: &crate::managed_bases::bootstrap::Request,
        receipt: Option<&crate::providers::contract::VerifiedCreateSource>,
    ) -> Result<(), ProviderError> {
        if request.source_machine_id != machine
            || request.provider != self.provider.id()
            || !request.valid()
            || receipt.is_some_and(|r| !r.matches_request(request, artifact, name))
        {
            return Err(ProviderError::Rejected);
        }
        self.startup_timings
            .measure(
                "initialSourceVerification",
                self.provider
                    .verify_initial_source(machine, artifact, name, receipt),
            )
            .await
    }
}
#[async_trait]
impl AllocationProvider for RuntimeProvider {
    fn startup_observations(&self) -> Value {
        self.startup_timings.snapshot()
    }
    fn provider_id(&self) -> &'static str {
        self.provider.id().as_str()
    }
    async fn find(&self, name: &str) -> Result<Option<Machine>, ProviderError> {
        self.startup_timings
            .measure("providerLookup", self.provider.find_allocation(name))
            .await
    }
    async fn inspect_id(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        self.startup_timings
            .measure("providerInspect", self.provider.inspect(id))
            .await
    }
    async fn runtime_ready(&self, id: &str) -> Result<bool, ProviderError> {
        self.startup_timings
            .measure("providerRuntimeReadiness", self.provider.runtime_ready(id))
            .await
    }
    async fn create(&self, snapshot: &str, name: &str) -> Result<Machine, ProviderError> {
        self.create_operation(snapshot, name, name).await
    }
    async fn create_operation(
        &self,
        snapshot: &str,
        name: &str,
        operation: &str,
    ) -> Result<Machine, ProviderError> {
        self.startup_timings
            .measure(
                "providerCreate",
                self.provider.allocate(&Allocation {
                    artifact: snapshot,
                    artifact_binding: self.artifact_binding.as_ref(),
                    name,
                    operation_id: operation,
                    size: &self.size,
                    lifetime_seconds: 86400,
                }),
            )
            .await
    }
    async fn bootstrap_initial_runtime(
        &self,
        machine: &str,
        artifact: &str,
        name: &str,
        request: &crate::managed_bases::bootstrap::Request,
    ) -> Result<Option<Value>, ProviderError> {
        self.bootstrap_initial_runtime_with_source_receipt(machine, artifact, name, request, None)
            .await
    }
    async fn bootstrap_initial_runtime_with_source_receipt(
        &self,
        machine: &str,
        artifact: &str,
        name: &str,
        request: &crate::managed_bases::bootstrap::Request,
        receipt: Option<&crate::providers::contract::VerifiedCreateSource>,
    ) -> Result<Option<Value>, ProviderError> {
        if request.purpose == crate::managed_bases::bootstrap::Purpose::RetainedResume {
            return Err(ProviderError::Rejected);
        }
        self.verify_fresh_source(machine, artifact, name, request, receipt)
            .await?;
        let result = self
            .startup_timings
            .measure(
                "initialBootstrapHelper",
                self.provider.execute(machine, &request.command()?),
            )
            .await?;
        self.startup_timings
            .measure("initialBootstrapProofValidation", async {
                if crate::managed_bases::bootstrap::Request::loader_not_ready(
                    result.exit_code,
                    &result.stdout,
                ) {
                    return Ok(None);
                }
                if result.exit_code != 0 || result.stdout.len() > 65536 {
                    tracing::warn!(
                        provider = self.provider.id().as_str(),
                        exit_code = result.exit_code,
                        code = %helper_rejection_code(&result.stdout),
                        "Fresh boot helper rejected the start"
                    );
                    return Err(ProviderError::Rejected);
                }
                request.response(
                    &serde_json::from_slice(&result.stdout)
                        .map_err(|_| ProviderError::InvalidResponse)?,
                )
            })
            .await
    }
    async fn launch(&self, machine: &str, launch: &RuntimeLaunch) -> Result<(), ProviderError> {
        #[cfg(feature = "local-acceptance")]
        if let Some(result) = self.provider.launch_local(machine, launch).await {
            return result;
        }
        let layout = super::machine_layout::Layout::for_provider(self.provider.id());
        let mut verification = String::new();
        if let Some(binding) = self.verified_binding().await? {
            if self.fast_start {
                verification = in_guest_hash_check(binding, layout);
            } else {
                let check = format!(
                    "sha256sum {} {}",
                    layout.runtime_binary(),
                    layout.image_manifest()
                );
                let result = self
                    .startup_timings
                    .measure(
                        "launchBinaryVerification",
                        self.provider.execute(machine, &check),
                    )
                    .await?;
                let expected = format!(
                    "{}  {}\n{}  {}",
                    binding.runtime_sha256,
                    layout.runtime_binary(),
                    binding.manifest_sha256,
                    layout.image_manifest()
                );
                if result.exit_code != 0
                    || std::str::from_utf8(&result.stdout).map(str::trim).ok()
                        != Some(expected.as_str())
                {
                    return Err(ProviderError::Rejected);
                }
            }
        }
        let (staged, command) = launch_command(launch, layout);
        let size_check = if crate::providers::manifest::manifest(self.provider.id()).applies_size {
            guest_size_check(&self.size).unwrap_or_default()
        } else {
            String::new()
        };
        let command = format!("{verification}{size_check}{command}");
        self.startup_timings
            .measure(
                "bootCredentialUpload",
                self.provider
                    .upload(machine, &staged, launch.boot_token.as_bytes()),
            )
            .await?;
        let result = self
            .startup_timings
            .measure(
                "runtimeLaunchCommand",
                self.provider.execute(machine, &command),
            )
            .await?;
        super::launch_report::record(machine, &result);
        if result.exit_code == 78 {
            return Err(ProviderError::Rejected);
        }
        if result.exit_code == BELOW_PLAN_SIZE {
            // The provider's record cannot be trusted over the computer's own
            // count: resize it and let the retried attempt launch at size.
            tracing::warn!(
                machine,
                size = %self.size,
                "Cloud machine runs below its plan size; resizing it before launch"
            );
            self.startup_timings
                .measure(
                    "planSizeRepair",
                    self.provider.apply_size(machine, &self.size),
                )
                .await
                // The computer exists: a failed resize retries, never stops.
                .map_err(|_| ProviderError::Unavailable)?;
            return Err(ProviderError::Unavailable);
        }
        if result.exit_code != 0 {
            return Err(ProviderError::Unavailable);
        }
        Ok(())
    }
    fn guest_start(&self) -> bool {
        crate::providers::manifest::manifest(self.provider.id()).guest_start()
    }
    async fn prepare_guest_start(
        &self,
        start: &GuestStart<'_>,
    ) -> Result<PreparedGuestStart, ProviderError> {
        use crate::managed_bases::bootstrap::Purpose;
        let request = start.request;
        if !self.guest_start()
            || request.purpose != Purpose::InitialAllocation
            || start.launch.operation_id != request.operation_id
        {
            return Err(ProviderError::Rejected);
        }
        self.verify_fresh_source(
            start.machine,
            start.artifact,
            start.name,
            request,
            start.receipt,
        )
        .await?;
        let layout = super::machine_layout::Layout::for_provider(self.provider.id());
        // The bound image's runtime and manifest hashes are checked inside the
        // computer, after the wait, right before launch (exit 78 = mismatch).
        let mut verification = String::new();
        if let Some(binding) = self.verified_binding().await? {
            verification = in_guest_hash_check(binding, layout);
        }
        let operation = &request.operation_id;
        let lines = format!(
            "{verification}{}",
            launch_lines(
                start.launch,
                layout,
                &super::allocation::guest_start::credential_path(operation)
            )
        );
        let staged = layout.staged_boot(operation);
        let command = super::allocation::guest_start::command(request, &lines, &staged)?;
        Ok(PreparedGuestStart {
            machine: start.machine.to_owned(),
            operation: operation.clone(),
            staged,
            command,
        })
    }
    async fn dispatch_guest_start(
        &self,
        start: &GuestStart<'_>,
        prepared: &PreparedGuestStart,
    ) -> Result<(), ProviderError> {
        if !self.guest_start()
            || prepared.machine != start.machine
            || prepared.operation != start.request.operation_id
            || start.launch.operation_id != start.request.operation_id
        {
            return Err(ProviderError::Rejected);
        }
        self.startup_timings
            .measure(
                "bootCredentialUpload",
                self.provider.upload(
                    start.machine,
                    &prepared.staged,
                    start.launch.boot_token.as_bytes(),
                ),
            )
            .await?;
        let result = self
            .startup_timings
            .measure(
                "guestStartDispatch",
                self.provider.execute(start.machine, &prepared.command),
            )
            .await?;
        super::allocation::guest_start::dispatch_reply(result.exit_code, &result.stdout)
    }
    async fn guest_start_status(
        &self,
        machine: &str,
        operation: &str,
        stop: bool,
    ) -> Result<Value, ProviderError> {
        if !self.guest_start()
            || operation.is_empty()
            || operation.len() > 160
            || !operation
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-:".contains(&b))
        {
            return Err(ProviderError::Rejected);
        }
        let result = self
            .startup_timings
            .measure(
                "guestStartStatus",
                self.provider.execute(
                    machine,
                    &super::allocation::guest_start::status_command(operation, stop),
                ),
            )
            .await?;
        if result.exit_code != 0 {
            return Err(ProviderError::Unavailable);
        }
        if result.stdout.iter().all(u8::is_ascii_whitespace) {
            return Ok(serde_json::json!({}));
        }
        if result.stdout.len() > 65536 {
            return Err(ProviderError::InvalidResponse);
        }
        serde_json::from_slice(&result.stdout).map_err(|_| ProviderError::InvalidResponse)
    }
}
/// Launch exit code when the computer's own CPU count or memory is below its plan.
const BELOW_PLAN_SIZE: i32 = 79;
/// Shell lines that refuse to launch (exit 79) when the computer itself sees
/// fewer CPUs or less memory than its plan. Memory allows a quarter for what
/// the kernel keeps; the next smaller size has half the memory.
pub(super) fn guest_size_check(size: &str) -> Option<String> {
    let (vcpu, memory_mib) = zuse_protocol::cloud_billing::plans::size_resources(size)?;
    let least_kib = u64::from(memory_mib) * 1024 * 3 / 4;
    Some(format!(
        "cpus=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 0)\n\
         memory=$(awk '/^MemTotal:/ {{ print $2 }}' /proc/meminfo 2>/dev/null || echo 0)\n\
         if [ \"${{cpus:-0}}\" -lt {vcpu} ] || [ \"${{memory:-0}}\" -lt {least_kib} ]; then \
         echo \"runtime_below_plan_size cpus=$cpus memory_kib=$memory\" >&2; exit {BELOW_PLAN_SIZE}; fi\n"
    ))
}
/// Shell lines that refuse to launch (exit 78) unless the bound runtime and
/// manifest hashes match on the computer.
fn in_guest_hash_check(
    binding: &crate::providers::artifact::ArtifactBinding,
    layout: super::machine_layout::Layout,
) -> String {
    format!(
        "set -eu\nprintf '%s\\n' {} {} | sha256sum -c - >/dev/null || exit 78\n",
        quote(&format!(
            "{}  {}",
            binding.runtime_sha256,
            layout.runtime_binary()
        )),
        quote(&format!(
            "{}  {}",
            binding.manifest_sha256,
            layout.image_manifest()
        ))
    )
}
/// The fixed rejection code the fresh boot helper prints (`{"status":
/// "rejected","code":"fresh_boot_..."}`); anything else is not logged.
fn helper_rejection_code(stdout: &[u8]) -> String {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(stdout) else {
        return "unparsed".into();
    };
    match value["code"].as_str() {
        Some(code)
            if code.len() <= 80
                && code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') =>
        {
            code.to_owned()
        }
        _ => "unknown".into(),
    }
}
pub(super) fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
#[async_trait]
impl DeletionProvider for RuntimeProvider {
    fn provider_id(&self) -> &'static str {
        self.provider.id().as_str()
    }
    async fn find(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        self.provider.inspect(id).await
    }
    async fn find_target(
        &self,
        id: Option<&str>,
        name: Option<&str>,
    ) -> Result<Option<Machine>, ProviderError> {
        match (id, name) {
            (Some(id), _) => self.provider.inspect(id).await,
            (None, Some(name)) => self.provider.find_allocation(name).await,
            _ => Err(ProviderError::Rejected),
        }
    }
    async fn destroy(&self, id: &str) -> Result<(), ProviderError> {
        self.provider.delete(id).await.map(|_| ())
    }
    async fn destroy_receipt(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.provider.delete(id).await
    }
    async fn receipt_state(&self, r: &ProviderOperation) -> Result<OperationState, ProviderError> {
        self.provider.operation(r).await
    }
}
#[async_trait]
impl RetainedProvider for RuntimeProvider {
    async fn bootstrap_retained_runtime(
        &self,
        request: &crate::managed_bases::bootstrap::Request,
    ) -> Result<bool, ProviderError> {
        use crate::managed_bases::bootstrap::Purpose;
        if !self.guest_start()
            || request.provider != self.provider.id()
            || request.purpose != Purpose::RetainedResume
            || !request.valid()
        {
            return Err(ProviderError::Rejected);
        }
        if !self
            .provider
            .runtime_ready(&request.source_machine_id)
            .await?
        {
            return Ok(false);
        }
        let result = self
            .provider
            .execute(&request.source_machine_id, &request.command()?)
            .await?;
        if crate::managed_bases::bootstrap::Request::loader_not_ready(
            result.exit_code,
            &result.stdout,
        ) {
            return Ok(false);
        }
        if result.exit_code != 0 || result.stdout.len() > 65536 {
            tracing::warn!(
                provider = self.provider.id().as_str(),
                machine = %request.source_machine_id,
                exit_code = result.exit_code,
                code = %helper_rejection_code(&result.stdout),
                "Fresh boot helper rejected the retained resume"
            );
            return Err(ProviderError::Rejected);
        }
        Ok(request
            .response(
                &serde_json::from_slice(&result.stdout)
                    .map_err(|_| ProviderError::InvalidResponse)?,
            )?
            .is_some())
    }
    async fn retained_launch_ready(&self, id: &str) -> Result<bool, ProviderError> {
        self.provider.runtime_ready(id).await
    }
    fn provider_id(&self) -> &'static str {
        self.provider.id().as_str()
    }
    async fn inspect_retained(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        self.provider.inspect(id).await
    }
    async fn pause_retained(&self, id: &str) -> Result<(), ProviderError> {
        self.provider.sleep(id).await.map(|_| ())
    }
    fn completes_sleep(&self, state: &MachineState, memory: bool) -> bool {
        self.provider.completes_sleep(state, memory)
    }
    async fn wake_retained(&self, id: &str, _: &MachineState) -> Result<(), ProviderError> {
        self.provider.resume(id, 86400).await.map(|_| ())
    }
    async fn sleep_receipt(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.provider.sleep(id).await
    }
    async fn memory_sleep_receipt(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.provider.sleep_memory(id).await
    }
    async fn memory_receipt_state(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        self.provider.memory_operation(receipt).await
    }
    async fn wake_receipt(
        &self,
        id: &str,
        _: &MachineState,
    ) -> Result<ProviderOperation, ProviderError> {
        self.provider.resume(id, 86400).await
    }
    async fn receipt_state(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        self.provider.operation(receipt).await
    }
    async fn launch_retained(
        &self,
        d: &Directive,
        workspace: &str,
        api: &str,
    ) -> Result<(), ProviderError> {
        let layout = super::machine_layout::Layout::for_provider(self.provider.id());
        let command = super::lifecycle::retained_launch_command(
            layout.run_as_task(),
            &layout.launcher(),
            d,
            workspace,
            api,
        );
        let result = self
            .provider
            .execute(&d.source_machine_id, &command)
            .await?;
        super::launch_report::record(&d.source_machine_id, &result);
        if result.exit_code != 0 {
            return Err(ProviderError::Unavailable);
        }
        Ok(())
    }
    async fn launch_retained_checked(
        &self,
        d: &Directive,
        workspace: &str,
        api: &str,
    ) -> Result<(), crate::error::ApiError> {
        let layout = super::machine_layout::Layout::for_provider(self.provider.id());
        let command = super::lifecycle::retained_launch_command(
            layout.run_as_task(),
            &layout.launcher(),
            d,
            workspace,
            api,
        );
        super::launch_repair::launch(self, &d.source_machine_id, workspace, layout, &command)
            .await
            .map_err(super::lifecycle::launch_failure)
    }
}
#[async_trait]
impl super::launch_repair::Exec for RuntimeProvider {
    async fn exec(
        &self,
        machine: &str,
        command: &str,
    ) -> Result<crate::providers::ExecResult, ProviderError> {
        self.provider.execute(machine, command).await
    }
}

#[async_trait]
impl super::recovery::RecoveryProvider for RuntimeProvider {
    fn provider_id(&self) -> &'static str {
        self.provider.id().as_str()
    }
    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        self.provider.inspect(id).await
    }
    async fn wake(&self, id: &str, _: &MachineState) -> Result<(), ProviderError> {
        self.provider.resume(id, 86400).await.map(|_| ())
    }
    async fn pause(&self, id: &str) -> Result<(), ProviderError> {
        self.provider.sleep(id).await.map(|_| ())
    }
    async fn retire(&self, id: &str) -> Result<(), ProviderError> {
        self.provider.delete(id).await.map(|_| ())
    }
    async fn wake_receipt(
        &self,
        id: &str,
        _: &MachineState,
    ) -> Result<ProviderOperation, ProviderError> {
        self.provider.resume(id, 86400).await
    }
    async fn pause_receipt(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.provider.sleep(id).await
    }
    async fn retire_receipt(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.provider.delete(id).await
    }
    async fn recovery_state(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        self.provider.operation(receipt).await
    }
    async fn retirement_state(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        self.provider.operation(receipt).await
    }
    async fn capture(&self, plan: &super::recovery::CapturePlan) -> Result<(), ProviderError> {
        let (staged, command) = super::recovery::capture_command(plan);
        self.provider
            .upload(&plan.source_machine_id, &staged, plan.config.as_bytes())
            .await?;
        super::recovery::capture_launch_result(
            &self
                .provider
                .execute(&plan.source_machine_id, &command)
                .await?,
            &plan.source_machine_id,
        )
    }
    async fn capture_status(
        &self,
        id: &str,
        operation: &str,
    ) -> Result<super::recovery::CaptureStatus, ProviderError> {
        let layout = super::machine_layout::Layout::for_provider(self.provider.id());
        let command = super::recovery::capture_status_command(
            layout.run_as_task(),
            &layout.recovery_status_root(),
            operation,
        );
        super::recovery::capture_status(&self.provider.execute(id, &command).await?, id)
    }
    async fn stop_capture(&self, id: &str, operation: &str) -> Result<(), ProviderError> {
        let layout = super::machine_layout::Layout::for_provider(self.provider.id());
        let command = format!(
            "{} {} {} --cancel",
            layout.run_as_task(),
            layout.recovery_launcher(),
            quote(operation)
        );
        if self.provider.execute(id, &command).await?.exit_code != 0 {
            return Err(ProviderError::Unavailable);
        }
        Ok(())
    }
}
#[async_trait]
impl super::restore::RestoreProvider for RuntimeProvider {
    async fn prepare_recreation(
        &self,
        machine: &str,
        request: &Value,
    ) -> Result<Value, ProviderError> {
        let command = super::recreation::environment::command(request);
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            self.provider.execute(machine, &command),
        )
        .await
        .map_err(|_| ProviderError::Unavailable)??;
        if result.exit_code != 0 || result.stdout.len() > 65536 {
            return Err(ProviderError::InvalidResponse);
        }
        serde_json::from_slice(&result.stdout).map_err(|_| ProviderError::InvalidResponse)
    }

    async fn restore(
        &self,
        machine: &str,
        plan: &super::recovery::CapturePlan,
    ) -> Result<(), ProviderError> {
        let target = super::recovery::CapturePlan {
            operation_id: plan.operation_id.clone(),
            workspace_id: plan.workspace_id.clone(),
            source_machine_id: machine.into(),
            config: zeroize::Zeroizing::new(plan.config.to_string()),
        };
        super::recovery::RecoveryProvider::capture(self, &target).await
    }
    async fn installed(&self, machine: &str, archive: &str) -> Result<bool, ProviderError> {
        let path = format!("/var/lib/zuse/recovery/{archive}/restored");
        let command = format!(
            "sudo -n -u zuse sh -c 'if test -f \"$1\"; then cat -- \"$1\"; fi' sh {}",
            quote(&path)
        );
        let result = self.provider.execute(machine, &command).await?;
        if result.exit_code != 0 {
            return Err(ProviderError::Unavailable);
        }
        Ok(result.stdout == b"workspace_archive_restored\n")
    }
}

impl super::RuntimeControl {
    pub async fn recovery_registry_once(
        &self,
        registry: &crate::providers::registry::Registry,
        now: i64,
    ) -> Result<bool, crate::error::ApiError> {
        let ready: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_rust_recovery_operations') IS NOT NULL",
        )
        .await?;
        if !ready {
            return Ok(false);
        }
        self.recovery_admit_due(now).await?;
        let Some(job) = crate::jobs::claim(
            &self.pool,
            super::recovery::JOB_KIND,
            "workspace",
            now,
            120000,
        )
        .await?
        else {
            return Ok(false);
        };
        let provider = self.provider_for_job(registry, &job).await?;
        self.recovery_run_job(&provider, &job, now).await
    }
    pub async fn restore_registry_once(
        &self,
        registry: &crate::providers::registry::Registry,
        now: i64,
    ) -> Result<bool, crate::error::ApiError> {
        let ready: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_rust_restores') IS NOT NULL",
        )
        .await?;
        if !ready {
            return Ok(false);
        }
        let Some(job) = crate::jobs::claim(
            &self.pool,
            super::restore::JOB_KIND,
            "workspace",
            now,
            120000,
        )
        .await?
        else {
            return Ok(false);
        };
        let provider = self.provider_for_job(registry, &job).await?;
        self.restore_run_job(&provider, &job, now).await
    }
}
