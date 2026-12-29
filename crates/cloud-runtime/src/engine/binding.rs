//! Resolve only server-sealed operational bindings after mailbox authentication.
//! Cloud paths never originate on the user's Mac or pass through an opaque RPC.
use super::*;
mod advertised;
mod agent;
use crate::mailbox::{reject, require};
use std::path::{Component, Path};
use tokio::sync::watch;
use zuse_protocol::{
    UserInputAnswer, answer_files, cloud::CloudRuntimeBootstrap, cloud_assets::Asset,
    cloud_commands::CloudSessionCommand, cloud_task_commands as wire,
    session_commands::SessionCommandPayload,
};
#[derive(Clone)]
pub struct TaskContext {
    authority: crate::Authority,
    updates: watch::Receiver<CloudRuntimeBootstrap>,
    workspace: String,
    generation: i64,
    disk: String,
    checkout: PathBuf,
    catalog_update:
        std::sync::Arc<std::sync::Mutex<Option<zuse_protocol::cloud_catalog::CatalogUpdate>>>,
    /// Whether this process reported (or is reporting) what its agent
    /// advertises; see [`advertised`].
    advertised_reported: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl TaskContext {
    pub fn new(
        authority: crate::Authority,
        updates: watch::Receiver<CloudRuntimeBootstrap>,
        checkout: &Path,
    ) -> Result<Self> {
        let boot = updates.borrow().clone();
        ensure!(
            canonical_mode(&boot),
            "cloud_command_admission_update_required"
        );
        let disk = boot
            .runtime_storage
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("cloud_runtime_storage_missing"))?
            .storage_incarnation_id
            .clone();
        Ok(Self {
            authority,
            updates,
            workspace: boot.workspace_id,
            generation: boot.runtime_generation,
            disk,
            checkout: std::fs::canonicalize(checkout)?,
            catalog_update: Default::default(),
            advertised_reported: Default::default(),
        })
    }
    /// Where this computer reports to, with the credential it holds now.
    pub(super) fn server(&self) -> (&crate::Authority, &watch::Receiver<CloudRuntimeBootstrap>) {
        (&self.authority, &self.updates)
    }
    pub(super) fn effective_boot(&self) -> CloudRuntimeBootstrap {
        let mut boot = self.updates.borrow().clone();
        if let Some(update) = self.catalog_update.lock().unwrap().as_ref()
            && update.policy_revision >= snapshot(&boot).unwrap().policy_revision
        {
            boot.extra.insert(
                "managedAgentCatalogs".into(),
                serde_json::to_value(&update.catalogs).unwrap(),
            );
            boot.extra.insert(
                "commandPolicyRevision".into(),
                serde_json::json!(update.policy_revision),
            );
        }
        boot
    }
    pub(super) fn update_catalog(
        &self,
        update: &zuse_protocol::cloud_catalog::CatalogUpdate,
    ) -> Result<bool> {
        let mut cached = self.catalog_update.lock().unwrap();
        let boot = snapshot(&self.updates.borrow())?;
        let previous = cached
            .as_ref()
            .filter(|c| c.policy_revision >= boot.policy_revision)
            .unwrap_or(&boot);
        if update.policy_revision < previous.policy_revision {
            return Ok(false);
        }
        anyhow::ensure!(
            update.extends(previous),
            "cloud_model_catalog_update_invalid"
        );
        let changed = update.policy_revision > previous.policy_revision;
        *cached = Some(update.clone());
        Ok(changed)
    }
}
fn snapshot(boot: &CloudRuntimeBootstrap) -> Result<zuse_protocol::cloud_catalog::CatalogUpdate> {
    Ok(serde_json::from_value(serde_json::json!({"version":1,
        "policyRevision":boot.extra.get("commandPolicyRevision").unwrap_or(&serde_json::json!(1)),
        "catalogs":boot.extra.get("managedAgentCatalogs").unwrap_or(&serde_json::json!({}))}))?)
}
fn canonical_mode(boot: &CloudRuntimeBootstrap) -> bool {
    boot.extra.get("commandDeliveryMode") == Some(&serde_json::json!(wire::MODE))
        && boot.extra.get("commandAdmissionVersion") == Some(&serde_json::json!(wire::VERSION))
}
fn relative(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && !value.contains('\\')
        && !value.contains('\0')
        && !Path::new(value).is_absolute()
        && Path::new(value)
            .components()
            .all(|v| matches!(v, Component::Normal(_) | Component::CurDir))
}
/// A task command that passed every check made before this computer changes
/// anything for it.
pub(super) struct Checked {
    boot: CloudRuntimeBootstrap,
    cwd: PathBuf,
    run: Option<CheckedRun>,
}
struct CheckedRun {
    selected: zuse_protocol::HarnessId,
    root: zuse_protocol::Chat,
    config: zuse_protocol::ChatConfig,
    uploads: Vec<String>,
}
impl EngineExecutor {
    /// Checks a task command's binding while only reading: nothing in the
    /// engine, the conversation, its settings or the uploads is written
    /// before this returns. Its refusals are therefore definitive
    /// ([`crate::mailbox::AdmissionRejected`]); only a failed store read
    /// stays uncertain.
    pub(super) fn check_task_binding(
        &self,
        payload: &CloudSessionCommand,
    ) -> Result<Option<Checked>> {
        let Some(binding) = &payload.runtime_binding else {
            require(
                self.task_context.is_none(),
                "cloud_canonical_command_binding_required",
            )?;
            return Ok(None);
        };
        require(
            binding.interrupt_command_id.is_some() == binding.interrupt_message_id.is_some(),
            "cloud_interrupt_target_invalid",
        )?;
        if !matches!(payload.payload, SessionCommandPayload::Interrupt {}) {
            require(
                binding.interrupt_command_id.is_none(),
                "cloud_interrupt_target_invalid",
            )?;
        }
        let context = self
            .task_context
            .as_ref()
            .ok_or_else(|| reject("cloud_command_admission_update_required"))?;
        if let Some(update) = &binding.model_catalog {
            require(
                update.policy_revision == binding.policy_revision,
                "cloud_model_catalog_update_invalid",
            )?;
            // A refused catalog is a definitive refusal, not an unknown outcome
            // (which the app shows as "the computer restarted").
            if context
                .update_catalog(update)
                .map_err(|_| reject("cloud_model_catalog_update_invalid"))?
            {
                self.core.harness_models.invalidate_catalog();
            }
        }
        let boot = context.effective_boot();
        require(
            canonical_mode(&boot)
                && boot.workspace_id == context.workspace
                && boot.runtime_generation == context.generation
                && boot.chat_id == self.thread
                && boot
                    .runtime_storage
                    .as_ref()
                    .is_some_and(|s| s.storage_incarnation_id == context.disk)
                && binding.version == wire::VERSION
                && snapshot(&boot)?.accepts_revision(binding.policy_revision),
            "cloud_command_policy_or_runtime_fenced",
        )?;
        require(
            relative(&binding.cwd_relative)
                && std::fs::canonicalize(&self.checkout).ok().as_ref() == Some(&context.checkout),
            "cloud_command_checkout_fenced",
        )?;
        let cwd = std::fs::canonicalize(context.checkout.join(&binding.cwd_relative))
            .map_err(|_| reject("cloud_command_checkout_fenced"))?;
        require(
            cwd.starts_with(&context.checkout) && cwd.is_dir(),
            "cloud_command_checkout_fenced",
        )?;
        let SessionCommandPayload::Run { request, .. } = &payload.payload else {
            let answers = match &payload.payload {
                SessionCommandPayload::RespondInput { answers, .. } => answers.as_slice(),
                _ => &[],
            };
            require(
                (binding.attachments.is_empty() || !answers.is_empty())
                    && binding.session.is_none(),
                "cloud_control_runtime_binding_invalid",
            )?;
            self.check_answer_files(answers, &binding.attachments)?;
            return Ok(Some(Checked {
                boot,
                cwd,
                run: None,
            }));
        };
        require(
            request.cwd == binding.cwd_relative
                && request.resume.is_none()
                && request.worktree.is_none()
                && request.mcp.is_none(),
            "cloud_canonical_command_binding_required",
        )?;
        let selected = agent::resolve(&boot, request, |harness| {
            self.core
                .registry
                .resolve(harness)
                .is_ok_and(|driver| driver.installed())
        })?;
        let root = self
            .core
            .workspace
            .chat(&self.thread)?
            .ok_or_else(|| reject("cloud_command_thread_missing"))?;
        let config = root
            .config
            .clone()
            .ok_or_else(|| reject("cloud_command_permission_policy_missing"))?;
        require(
            request.auto_approve == (request.sandbox == SandboxLevel::DangerFullAccess),
            "cloud_command_permission_policy_changed",
        )?;
        if let Some(registration) = &binding.session {
            require(
                registration.session_id == payload.session_id
                    && registration.thread_id == self.thread,
                "cloud_conversation_scope_rejected",
            )?;
        }
        // Files uploaded straight to this computer for this message: each
        // must be one of its own uploads. Together with files bound by the
        // server they stay within the per-message limit.
        message_files_fit(request.attachments.len(), &binding.attachments)?;
        let uploads = self.own_uploads(&request.attachments)?;
        Ok(Some(Checked {
            boot,
            cwd,
            run: Some(CheckedRun {
                selected,
                root,
                config,
                uploads,
            }),
        }))
    }
    /// `paths` as this computer resolves them; each must be one of its uploads.
    fn own_uploads(&self, paths: &[String]) -> Result<Vec<String>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let missing = || reject("cloud_command_upload_missing");
        let dir = std::fs::canonicalize(self.core.uploads.dir()).map_err(|_| missing())?;
        let own = |path: &String| {
            let file = std::fs::canonicalize(path).map_err(|_| missing())?;
            require(
                file.starts_with(&dir) && file.is_file(),
                "cloud_command_upload_outside_uploads",
            )?;
            Ok(file.to_string_lossy().into_owned())
        };
        paths.iter().map(own).collect()
    }
    /// The files of `answers` are uploads of this computer or `held` by the
    /// server, within what a message may carry.
    fn check_answer_files(&self, answers: &[UserInputAnswer], held: &[Asset]) -> Result<()> {
        let (stored, own): (Vec<_>, Vec<_>) = answer_files::files(answers)
            .into_iter()
            .partition(|file| stored_asset(file, held).is_some());
        require(
            stored.len() == held.len(),
            "cloud_control_runtime_binding_invalid",
        )?;
        message_files_fit(own.len(), held)?;
        self.own_uploads(&own).map(|_| ())
    }
    /// Applies a checked binding. From here on a failure may follow a write,
    /// so it stays uncertain.
    pub(super) async fn bind_task(
        &self,
        payload: &CloudSessionCommand,
        checked: Option<Checked>,
    ) -> Result<CloudSessionCommand> {
        let mut resolved = payload.clone();
        if let SessionCommandPayload::RespondInput { answers, .. } = &mut resolved.payload
            && let (Some(checked), Some(binding), Some(context)) =
                (&checked, &payload.runtime_binding, &self.task_context)
            && !binding.attachments.is_empty()
        {
            let paths = self
                .fetch_assets(context, &checked.boot, &binding.attachments)
                .await?;
            for file in answers.iter_mut().flat_map(|a| &mut a.attachments) {
                if let Some(at) = stored_asset(file, &binding.attachments) {
                    file.clone_from(&paths[at]);
                }
            }
            return Ok(resolved);
        }
        let (
            Some(Checked {
                boot,
                cwd,
                run: Some(run),
            }),
            Some(binding),
            Some(context),
        ) = (checked, &payload.runtime_binding, &self.task_context)
        else {
            return Ok(resolved);
        };
        let SessionCommandPayload::Run { request, .. } = &mut resolved.payload else {
            return Ok(resolved);
        };
        // Access is chosen per message and the server has already admitted
        // this one under the task policy: carry the mode into the thread.
        if request.sandbox != run.config.sandbox {
            let mut updated = run.config.clone();
            updated.sandbox = request.sandbox;
            self.core
                .workspace
                .set_chat_config(&self.thread, &updated)?;
        }
        if let Some(registration) = &binding.session {
            self.core.workspace.install_registered_thread_session(
                &run.root,
                registration,
                &zuse_protocol::ChatConfig {
                    harness: run.selected,
                    model: request.model.clone(),
                    reasoning: request.reasoning,
                    model_options: request.model_options.clone(),
                    sandbox: request.sandbox,
                    plan: request.plan,
                },
            )?;
        }
        self.conversation(&payload.session_id)?;
        if let Ok(harness) = self.core.registry.resolve(run.selected) {
            context.report_advertised_models(run.selected, harness);
        }
        let mut paths = run.uploads;
        paths.extend(
            self.fetch_assets(context, &boot, &binding.attachments)
                .await?,
        );
        request.prompt =
            zuse_protocol::message_attachments::with_attachments(&request.prompt, &paths);
        request.attachments = paths;
        request.cwd = cwd.to_string_lossy().into_owned();
        Ok(resolved)
    }
    /// Files the server holds, brought to this computer's uploads.
    async fn fetch_assets(
        &self,
        context: &TaskContext,
        boot: &CloudRuntimeBootstrap,
        assets: &[Asset],
    ) -> Result<Vec<String>> {
        // Every file at once: each fetch mostly waits on object storage.
        let fetches = assets
            .iter()
            .map(|asset| context.authority.asset(boot, asset));
        let fetched = futures::future::try_join_all(fetches).await?;
        let mut paths = Vec::with_capacity(fetched.len());
        for (verified, bytes) in &fetched {
            paths.push(self.core.uploads.import_cloud_asset(verified, bytes)?);
        }
        Ok(paths)
    }
}
/// Which of the files the server holds an answer's `file` names.
fn stored_asset(file: &str, held: &[Asset]) -> Option<usize> {
    let named = zuse_engine::cloud::task_commands::parse_asset_ref(file).ok()?;
    held.iter()
        .position(|asset| asset.asset_id == named.asset_id)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_answers_file_is_matched_to_the_stored_one_it_names() {
        let asset = |id: &str| Asset {
            asset_id: id.into(),
            mime_type: "image/png".into(),
            original_name: "shot.png".into(),
            size_bytes: 1,
            sha256: "digest".into(),
        };
        let held = [asset("one"), asset("two")];
        let named = |id| zuse_engine::cloud::task_commands::asset_ref(&asset(id)).unwrap();
        assert_eq!(stored_asset(&named("two"), &held), Some(1));
        assert_eq!(stored_asset(&named("three"), &held), None);
        assert_eq!(stored_asset("/data/uploads/shot.png", &held), None);
    }
    #[test]
    fn task_cwd_never_accepts_a_sender_absolute_or_parent_path() {
        for path in [
            "/Users/owner/repo",
            "../other",
            "a/../../other",
            r"C:\repo",
            "a\0b",
        ] {
            assert!(!relative(path));
        }
        for path in [".", "src", "packages/app"] {
            assert!(relative(path));
        }
    }
}
/// A run's files stay within one message's limits: `uploads` sent straight
/// to this computer plus the server-held `held`, at most
/// [`zuse_protocol::cloud_assets::MAX_ASSETS`] files, and the held ones at
/// most [`zuse_protocol::cloud_assets::MAX_MESSAGE_BYTES`] together.
fn message_files_fit(uploads: usize, held: &[Asset]) -> Result<()> {
    require(
        uploads + held.len() <= zuse_protocol::cloud_assets::MAX_ASSETS,
        "cloud_command_assets_too_many",
    )?;
    require(
        held.iter()
            .try_fold(0usize, |sum, a| sum.checked_add(a.size_bytes))
            .is_some_and(|total| total <= zuse_protocol::cloud_assets::MAX_MESSAGE_BYTES),
        "cloud_command_assets_too_large",
    )
}
