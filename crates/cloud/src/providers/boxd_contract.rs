use super::{
    ExecResult, ListedMachine, Machine, MachineState, MachineUsage, ProviderError,
    boxd::{Boxd, SleepMode},
    contract::*,
};
use async_trait::async_trait;
use zuse_protocol::cloud_computers::ProviderId;

#[async_trait]
impl Provider for Boxd {
    fn id(&self) -> ProviderId {
        ProviderId::Boxd
    }
    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        Boxd::inspect(self, id).await
    }
    async fn verify_initial_source(
        &self,
        machine: &str,
        artifact: &str,
        name: &str,
        _receipt: Option<&VerifiedCreateSource>,
    ) -> Result<(), ProviderError> {
        self.verify_initial_snapshot_source(machine, artifact, name)
            .await
    }
    async fn find_allocation(&self, name: &str) -> Result<Option<Machine>, ProviderError> {
        Boxd::inspect(self, name).await
    }
    async fn allocate(&self, request: &Allocation<'_>) -> Result<Machine, ProviderError> {
        request.validate()?;
        self.verify_artifact(request.artifact, request.artifact_binding)
            .await?;
        // Plans sell `default` (4 vCPU / 16 GB) and `large` (8 vCPU / 32 GB).
        let (vcpu, memory) = plan_size(request.size)?;
        // A restore is born at the size its snapshot was captured at, so the
        // snapshot record decides whether to resize. GetVm right after a create
        // reports the size Boxd has on file, not what the machine booted with.
        let (snapshot, machine) = tokio::join!(
            self.inspect_snapshot(request.artifact),
            self.create_from_snapshot(request.artifact, request.name, true)
        );
        let machine = machine?;
        let born_at_plan_size = matches!(
            &snapshot,
            Ok(Some(snapshot)) if snapshot.vcpu == vcpu && snapshot.memory_bytes == memory
        );
        if !born_at_plan_size {
            // The machine exists now. A failure here must stay retryable and
            // never read as a refused create, or its identity would be lost.
            self.apply_plan_size(&machine.id, vcpu, memory)
                .await
                .map_err(|_| ProviderError::Unavailable)?;
        }
        Ok(machine)
    }
    async fn apply_size(&self, id: &str, size: &str) -> Result<(), ProviderError> {
        let (vcpu, memory) = plan_size(size)?;
        self.apply_plan_size(id, vcpu, memory).await
    }
    /// The runtime has shut down or is gone by now, so nothing in memory is
    /// needed. A machine whose inside died can't be hibernated and stays on,
    /// billed, however often it is asked: that one is stopped, disk kept.
    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        if let Err(error) = self.hibernate(id).await {
            let refused = matches!(
                error,
                ProviderError::OutcomeUnknown | ProviderError::Conflict
            );
            let running = refused
                && Boxd::inspect(self, id)
                    .await?
                    .is_some_and(|machine| machine.state == MachineState::Running);
            if !running {
                return Err(error);
            }
            tracing::warn!(machine = id, "Computer can't be put to sleep; stopping it");
            self.stop(id).await?;
        }
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Sleeping,
        })
    }
    /// In hibernate mode every sleep sends `HibernateVm`, so standby
    /// (`suspended`: memory resident and billed) is never its finished state:
    /// a hibernate that stopped there stays pending and is submitted again.
    /// In standby mode a memory sleep ends in standby by design.
    fn completes_sleep(&self, state: &MachineState, _memory: bool) -> bool {
        match state {
            MachineState::Standby => self.sleep_mode() == SleepMode::Standby,
            state => super::contract::asleep_state(state),
        }
    }
    /// A parked runtime keeps its memory either way: hibernate saves it to
    /// disk and wake restores it (same boot, same processes); standby keeps it
    /// resident and bills RAM while asleep. See [`SleepMode`].
    async fn sleep_memory(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        match self.sleep_mode() {
            SleepMode::Hibernate => self.hibernate(id).await?,
            SleepMode::Standby => self.suspend(id).await?,
        }
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Sleeping,
        })
    }
    async fn memory_operation(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        if receipt.operation_id.is_some() || receipt.desired != DesiredState::Sleeping {
            return Err(ProviderError::InvalidResponse);
        }
        let machine = Boxd::inspect(self, &receipt.resource_id).await?;
        Ok(match machine.as_ref().map(|m| &m.state) {
            // Hibernation keeps memory whichever mode submitted the sleep.
            // Standby completes only in standby mode: in hibernate mode it
            // still bills memory, so the sleep stays pending and the pause
            // worker hibernates a standby machine (memory kept) rather than
            // counting it asleep.
            Some(state @ (MachineState::Standby | MachineState::Paused))
                if self.completes_sleep(state, true) =>
            {
                OperationState::Completed
            }
            // A stopped or missing machine lost its memory.
            Some(MachineState::Stopped) | None => OperationState::Superseded,
            _ => OperationState::Pending,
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
        let machine = Boxd::inspect(self, id)
            .await?
            .ok_or(ProviderError::NotFound)?;
        match machine.state {
            MachineState::Running | MachineState::Starting => {}
            _ => self.activate(id, &machine.state).await?,
        }
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Running,
        })
    }
    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        match self.destroy(id).await {
            Ok(()) | Err(ProviderError::NotFound) => {}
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
        if receipt.operation_id.is_some() {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(super::contract::observed_by(
            receipt,
            Boxd::inspect(self, &receipt.resource_id).await?.as_ref(),
            |state| self.completes_sleep(state, false),
        ))
    }
    async fn execute(&self, id: &str, command: &str) -> Result<ExecResult, ProviderError> {
        self.exec(id, command).await
    }
    async fn upload(&self, id: &str, path: &str, contents: &[u8]) -> Result<(), ProviderError> {
        Boxd::upload(self, id, path, contents).await
    }
    async fn list_machines(&self) -> Result<Option<Vec<ListedMachine>>, ProviderError> {
        Boxd::list_machines(self).await.map(Some)
    }
    async fn usage_report(
        &self,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<Option<Vec<MachineUsage>>, ProviderError> {
        let usage = self.organization_usage(start_ms, end_ms).await?;
        Ok(Some(
            usage
                .into_iter()
                .map(|usage| MachineUsage {
                    machine_id: usage.machine_id,
                    running_seconds: usage.running_seconds,
                    standby_seconds: usage.standby_seconds,
                    cost_micros: usage.cost_micros,
                })
                .collect(),
        ))
    }
}

fn plan_size(size: &str) -> Result<(u32, u64), ProviderError> {
    let (vcpu, memory_mib) =
        zuse_protocol::cloud_billing::plans::size_resources(size).ok_or(ProviderError::Rejected)?;
    Ok((vcpu, u64::from(memory_mib) * 1_048_576))
}

impl Boxd {
    /// Resize, then re-read the machine until Boxd reports the plan size.
    /// Never converging is a visible, retryable failure, not a silent 1 vCPU.
    pub(crate) async fn apply_plan_size(
        &self,
        id: &str,
        vcpu: u32,
        memory: u64,
    ) -> Result<(), ProviderError> {
        let started = std::time::Instant::now();
        let persisted = self.resize(id, vcpu, memory).await?;
        let memory_mib = memory / 1_048_576;
        if persisted.is_some_and(|persisted| persisted != (vcpu, memory)) {
            tracing::warn!(
                machine = %id,
                vcpu,
                memory_mib,
                "Cloud machine resize kept a different size than its plan"
            );
            return Err(ProviderError::Unavailable);
        }
        let (checks, interval) = self.size_checks;
        for check in 0..checks.max(1) {
            if check > 0 {
                tokio::time::sleep(interval).await;
            }
            // A failed read is not a verdict; keep checking within the bound.
            if let Ok(Some(machine)) = Boxd::inspect(self, id).await
                && machine.vcpu == Some(vcpu)
                && machine.memory_bytes == Some(memory)
            {
                tracing::info!(
                    machine = %id,
                    vcpu,
                    memory_mib,
                    checks = check + 1,
                    duration_ms = started.elapsed().as_millis() as u64,
                    "Cloud machine resized to its plan size"
                );
                return Ok(());
            }
        }
        tracing::warn!(
            machine = %id,
            vcpu,
            memory_mib,
            checks,
            duration_ms = started.elapsed().as_millis() as u64,
            "Cloud machine did not reach its plan size after resizing"
        );
        Err(ProviderError::Unavailable)
    }
}
