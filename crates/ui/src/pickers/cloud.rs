//! Prepared destinations extend the native device picker and keep local picks intact.
use super::*;
use serde_json::{Value, json};

mod connections;
mod providers;
use crate::cloud_destination::{self as availability, CloudOffer};

#[derive(Clone)]
pub(crate) struct CloudCanvasChoices {
    draft: DraftConfig,
    run: ResolvedRunConfig,
    source: zuse_viewport::creation_sources::SelectionSnapshot,
}
/// The last cloud context each account and organization received, so a new
/// composer (every opened cloud chat has one) shows its models at once.
#[derive(Default)]
struct CloudContextCache(HashMap<(String, Option<String>), Value>);
impl gpui::Global for CloudContextCache {}
/// The agent settings the user last picked in each cloud conversation on
/// this device, so reopening one (a new composer) shows that pick even
/// before a message has carried it to the server. An entry goes once the
/// server reports the same choice: from then on the server's record leads.
#[derive(Default)]
struct CloudTaskChoices(HashMap<(String, Option<String>, String, String), ChatConfig>);
impl gpui::Global for CloudTaskChoices {}
fn choice_key(target: &crate::state::CloudTarget) -> (String, Option<String>, String, String) {
    (
        target.subject.clone(),
        target.organization.clone(),
        target.workspace.clone(),
        target.initial_session.clone(),
    )
}
/// The same agent settings, whichever side recorded them.
fn same_choice(a: &ChatConfig, b: &ChatConfig) -> bool {
    a.harness == b.harness
        && a.model == b.model
        && a.reasoning == b.reasoning
        && a.model_options == b.model_options
        && a.sandbox == b.sandbox
}
use connections::ConnectionChoices;

#[derive(Default)]
pub(super) struct Cloud {
    pub(super) frozen: bool,
    pub(super) sizes_expanded: bool,
    pub(super) size_menu_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    /// "Cloud" was picked for a chat without a Cloud repository: the
    /// connected repositories are listed to choose from.
    choose_repository: bool,
    /// The chat's local repository is being connected to Cloud.
    connecting: bool,
    pub(super) task_binding: Option<TaskBinding>,
    owner: Option<String>,
    organization: Option<String>,
    context: Value,
    loaded: bool,
    task: Option<Task<()>>,
    rows: Vec<Value>,
    error: Option<String>,
    local_checkout: Option<(Option<String>, CheckoutKind)>,
    connection_choices: std::cell::RefCell<ConnectionChoices>,
    pub(super) catalog: Option<zuse_protocol::cloud_catalog::CloudAgentCatalog>,
    pub(super) harnesses: Loadable<Vec<HarnessDescriptor>>,
    pub(super) models: HashMap<HarnessId, Loadable<Vec<Model>>>,
    pub(super) model_error: Option<String>,
    pub(super) model_waiting: bool,
}
pub(super) struct TaskBinding {
    pub(super) target: crate::state::CloudTarget,
    pub(super) provider: String,
    pub(super) choice: Option<ChatConfig>,
}
impl Cloud {
    pub(super) fn model_read_pending(&self) -> bool {
        self.task.is_some()
    }

    pub(super) fn set_context_error(&mut self, error: String) {
        self.error = Some(error);
    }

    /// Whether the launch context's row for `project` (same project and
    /// account) says new chats on it accept reasoning and model options.
    pub(super) fn context_supports_model_configuration(&self, project: &Value) -> bool {
        self.rows.iter().any(|row| {
            row["projectId"] == project["projectId"]
                && row["accountId"] == project["accountId"]
                && row["supportsModelConfiguration"] == true
        })
    }

    #[cfg(test)]
    pub(super) fn set_project_rows_for_test(&mut self, rows: Vec<Value>) {
        self.rows = rows;
    }

    pub(super) fn refresh(&mut self) {
        self.loaded = false;
    }
}
impl Pickers {
    #[cfg(test)]
    pub(crate) fn seed_cloud_creation_for_test(
        &mut self,
        context: Value,
        project: Value,
        cx: &mut Context<Self>,
    ) {
        self.cloud.owner = context["accountId"].as_str().map(str::to_owned);
        self.cloud.organization = context["organizationId"].as_str().map(str::to_owned);
        self.cloud.loaded = true;
        self.cloud.context = context;
        self.cloud.rows = vec![project.clone()];
        self.select_cloud(project, cx);
    }
    #[cfg(test)]
    pub(crate) fn seed_cloud_source_for_test(
        &mut self,
        source: zuse_protocol::creation_source::Resolution,
        cx: &mut Context<Self>,
    ) {
        self.source_picker.update(cx, |picker, cx| {
            picker.restore_selection(
                zuse_viewport::creation_sources::SelectionSnapshot::new(None, Some(source)),
                cx,
            )
        });
    }
    pub(crate) fn revoke_cloud_canvas_scope(&mut self, cx: &mut Context<Self>) {
        self.source_tasks.clear();
        self.source_picker.update(cx, |picker, cx| {
            picker.restore_selection(
                zuse_viewport::creation_sources::SelectionSnapshot::new(None, None),
                cx,
            )
        });
        self.cloud = Cloud::default();
        self.catalog_rev += 1;
        cx.notify();
    }
    pub(crate) fn cloud_canvas_choices(&self, cx: &App) -> CloudCanvasChoices {
        CloudCanvasChoices {
            draft: self.config.clone(),
            run: self.resolved(cx),
            source: self.source_picker.read(cx).selection_snapshot(),
        }
    }
    pub(crate) fn start_cloud_canvas(&mut self, project: Option<Value>, cx: &mut Context<Self>) {
        self.source_picker
            .update(cx, |picker, cx| picker.clear_selection(cx));
        self.config.branch = None;
        // Cloud chosen for the user (a project or first run), not by them:
        // the remembered destination stays as it was.
        if let Some(project) = project {
            self.apply_cloud(project, cx);
        }
    }
    /// The user's own picks, as the composer's menus make them.
    #[cfg(test)]
    pub(crate) fn pick_space_for_test(&mut self, space: String, cx: &mut Context<Self>) {
        self.pick_space(space, cx);
    }
    #[cfg(test)]
    pub(crate) fn pick_worktree_for_test(&mut self, worktree: bool, cx: &mut Context<Self>) {
        use super::workspace::WorkspaceChoice;
        let choice = if worktree {
            WorkspaceChoice::Worktree
        } else {
            WorkspaceChoice::Local
        };
        self.pick_workspace(choice, cx);
    }
    #[cfg(test)]
    pub(crate) fn select_cloud_for_test(&mut self, row: Value, cx: &mut Context<Self>) {
        self.select_cloud(row, cx);
    }
    #[cfg(test)]
    pub(crate) fn on_worktree_for_test(&self) -> bool {
        self.workspace_choice() == super::workspace::WorkspaceChoice::Worktree
    }
    /// Where the user last headed a new chat; `None` before their first pick.
    pub(crate) fn remembered_destination(&self) -> Option<&NewChatDestination> {
        self.defaults.destination.as_ref()
    }
    /// A new chat opened on a project the user chose (a sidebar project's
    /// plus): it is the project the next new chat reopens on. On Cloud, a
    /// remembered Cloud destination moves to its repository.
    pub(crate) fn remember_new_chat_project(
        &mut self,
        space: Option<String>,
        cloud: Option<&Value>,
    ) {
        if let Some(space) = space {
            self.defaults.project = Some(space);
            self.defaults.no_project = false;
        }
        if let Some(row) = cloud
            && matches!(
                self.defaults.destination,
                Some(NewChatDestination::Cloud { .. })
            )
            && let Some(destination) = NewChatDestination::cloud(row)
        {
            self.defaults.destination = Some(destination);
        }
        self.save_defaults();
    }
    pub(crate) fn restore_cloud_canvas(
        &mut self,
        project: Option<Value>,
        choice: Option<CloudCanvasChoices>,
        cx: &mut Context<Self>,
    ) {
        if self.cloud.task_binding.is_some() {
            return;
        }
        let expected = self
            .state
            .read(cx)
            .cloud_organization_id()
            .map(|id| format!("organization:{id}"))
            .or_else(|| self.state.read(cx).cloud_user_id().map(str::to_owned));
        let project = project.filter(|row| row["accountId"].as_str() == expected.as_deref());
        let provider = providers::select(&self.cloud.context).ok().or_else(|| {
            project
                .as_ref()
                .and_then(|row| row["providerId"].as_str())
                .map(str::to_owned)
        });
        self.state.update(cx, |state, cx| {
            state.cloud_project = project.clone();
            cx.notify();
        });
        if let Some(provider) = provider {
            self.cloud.catalog = None;
            self.cloud.models.clear();
            self.cloud.harnesses = Loadable::Idle;
            self.receive_cloud_models(
                self.cloud.context["providerAgentCatalogs"][provider].clone(),
                cx,
            );
        }
        if let Some(saved) = choice {
            // The picks belong to the canvas now in front: the selection
            // change that brought it back must not drop them.
            self.draft_owner = self.state.read(cx).selected_chat.clone();
            self.config = saved.draft;
            self.source_picker
                .update(cx, |picker, cx| picker.restore_selection(saved.source, cx));
            let choice = saved.run;
            self.config.harness = choice.harness;
            self.config.model = choice.model.clone();
            self.config.reasoning = choice.reasoning;
            self.config.sandbox = Some(choice.sandbox);
            if let (Some(agent), Some(model)) = (choice.harness, choice.model) {
                *self.defaults.model_options_mut(agent, &model) = choice.model_options;
            }
        }
        self.catalog_rev += 1;
        cx.notify();
    }
    /// Account metadata and pending run intent never become an execution engine.
    pub(crate) fn bind_cloud_task(
        &mut self,
        target: crate::state::CloudTarget,
        provider: String,
        seed: Option<ChatConfig>,
        cx: &mut Context<Self>,
    ) {
        let same = self.cloud.task_binding.as_ref().is_some_and(|binding| {
            binding.target.subject == target.subject
                && binding.target.organization == target.organization
                && binding.target.workspace == target.workspace
                && binding.target.initial_session == target.initial_session
        });
        if !same {
            self.cloud.model_waiting = false;
            self.cloud.task = None;
            self.cloud.loaded = false;
            self.cloud.context = Value::Null;
            self.cloud.task_binding = Some(TaskBinding {
                target,
                provider,
                choice: None,
            });
        }
        let seed = seed.filter(|seed| {
            seed.model
                .as_deref()
                .is_some_and(|model| !model.trim().is_empty())
        });
        let key = self
            .cloud
            .task_binding
            .as_ref()
            .map(|b| choice_key(&b.target));
        let picked = key
            .as_ref()
            .and_then(|key| cx.default_global::<CloudTaskChoices>().0.get(key).cloned());
        if let (Some(key), Some(picked), Some(seed)) = (&key, &picked, &seed)
            && same_choice(picked, seed)
        {
            cx.default_global::<CloudTaskChoices>().0.remove(key);
        }
        // The saved choice only seeds a composer that has none: once the
        // user has picked (or a choice was seeded), later history reads,
        // turn ends and account events never move the picker.
        if self
            .cloud
            .task_binding
            .as_ref()
            .is_some_and(|binding| binding.choice.is_none())
        {
            if let Some(choice) = picked.or(seed) {
                self.set_cloud_task_choice(choice, cx);
            }
        }
    }
    /// Deterministic focus/render tests use already-loaded, scoped metadata.
    /// This is never linked into a production build and grants no execution.
    #[cfg(test)]
    pub(crate) fn seed_cloud_task_catalog_for_test(&mut self, cx: &mut Context<Self>) {
        let binding = self
            .cloud
            .task_binding
            .as_ref()
            .expect("task authority must already be bound");
        let choice = binding
            .choice
            .as_ref()
            .expect("test task needs saved agent settings");
        let model = choice.model.clone().expect("test task needs a saved model");
        self.cloud.owner = Some(binding.target.subject.clone());
        self.cloud.organization = binding.target.organization.clone();
        self.cloud.loaded = true;
        self.cloud.context = json!({"accountId":binding.target.subject,"organizationId":binding.target.organization});
        let catalog = zuse_protocol::cloud_catalog::CloudAgentCatalog {
            providers: vec![zuse_protocol::cloud_catalog::CloudAgentModels {
                id: choice.harness,
                name: "Fixture agent".into(),
                default_model: model.clone(),
                models: vec![Model {
                    id: model.clone(),
                    label: model,
                    description: None,
                    reasoning_levels: vec![],
                    options: vec![],
                }],
            }],
        };
        self.receive_cloud_models(serde_json::to_value(catalog).unwrap(), cx);
    }
    pub(crate) fn clear_cloud_task_binding(&mut self, cx: &mut Context<Self>) {
        self.cloud.task_binding = None;
        self.cloud.task = None;
        self.cloud.context = Value::Null;
        self.cloud.models.clear();
        self.cloud.catalog = None;
        self.cloud.harnesses = Loadable::Idle;
        self.cloud.model_waiting = false;
        self.cloud.loaded = false;
        cx.notify();
    }
    pub(crate) fn cloud_task_choice(&self) -> Option<ResolvedRunConfig> {
        let choice = self.cloud.task_binding.as_ref()?.choice.as_ref()?;
        Some(ResolvedRunConfig {
            harness: Some(choice.harness),
            model: choice.model.clone(),
            reasoning: choice.reasoning,
            model_options: self.cloud_task_options(choice),
            sandbox: choice.sandbox,
            plan: false,
        })
    }
    /// A bound task's option picks as its next message sends them: only what
    /// the cloud catalog offers for its model (a choice saved before a
    /// catalog change, or seeded from this computer, may hold more).
    pub(super) fn cloud_task_options(&self, choice: &ChatConfig) -> serde_json::Map<String, Value> {
        let model = self
            .cloud
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.providers.iter().find(|p| p.id == choice.harness))
            .zip(choice.model.as_deref())
            .and_then(|(provider, model)| provider.resolve_model(model));
        super::cloud_options(model, choice.model_options.clone())
    }
    /// Change a bound cloud task's access mode; its next message carries it.
    pub(crate) fn set_cloud_task_sandbox(
        &mut self,
        level: SandboxLevel,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut choice) = self
            .cloud
            .task_binding
            .as_ref()
            .and_then(|binding| binding.choice.clone())
        else {
            return false;
        };
        choice.sandbox = level;
        self.pick_cloud_task_choice(choice, cx);
        true
    }
    /// The user's own pick in a bound cloud conversation: it shows at once,
    /// its next message carries it, and reopening the conversation keeps it.
    pub(super) fn pick_cloud_task_choice(&mut self, choice: ChatConfig, cx: &mut Context<Self>) {
        let Some(key) = self
            .cloud
            .task_binding
            .as_ref()
            .map(|b| choice_key(&b.target))
        else {
            return;
        };
        cx.default_global::<CloudTaskChoices>()
            .0
            .insert(key, choice.clone());
        self.set_cloud_task_choice(choice, cx);
    }
    pub(super) fn set_cloud_task_choice(&mut self, choice: ChatConfig, cx: &mut Context<Self>) {
        let Some(binding) = &mut self.cloud.task_binding else {
            return;
        };
        self.config.harness = Some(choice.harness);
        self.config.model = choice.model.clone();
        self.config.reasoning = choice.reasoning;
        self.config.sandbox = Some(choice.sandbox);
        binding.choice = Some(choice);
        self.catalog_rev += 1;
        cx.notify();
    }

    pub(crate) fn start_without_project(&mut self, cx: &mut Context<Self>) {
        self.pick_no_project(cx);
    }
    /// The new-chat canvas goes back to a local destination, keeping its
    /// project and device.
    pub(crate) fn leave_cloud_canvas(&mut self, cx: &mut Context<Self>) {
        self.leave_cloud(cx);
        cx.notify();
    }
    pub(super) fn leave_cloud(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| state.cloud_project = None);
        if let Some((branch, checkout)) = self.cloud.local_checkout.take() {
            self.config.branch = branch;
            self.config.checkout = checkout;
        }
        self.catalog_rev += 1;
    }
    /// The user picks Cloud on `row`: the next new chat reopens there.
    fn select_cloud(&mut self, row: Value, cx: &mut Context<Self>) {
        let destination = NewChatDestination::cloud(&row);
        if self.apply_cloud(row, cx)
            && let Some(destination) = destination
        {
            self.defaults.destination = Some(destination);
            self.save_defaults();
        }
    }
    /// Head the chat to Cloud on `row`; whether it took.
    fn apply_cloud(&mut self, mut row: Value, cx: &mut Context<Self>) -> bool {
        let state = self.state.read(cx);
        let expected = state
            .cloud_organization_id()
            .map(|org| format!("organization:{org}"))
            .or_else(|| state.cloud_user_id().map(str::to_owned));
        if row["accountId"].as_str() != expected.as_deref() {
            self.cloud.error =
                Some("Your account or organization changed. Open the picker again.".into());
            cx.notify();
            return false;
        }
        if self.cloud.task_binding.is_some() || self.cloud_launch_frozen() {
            return false;
        }
        // New computers use the account's default provider; a repository's
        // own provider applies only when the context has none ready.
        if let Ok(provider) = providers::select(&self.cloud.context) {
            row["providerId"] = json!(provider);
        }
        let provider = row["providerId"].as_str().unwrap_or("");
        if self.cloud.context["providerAgentCatalogs"].is_object() {
            self.cloud.catalog = None;
            self.cloud.models.clear();
            self.cloud.harnesses = Loadable::Idle;
            self.receive_cloud_models(
                self.cloud.context["providerAgentCatalogs"][provider].clone(),
                cx,
            );
        }
        self.cloud
            .local_checkout
            .get_or_insert_with(|| (self.config.branch.clone(), self.config.checkout));
        self.align_cloud_model(cx);
        self.config.branch = None;
        self.catalog_rev += 1;
        self.state.update(cx, |state, cx| {
            state.cloud_project = Some(row);
            cx.notify();
        });
        self.close(cx);
        true
    }
    fn align_cloud_model(&mut self, cx: &mut Context<Self>) {
        let current = self.resolved(cx);
        if let Some(provider) = self.cloud.catalog.as_ref().and_then(|catalog| {
            catalog
                .providers
                .iter()
                .find(|provider| Some(provider.id) == current.harness)
                .or_else(|| catalog.providers.first())
        }) {
            let same = current
                .model
                .as_deref()
                .filter(|_| current.harness == Some(provider.id))
                .and_then(|model| provider.resolve_model(model));
            let model = same
                .or_else(|| {
                    crate::settings::default_model(cx)
                        .filter(|model| model.provider == provider.id)
                        .and_then(|model| provider.resolve_model(&model.model))
                })
                .or_else(|| {
                    self.defaults
                        .model_for(provider.id)
                        .and_then(|model| provider.resolve_model(&model.id))
                })
                .map(|model| model.id.clone())
                .unwrap_or_else(|| provider.default_model.clone());
            self.config.reasoning = if same.is_some() {
                current.reasoning
            } else {
                None
            };
            // `current` is this computer's selection: its saved account and
            // Claude connection, and any pick the cloud catalog lacks, stay
            // behind.
            if same.is_some() {
                *self.defaults.model_options_mut(provider.id, &model) =
                    super::cloud_options(same, current.model_options);
            }
            self.config.harness = Some(provider.id);
            self.config.model = Some(model);
        } else {
            self.config.harness = None;
            self.config.model = None;
            self.config.reasoning = None;
        }
    }
    pub(super) fn ensure_cloud(&mut self, cx: &mut Context<Self>) {
        // Local-only builds never load cloud destinations, so the device and
        // project pickers list only this computer's projects.
        if !crate::cloud_beta() || !zuse_viewport::cloud_gate::enabled() {
            return;
        }
        let state = self.state.read(cx);
        // New cloud destinations are for Cloud subscribers. An open cloud
        // chat keeps its own binding. Losing the subscription clears the
        // loaded destinations (the owner below becomes `None`).
        let offered = self.cloud.task_binding.is_some() || state.cloud_access().offers_cloud();
        let owner = self
            .cloud
            .task_binding
            .as_ref()
            .map(|binding| binding.target.subject.clone())
            .or_else(|| state.cloud_user_id().map(str::to_owned))
            .filter(|_| offered);
        let organization = self
            .cloud
            .task_binding
            .as_ref()
            .map(|binding| binding.target.organization.clone())
            .unwrap_or_else(|| state.cloud_organization_id().map(str::to_owned));
        let engine = self
            .cloud
            .task_binding
            .as_ref()
            .map(|binding| binding.target.controller.clone())
            .or_else(|| state.engine().map(|engine| engine.controller()));
        if self.cloud.owner != owner || self.cloud.organization != organization {
            self.cloud.frozen = false;
            self.cloud.sizes_expanded = false;
            self.cloud.owner = owner.clone();
            self.cloud.organization = organization.clone();
            self.cloud.context = Value::Null;
            self.cloud.loaded = false;
            self.cloud.rows.clear();
            self.cloud.task = None;
            self.cloud.models.clear();
            self.cloud.harnesses = Loadable::Idle;
            self.cloud.catalog = None;
            self.cloud.model_error = None;
            self.cloud.model_waiting = false;
            self.cloud.error = None;
            *self.cloud.connection_choices.borrow_mut() = ConnectionChoices::default();
            self.catalog_rev += 1;
        }
        if self.cloud.loaded || self.cloud.task.is_some() {
            return;
        }
        let Some(owner) = owner else {
            return;
        };
        let Some(engine) = engine else {
            return;
        };
        self.cloud.loaded = true;
        // The last context this account saw paints immediately; the fresh
        // read below replaces it.
        let cached = cx
            .default_global::<CloudContextCache>()
            .0
            .get(&(owner.clone(), organization.clone()))
            .cloned();
        let had_cache = cached.is_some();
        if let Some(value) = cached {
            self.apply_cloud_context(value, &owner, cx);
        }
        let request_owner = owner.clone();
        let request_organization = organization.clone();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(methods::CLOUD_CONTEXT, json!({"expectedAccountId":request_owner,"expectedOrganizationId":request_organization}))
                .await
        });
        self.cloud.task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let current=this.cloud.task_binding.as_ref().map(|binding|(Some(binding.target.subject.as_str()),binding.target.organization.as_deref()))
                    .unwrap_or_else(||(this.state.read(cx).cloud_user_id(),this.state.read(cx).cloud_organization_id()));
                if current!=(Some(owner.as_str()),organization.as_deref())||this.cloud.owner.as_deref()!=Some(owner.as_str()){return;}
                this.cloud.task = None;
                match result {
                    Ok(Ok(value))
                        if value["accountId"].as_str() == Some(owner.as_str()) && value["organizationId"].as_str()==organization.as_deref() =>
                    {
                        cx.default_global::<CloudContextCache>()
                            .0
                            .insert((owner.clone(), organization.clone()), value.clone());
                        this.apply_cloud_context(value, &owner, cx);
                    }
                    // A cached catalog is already on screen; a failed refresh
                    // keeps it rather than replacing it with an error.
                    Ok(Err(_)) | Err(_) if had_cache => {}
                    result => {
                        let error = match result {
                            Ok(Err(error)) => error,
                            _ => {
                                zuse_rpc::RpcError::Failed("Could not load Cloud destinations. Open the picker again to retry.".into())
                            }
                        };
                        this.receive_cloud_model_error(error, cx);
                    }
                }
                cx.notify();
            });
        }));
    }
    /// Show a cloud context: its destinations and the selected provider's
    /// models. Fresh replies and the cached copy shown before them both land
    /// here.
    fn apply_cloud_context(&mut self, value: Value, owner: &str, cx: &mut Context<Self>) {
        self.cloud.context = value.clone();
        let provider = self
            .cloud
            .task_binding
            .as_ref()
            .map(|binding| binding.provider.clone())
            .unwrap_or_else(|| {
                let project = self.state.read(cx).cloud_project.clone();
                providers::select(&value).unwrap_or_else(|_| {
                    project
                        .as_ref()
                        .and_then(|p| p["providerId"].as_str())
                        .unwrap_or_default()
                        .to_owned()
                })
            });
        if self.cloud.task_binding.is_none() {
            self.state.update(cx, |state, _| {
                if let Some(project) = &mut state.cloud_project {
                    project["providerId"] = json!(provider);
                }
            });
        }
        let catalog = if value["providerAgentCatalogs"].is_object() {
            value["providerAgentCatalogs"][provider].clone()
        } else {
            value["agentCatalog"].clone()
        };
        if self.cloud.task_binding.is_none() {
            self.cloud.catalog = None;
            self.cloud.models.clear();
            self.cloud.harnesses = Loadable::Idle;
        }
        self.receive_cloud_models(catalog, cx);
        if self.cloud.task_binding.is_none() {
            self.align_cloud_model(cx);
        }
        self.cloud.rows = value["projects"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|mut row| {
                row["accountId"] = value["ownerId"]
                    .as_str()
                    .map(|s| json!(s))
                    .unwrap_or_else(|| json!(owner));
                if row["providerId"].is_null() || row["providerId"] == "box" {
                    row["providerId"] = json!("boxd");
                }
                row
            })
            .collect();
        self.cloud.error = None;
    }
    /// Cloud status only matters once the account has cloud destinations; a
    /// failed or signed-out lookup with nothing to offer stays out of the
    /// computer picker.
    fn cloud_notice(&self) -> Option<String> {
        (!self.cloud.rows.is_empty())
            .then(|| self.cloud.error.clone())
            .flatten()
    }
    /// Every cloud repository the picker offers, unfiltered.
    pub(super) fn cloud_project_list(&self) -> &[Value] {
        &self.cloud.rows
    }
    /// The project picker's cloud rows: repositories with no local checkout
    /// here. A linked repository is its local project's one row; Cloud or
    /// Local is then the Workspace picker's choice.
    pub(super) fn filtered_cloud_projects(&self, cx: &App) -> Vec<Value> {
        let query = self.search.read(cx).text().to_lowercase();
        let spaces = &self.state.read(cx).spaces;
        self.cloud
            .rows
            .iter()
            .filter(|p| p["canCreate"] != false)
            .filter(|p| !linked_to_local(p, &self.cloud.rows, spaces))
            .filter(|p| {
                format!(
                    "{} {}",
                    p["displayName"].as_str().unwrap_or(""),
                    p["repositoryIdentity"].as_str().unwrap_or("")
                )
                .to_lowercase()
                .contains(&query)
            })
            .cloned()
            .collect()
    }
    pub(crate) fn cloud_connection_for(&self, agent: HarnessId) -> Option<String> {
        self.cloud.connection_choices.borrow_mut().resolve(
            &self.cloud.context,
            self.cloud.owner.as_deref()?,
            self.cloud.organization.as_deref(),
            agent,
        )
    }
    pub(crate) fn cloud_launch_provider(&self, _cx: &App) -> Result<String, String> {
        if let Some(binding) = &self.cloud.task_binding {
            return Ok(binding.provider.clone());
        }
        providers::select(&self.cloud.context)
    }
    pub(crate) fn cloud_launch_size(&self, provider: &str, cx: &App) -> Result<String, String> {
        let state = self.state.read(cx);
        // Plan sizes are the same for every provider; provider sizes only
        // carry over while the provider matches.
        let plan_sizes = !providers::sizes(&self.cloud.context).is_empty();
        let preferred = state
            .cloud_project
            .as_ref()
            .filter(|project| plan_sizes || project["providerId"] == provider)
            .and_then(|project| project["sizeId"].as_str());
        providers::size(&self.cloud.context, provider, preferred)
    }
    /// The size row shown for new computers: the remembered size while the
    /// plan allows it, else the default.
    fn cloud_selected_size(
        &self,
        cx: &App,
    ) -> Option<zuse_protocol::cloud_billing::plans::SizeOption> {
        let sizes = providers::sizes(&self.cloud.context);
        let preferred = self
            .state
            .read(cx)
            .cloud_project
            .as_ref()
            .and_then(|project| project["sizeId"].as_str().map(str::to_owned));
        sizes
            .iter()
            .find(|s| s.available && Some(&s.id) == preferred.as_ref())
            .or_else(|| {
                sizes.iter().find(|s| {
                    s.available && s.id == zuse_protocol::cloud_billing::plans::DEFAULT_SIZE
                })
            })
            .or_else(|| sizes.iter().find(|s| s.available))
            .cloned()
    }
    /// The Cloud row's size, as "4 vCPU · 16 GB". A task's computer is fixed.
    pub(super) fn cloud_size_meta(&self, cx: &App) -> Option<String> {
        self.cloud_selected_size(cx)
            .filter(|_| self.cloud.task_binding.is_none())
            .map(|size| size_resources(&size))
    }
    /// Picking a size the plan lacks opens Billing to upgrade instead.
    fn choose_cloud_size(
        &mut self,
        size: zuse_protocol::cloud_billing::plans::SizeOption,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cloud.task_binding.is_some() || self.cloud_launch_frozen() {
            return;
        }
        if !size.available {
            self.close(cx);
            window.dispatch_action(Box::new(crate::shell::OpenBilling), cx);
            return;
        }
        self.cloud.sizes_expanded = false;
        if let Some(mut project) = self.cloud_destination(cx) {
            project["sizeId"] = json!(size.id);
            self.select_cloud(project, cx);
        }
        cx.notify();
    }
    /// The Cloud row's size submenu, anchored beside and above the row.
    fn cloud_size_rows(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let locked = self.cloud.task_binding.is_some();
        let selected = self.cloud_selected_size(cx);
        let mut view = div().absolute().inset_0();
        if !locked && self.cloud.sizes_expanded {
            let theme = Theme::of(cx).for_popup();
            let mut card = crate::popover::popover_card(&theme)
                .w(px(240.))
                .p(px(4.))
                .gap(px(0.))
                .relative()
                .flex()
                .flex_col();
            for (i, size) in providers::sizes(&self.cloud.context)
                .into_iter()
                .enumerate()
            {
                let chosen = selected.as_ref().is_some_and(|s| s.id == size.id);
                let debug_id = format!("cloud-computer-size-{}", size.id);
                let label = providers::size_label(&size);
                let name = size
                    .label
                    .split(" · ")
                    .next()
                    .unwrap_or(&size.label)
                    .to_owned();
                let resources = size_resources(&size);
                let upgrade = size
                    .requires_plan
                    .filter(|_| !size.available)
                    .map(|plan| format!("Upgrade to {}", plan.plan().name));
                card = card.child(
                    div()
                        .id(("cloud-computer-size", i))
                        .debug_selector(move || debug_id.clone())
                        .role(gpui::Role::RadioButton)
                        .aria_label(label)
                        .aria_selected(chosen)
                        .tab_index(0)
                        .min_w_0()
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .when(chosen, |row| row.bg(theme.element_hover.opacity(0.6)))
                        .hover(|row| row.bg(theme.element_hover))
                        .focus_visible(|row| row.bg(theme.element_hover))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(12.)).line_height(px(16.)).child(name))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .line_height(px(14.))
                                        .text_color(theme.text_muted)
                                        .child(resources),
                                ),
                        )
                        .when_some(upgrade, |row, upgrade| {
                            row.child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme.text_muted)
                                    .child(upgrade),
                            )
                        })
                        .child(zuse_viewport::creation_style::selection(chosen))
                        .on_key_down(|e: &KeyDownEvent, _, cx| {
                            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                                cx.stop_propagation();
                            }
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.choose_cloud_size(size.clone(), window, cx)
                        })),
                );
            }
            let entity = cx.entity().downgrade();
            card = card.child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let _ =
                            entity.update(cx, |this, _| this.cloud.size_menu_bounds = Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
            view = view.child(crate::popover::nested_menu_right_above(
                "cloud-size-submenu",
                card.into_any_element(),
            ));
        }
        view.into_any_element()
    }
    /// The Cloud row's trailing size control: "4 vCPU · 16 GB ▸" opens the
    /// size submenu without picking Cloud.
    fn cloud_size_trigger(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.cloud.task_binding.is_some() {
            return Some(zuse_viewport::creation_style::meta("Task computer").into_any_element());
        }
        let size = self.cloud_size_meta(cx)?;
        let theme = Theme::of(cx).for_popup();
        Some(
            div()
                .id("cloud-size-menu")
                .debug_selector(|| "cloud-size-menu".into())
                .role(gpui::Role::Button)
                .aria_label("Computer size")
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(4.))
                .py(px(2.))
                .rounded(px(5.))
                .hover(|v| v.bg(theme.element_hover))
                .child(zuse_viewport::creation_style::meta(size))
                .child(zuse_viewport::creation_style::meta("▸"))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.cloud.sizes_expanded = !this.cloud.sizes_expanded;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }
    pub(crate) fn cloud_v2_available(&self, provider: &str) -> bool {
        self.cloud.context["commandAdmissionVersion"] == 2
            && self.cloud.context["computerCapabilities"]["providers"]
                .as_array()
                .is_some_and(|rows| {
                    rows.iter()
                        .any(|p| p["id"] == provider && p["commandAdmissionVersion"] == 2)
                })
    }
    /// Most files a new cloud chat's first message may carry, as the server
    /// advertises (eight when it doesn't).
    pub(crate) fn cloud_launch_attachment_limit(&self) -> usize {
        zuse_protocol::cloud_assets::advertised_limit(
            &self.cloud.context[zuse_protocol::cloud_assets::LAUNCH_LIMIT_FIELD],
        )
    }
    /// The server starts a new chat's computer before its first-message
    /// files finish uploading, and holds the first turn until they land.
    pub(crate) fn cloud_launch_attachment_hold(&self, provider: &str) -> bool {
        self.cloud_v2_available(provider)
            && self.cloud.context["launchAttachmentHoldVersion"]
                == zuse_protocol::cloud_assets::LAUNCH_ATTACHMENT_HOLD_VERSION
    }
    pub(super) fn cloud_destination(&self, cx: &App) -> Option<Value> {
        let state = self.state.read(cx);
        availability::destination(
            state.cloud_project.as_ref(),
            state
                .selected_space_row()
                .and_then(|space| space.remote_repository.as_deref()),
            &self.cloud.rows,
        )
    }
    fn open_cloud_setup(&mut self, cx: &mut Context<Self>) {
        let target = {
            let state = self.state.read(cx);
            state
                .engine()
                .map(|engine| engine.controller())
                .zip(state.cloud_user_id().map(str::to_owned))
                .map(|(engine, user)| {
                    (
                        engine,
                        user,
                        state.cloud_organization_id().map(str::to_owned),
                    )
                })
        };
        self.cloud.refresh();
        self.close(cx);
        if let Some((controller, subject, organization)) = target {
            crate::cloud_history::open_setup(controller, subject, organization, cx);
        }
    }
    /// Adds `repository` (`owner/repo`) to Cloud through the GitHub
    /// installation that grants it, then picks it for this chat. Without
    /// access, Cloud setup opens to grant it.
    fn connect_cloud_repository(&mut self, repository: String, cx: &mut Context<Self>) {
        let (engine, owner, organization, scope) = {
            let state = self.state.read(cx);
            let Some(engine) = state.engine().map(|engine| engine.controller()) else {
                return;
            };
            let Some(owner) = state.cloud_user_id().map(str::to_owned) else {
                return;
            };
            let organization = state.cloud_organization_id().map(str::to_owned);
            let scope = organization
                .as_ref()
                .map(|org| format!("organization:{org}"))
                .unwrap_or_else(|| owner.clone());
            (engine, owner, organization, scope)
        };
        // The chat the connection is for; picking another project meanwhile
        // must not be pulled onto Cloud when it finishes.
        let origin = self.state.read(cx).selected_space.clone();
        self.cloud.connecting = true;
        self.cloud.error = None;
        cx.notify();
        let params = json!({"expectedAccountId":owner,"expectedOrganizationId":organization});
        let key = uuid::Uuid::new_v4().to_string();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            let github = engine
                .client()
                .call_scoped(methods::CLOUD_GITHUB, params.clone())
                .await
                .map_err(|e| e.to_string())?;
            let Some(repo) = github["data"]["repositories"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|r| {
                    r["nameWithOwner"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case(&repository))
                })
                .cloned()
            else {
                return Ok(None);
            };
            let mut request = params;
            request["repositoryUrl"] = repo["httpsUrl"].clone();
            request["defaultBranch"] = json!(repo["defaultBranch"].as_str().unwrap_or("main"));
            request["visibility"] = json!(if repo["isPrivate"] == true {
                "private"
            } else {
                "public"
            });
            request["idempotencyKey"] = json!(key);
            let connected = engine
                .client()
                .call_scoped(methods::CLOUD_PROJECT_CONNECT, request)
                .await
                .map_err(|e| e.to_string())?;
            Ok::<_, String>(Some(connected["data"].clone()))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.finish_cloud_connect(origin, scope, result, cx)
            });
        })
        .detach();
    }
    /// A repository connection came back. The connected repository joins
    /// the catalog either way; Cloud is picked (or setup opened) only while
    /// the chat is still on the project the connection started from.
    fn finish_cloud_connect(
        &mut self,
        origin: Option<String>,
        scope: String,
        result: Result<Option<Value>, String>,
        cx: &mut Context<Self>,
    ) {
        self.cloud.connecting = false;
        let current = self.state.read(cx).selected_space == origin
            && self.state.read(cx).cloud_project.is_none();
        match result {
            Ok(Some(project)) if project["projectId"].is_string() => {
                let row = json!({
                    "projectId": project["projectId"],
                    "repositoryIdentity": project["repositoryIdentity"],
                    "repositoryUrl": project["repositoryUrl"],
                    "displayName": project["displayName"],
                    "defaultBranch": project["defaultBranch"],
                    "accountId": scope,
                    "providerId": "boxd",
                });
                self.cloud.rows.push(row.clone());
                if current {
                    self.select_cloud(row, cx);
                }
                // Reload destinations so the new repository is listed.
                self.cloud.refresh();
            }
            // GitHub doesn't grant this repository yet: set it up.
            Ok(_) if current => self.open_cloud_setup(cx),
            Ok(_) => {}
            Err(error) => self.cloud.error = Some(error),
        }
        cx.notify();
    }
    /// Cloud's account context has been read (or painted from cache).
    pub(super) fn cloud_context_known(&self) -> bool {
        !self.cloud.context.is_null()
    }
    /// Cloud is a row the keyboard can land on.
    pub(super) fn cloud_offer_selectable(&self, cx: &App) -> bool {
        matches!(
            self.cloud_offer(cx),
            CloudOffer::Repository(_) | CloudOffer::Connect(_) | CloudOffer::ChooseRepository
        )
    }
    /// How the computer picker offers Cloud for this chat.
    pub(super) fn cloud_offer(&self, cx: &App) -> CloudOffer {
        let state = self.state.read(cx);
        let ready = self.cloud_launch_provider(cx);
        availability::offer(&availability::Facts {
            offers_cloud: self.cloud.task_binding.is_some() || state.cloud_access().offers_cloud(),
            selected: state.cloud_project.as_ref(),
            local_repository: state
                .selected_space_row()
                .and_then(|space| space.remote_repository.as_deref()),
            rows: &self.cloud.rows,
            ready: ready.as_ref().map(|_| ()).map_err(String::as_str),
        })
    }
    pub(super) fn cloud_project_rows(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_cloud(cx);
        let selected = self
            .state
            .read(cx)
            .cloud_project
            .as_ref()
            .map(|p| p["projectId"].clone());
        let base = self.filtered_project_rows(cx).len() + 1;
        let labels = self.state.read(cx).project_labels(&self.cloud.rows);
        let mut view = div().flex().flex_col();
        for (i, project) in self.filtered_cloud_projects(cx).into_iter().enumerate() {
            let chosen = selected.as_ref() == Some(&project["projectId"]);
            view = view.child(
                zuse_viewport::creation_style::option(
                    ("cloud-project", i),
                    cloud_project_label(&project, &labels),
                    "folder",
                    chosen,
                )
                .h(px(32.))
                .when(self.active == base + i, |v| {
                    v.bg(Theme::of(cx).element_hover)
                })
                .child(zuse_viewport::creation_style::selection(chosen))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_cloud(project.clone(), cx);
                })),
            );
        }
        // Computer/model readiness is unrelated to selecting a repository.
        // Cloud setup errors belong to the computer picker, not local projects.
        view.into_any_element()
    }
    pub(super) fn select_cloud_index(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.filtered_cloud_projects(cx).get(i).cloned() {
            self.select_cloud(row, cx);
        }
    }
    pub(super) fn select_cloud_destination(&mut self, cx: &mut Context<Self>) {
        match self.cloud_offer(cx) {
            CloudOffer::Repository(row) => self.select_cloud(row, cx),
            CloudOffer::Connect(repository) => {
                if !self.cloud.connecting {
                    self.connect_cloud_repository(repository, cx);
                }
            }
            CloudOffer::ChooseRepository => {
                self.cloud.choose_repository = !self.cloud.choose_repository;
                cx.notify();
            }
            CloudOffer::Unavailable(_) | CloudOffer::Hidden => {}
        }
    }
    /// The connected repositories, for a chat that picked Cloud without one.
    fn cloud_repository_choices(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut view = div().flex().flex_col().pl(px(12.));
        let rows: Vec<Value> = self
            .cloud
            .rows
            .iter()
            .filter(|row| availability::launchable(row))
            .cloned()
            .collect();
        let labels = self.state.read(cx).project_labels(&self.cloud.rows);
        for (i, row) in rows.into_iter().enumerate() {
            let name = cloud_project_label(&row, &labels);
            view = view.child(
                zuse_viewport::creation_style::option(
                    ("cloud-choose-repository", i),
                    name,
                    "folder",
                    false,
                )
                .h(px(30.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.cloud.choose_repository = false;
                    this.select_cloud(row.clone(), cx);
                })),
            );
        }
        view.into_any_element()
    }
    /// The computer picker's Cloud part: one Cloud row (size inline, with
    /// its submenu), and Cloud setup only while Cloud isn't set up.
    pub(super) fn cloud_rows(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_cloud(cx);
        let theme = Theme::of(cx).for_popup();
        let selected = self
            .state
            .read(cx)
            .cloud_project
            .as_ref()
            .map(|p| p["projectId"].clone());
        let offer = self.cloud_offer(cx);
        let on_repository = matches!(offer, CloudOffer::Repository(_));
        let size_trigger = on_repository.then(|| self.cloud_size_trigger(cx)).flatten();
        let size_rows = on_repository.then(|| self.cloud_size_rows(cx));
        let size_notice = (on_repository && self.cloud.task_binding.is_none())
            .then(|| self.cloud_launch_provider(cx).err())
            .flatten();
        let active = self.active == self.filtered_device_rows(cx).len();
        let choices = (matches!(offer, CloudOffer::ChooseRepository)
            && self.cloud.choose_repository)
            .then(|| self.cloud_repository_choices(cx));
        let connecting = self.cloud.connecting;
        let needs_setup = self.state.read(cx).cloud_access().offers_cloud()
            && matches!(offer, CloudOffer::Hidden | CloudOffer::Unavailable(_));
        div()
            .flex()
            .flex_col()
            .when_some(
                match &offer {
                    CloudOffer::Repository(row) => Some(row.clone()),
                    _ => None,
                },
                |view, row| {
                    let selected = selected.as_ref() == Some(&row["projectId"]);
                    view.child(zuse_viewport::creation_style::separator())
                        .child(
                            div()
                                .relative()
                                .child(
                                    zuse_viewport::creation_style::option(
                                        "cloud-destination",
                                        "Cloud",
                                        "cloud-dither",
                                        selected,
                                    )
                                    .debug_selector(|| "cloud-destination".into())
                                    .when(active, |v| v.bg(theme.element_hover))
                                    .children(size_trigger)
                                    .child(zuse_viewport::creation_style::selection(selected))
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if selected
                                                && this.cloud.task_binding.is_none()
                                                && this.cloud_size_meta(cx).is_some()
                                            {
                                                this.cloud.sizes_expanded =
                                                    !this.cloud.sizes_expanded;
                                                cx.notify();
                                            } else {
                                                this.select_cloud(row.clone(), cx);
                                            }
                                        },
                                    )),
                                )
                                .children(size_rows),
                        )
                        .when_some(size_notice, |view, reason| {
                            view.child(
                                div()
                                    .p_2()
                                    .text_size(px(11.))
                                    .text_color(theme.warning)
                                    .child(reason),
                            )
                        })
                },
            )
            // The project's GitHub repository isn't in Cloud yet: Cloud
            // connects it, then picks it.
            .when_some(
                match &offer {
                    CloudOffer::Connect(repository) => Some(repository.clone()),
                    _ => None,
                },
                |view, repository| {
                    view.child(zuse_viewport::creation_style::separator())
                        .child(
                            zuse_viewport::creation_style::option(
                                "cloud-destination",
                                "Cloud",
                                "cloud-dither",
                                false,
                            )
                            .debug_selector(|| "cloud-connect".into())
                            .when(active, |v| v.bg(theme.element_hover))
                            .child(zuse_viewport::creation_style::meta(if connecting {
                                "Connecting…"
                            } else {
                                "Connect repository"
                            }))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if !this.cloud.connecting {
                                        this.connect_cloud_repository(repository.clone(), cx);
                                    }
                                },
                            )),
                        )
                },
            )
            // No Cloud repository for this chat yet: Cloud asks which one.
            .when(matches!(offer, CloudOffer::ChooseRepository), |view| {
                let open = self.cloud.choose_repository;
                view.child(zuse_viewport::creation_style::separator())
                    .child(
                        zuse_viewport::creation_style::option(
                            "cloud-destination",
                            "Cloud",
                            "cloud-dither",
                            false,
                        )
                        .debug_selector(|| "cloud-choose-repository".into())
                        .when(active, |v| v.bg(theme.element_hover))
                        .child(zuse_viewport::creation_style::meta(if open {
                            "Choose a repository ▾"
                        } else {
                            "Choose a repository ▸"
                        }))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cloud.choose_repository = !this.cloud.choose_repository;
                            cx.notify();
                        })),
                    )
                    .children(choices)
            })
            // Listed with the reason rather than hidden.
            .when_some(
                match &offer {
                    CloudOffer::Unavailable(reason) => Some(reason.clone()),
                    _ => None,
                },
                |view, reason| {
                    view.child(zuse_viewport::creation_style::separator())
                        .child(
                            zuse_viewport::creation_style::option(
                                "cloud-destination",
                                "Cloud",
                                "cloud-dither",
                                false,
                            )
                            .debug_selector(|| "cloud-unavailable".into())
                            .opacity(0.6)
                            .child(zuse_viewport::creation_style::meta("Not ready")),
                        )
                        .child(
                            div()
                                .px_2()
                                .pb_1()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .child(SharedString::from(reason)),
                        )
                },
            )
            // Cloud setup is for Cloud subscribers whose Cloud can't run this
            // chat yet; once it can, setup lives in Settings.
            .when(needs_setup, |view| {
                view.child(zuse_viewport::creation_style::separator())
                    .child(
                        zuse_viewport::creation_style::option(
                            "add-computer",
                            "Cloud setup…",
                            "cloud-dither",
                            false,
                        )
                        .debug_selector(|| "connect-project-to-cloud".into())
                        .role(gpui::Role::Button)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let target = {
                                let state = this.state.read(cx);
                                state
                                    .engine()
                                    .map(|engine| engine.controller())
                                    .zip(state.cloud_user_id().map(str::to_owned))
                                    .map(|(engine, user)| {
                                        (
                                            engine,
                                            user,
                                            state.cloud_organization_id().map(str::to_owned),
                                        )
                                    })
                            };
                            this.cloud.refresh();
                            this.close(cx);
                            if let Some((controller, subject, organization)) = target {
                                crate::cloud_history::open_setup(
                                    controller,
                                    subject,
                                    organization,
                                    cx,
                                );
                            } else {
                                window.dispatch_action(Box::new(crate::shell::OpenDevices), cx);
                            }
                        })),
                    )
            })
            .when_some(self.cloud_notice(), |view, error| {
                view.child(
                    div()
                        .p_2()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(SharedString::from(error)),
                )
            })
            .into_any_element()
    }
}

/// "4 vCPU · 16 GB": what a size gives, without the plan's name for it.
fn size_resources(size: &zuse_protocol::cloud_billing::plans::SizeOption) -> String {
    format!(
        "{} vCPU · {} GB",
        size.vcpus,
        size.memory_mib.div_ceil(1024)
    )
}

#[cfg(test)]
mod project_selection_tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    fn provider_context() -> Value {
        let mut catalogs = serde_json::Map::new();
        let mut caps = Vec::new();
        for id in ["boxd", "boat", "e2b", "daytona"] {
            catalogs.insert(id.into(),json!({"providers":[{"id":"codex","name":"Codex","defaultModel":format!("{id}-model"),"models":[{"id":format!("{id}-model"),"label":id}]}]}));
            caps.push(json!({"id":id,"configured":true,"managedBaseReady":true,"commandAdmissionVersion":2,"preservesDisk":true,"preservesMemory":id!="daytona","supportsSnapshots":true,"supportsDocker":false,"sizes":[{"id":"default","label":"Standard","vcpus":2,"memoryMib":2048,"diskGib":8}],"unavailableReason":null}));
        }
        json!({"accountId":"fixture-user","ownerId":"fixture-user","organizationId":null,"commandAdmissionVersion":2,"computerCapabilities":{"providers":caps},"providerAgentCatalogs":catalogs})
    }
    struct ComputerRows(Entity<Pickers>);
    impl Render for ComputerRows {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(600.))
                .h(px(300.))
                .child(self.0.update(cx, |pickers, cx| pickers.cloud_rows(cx)))
        }
    }
    struct UnlinkedComputerRows(Entity<Pickers>);
    impl Render for UnlinkedComputerRows {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(600.))
                .h(px(400.))
                .child(self.0.update(cx, |p, cx| p.cloud_rows(cx)))
        }
    }
    #[gpui::test]
    fn unlinked_project_offers_connect_instead_of_unusable_cloud_computer(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new();
                s.apply_cloud_account(json!({"user":{"id":"fixture-user"},"orgId":null}));
                s
            });
            UnlinkedComputerRows(cx.new(|cx| {
                let mut p = Pickers::new(state, cx);
                p.cloud.owner = Some("fixture-user".into());
                p.cloud.loaded = true;
                p.cloud.context = provider_context();
                p
            }))
        });
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear())
            .unwrap();
        {
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            assert!(
                visual.debug_bounds("cloud-computer-options").is_none(),
                "an unlinked local project cannot select a cloud computer"
            );
            assert!(
                visual.debug_bounds("connect-project-to-cloud").is_some(),
                "explicit connection action is available"
            );
        }
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
    #[gpui::test]
    fn unavailable_cloud_provider_offers_setup_instead_of_choose_computer(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
        });
        let window=cx.add_window(|_,cx| {
            let state=cx.new(|_| {let mut s=AppState::new();s.apply_cloud_account(json!({"user":{"id":"fixture-user"},"orgId":null}));s});
            UnlinkedComputerRows(cx.new(|cx| {
                let mut p=Pickers::new(state,cx);
                p.seed_cloud_creation_for_test(provider_context(),json!({"projectId":"repository","accountId":"fixture-user","providerId":"boxd","repositoryIdentity":"github.com/fixture/repo"}),cx);
                for row in p.cloud.context["computerCapabilities"]["providers"].as_array_mut().unwrap(){row["managedBaseReady"]=json!(false);}
                p
            }))
        });
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear())
            .unwrap();
        {
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            assert!(visual.debug_bounds("cloud-computer-options").is_none());
            assert!(visual.debug_bounds("connect-project-to-cloud").is_some());
        }
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
    #[gpui::test]
    fn computer_row_offers_sizes_and_never_providers(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
        });
        let mut context = provider_context();
        context["computerCapabilities"]["defaultProvider"] = json!("e2b");
        context["computerCapabilities"]["computerSizes"] = json!([
            {"id":"default","label":"Standard · 4 vCPU · 16 GB","vcpus":4,"memoryMib":16384,"machineRate":4,"available":true},
            {"id":"large","label":"Large · 8 vCPU · 32 GB","vcpus":8,"memoryMib":32768,"machineRate":8,"available":false,"requiresPlan":"cloud-max"}
        ]);
        let seeded = context.clone();
        let handle=cx.add_window(|_,cx| {
            let state=cx.new(|_| {let mut state=AppState::new();state.apply_cloud_account(json!({"user":{"id":"fixture-user"},"orgId":null}));state});
            ComputerRows(cx.new(|cx| {let mut pickers=Pickers::new(state,cx);pickers.seed_cloud_creation_for_test(seeded,json!({"projectId":"repository","accountId":"fixture-user","providerId":"boxd","repositoryIdentity":"github.com/fixture/repo"}),cx);pickers.cloud.sizes_expanded=true;pickers}))
        });
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
        {
            let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
            for id in [
                "cloud-computer-provider-boxd",
                "cloud-computer-provider-boat",
                "cloud-computer-provider-e2b",
                "cloud-computer-provider-daytona",
            ] {
                assert!(visual.debug_bounds(id).is_none(), "{id}");
            }
            assert!(visual.debug_bounds("cloud-computer-size-default").is_some());
            // Large needs Cloud Max: clicking it offers the upgrade and keeps Standard.
            let large = visual
                .debug_bounds("cloud-computer-size-large")
                .expect("large size row painted");
            visual.simulate_click(large.center(), gpui::Modifiers::default());
        }
        cx.run_until_parked();
        handle
            .read_with(cx, |host, cx| {
                let p = host.0.read(cx);
                let project = p.state.read(cx).cloud_project.clone().unwrap();
                assert_eq!(project["projectId"], "repository");
                // The account default provider, not the repository's hint.
                assert_eq!(project["providerId"], "e2b");
                assert_eq!(p.cloud_launch_provider(cx).unwrap(), "e2b");
                assert_eq!(p.cloud_launch_size("e2b", cx).unwrap(), "default");
                assert_eq!(p.resolved(cx).model.as_deref(), Some("e2b-model"));
                let labels: Vec<_> = providers::sizes(&p.cloud.context)
                    .iter()
                    .map(providers::size_label)
                    .chain(p.cloud_size_meta(cx))
                    .collect();
                assert_eq!(
                    labels,
                    [
                        "Standard · 4 vCPU · 16 GB",
                        "Large · 8 vCPU · 32 GB · Cloud Max",
                        "4 vCPU · 16 GB"
                    ]
                );
                for label in labels {
                    assert!(
                        !zuse_protocol::cloud_billing::plans::names_infrastructure(&label),
                        "{label}"
                    );
                }
            })
            .unwrap();
        // On Cloud Max, Large is selectable and becomes the request's size.
        handle
            .update(cx, |host, _, cx| {
                host.0.update(cx, |p, cx| {
                    p.cloud.context["computerCapabilities"]["computerSizes"][1]["available"] =
                        json!(true);
                    p.cloud.sizes_expanded = true;
                    cx.notify();
                })
            })
            .unwrap();
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
        {
            let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
            let large = visual
                .debug_bounds("cloud-computer-size-large")
                .expect("large size row painted");
            visual.simulate_click(large.center(), gpui::Modifiers::default());
        }
        cx.run_until_parked();
        handle
            .read_with(cx, |host, cx| {
                let p = host.0.read(cx);
                assert_eq!(p.cloud_launch_size("e2b", cx).unwrap(), "large");
                assert_eq!(p.cloud_size_meta(cx).as_deref(), Some("8 vCPU · 32 GB"));
            })
            .unwrap();
        handle
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
    /// Cloud is chosen once, in the computer picker: this computer appears
    /// once however many checkouts it holds, the Cloud row carries its size
    /// with a submenu, and a chat bound for Cloud has no workspace chip.
    #[gpui::test]
    fn cloud_is_one_computer_picker_row_with_its_size_inline(cx: &mut gpui::TestAppContext) {
        use super::super::workspace::WorkspaceChoice;
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
        });
        let mut context = provider_context();
        context["computerCapabilities"]["computerSizes"] = json!([
            {"id":"default","label":"Standard · 4 vCPU · 16 GB","vcpus":4,"memoryMib":16384,"machineRate":4,"available":true},
            {"id":"large","label":"Large · 8 vCPU · 32 GB","vcpus":8,"memoryMib":32768,"machineRate":8,"available":true}
        ]);
        let checkout = |id: &str| Space {
            id: id.into(),
            device_id: "mac".into(),
            remote_repository: Some("github.com/o/zuse".into()),
            path: format!("/mac/{id}"),
            name: Some("zuse".into()),
            git_detected: true,
            git_checked_at: None,
            checkout_id: None,
            repository_id: Some("github.com/o/zuse".into()),
            created_at: chrono::DateTime::<chrono::Utc>::UNIX_EPOCH,
        };
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new();
                s.apply_cloud_account(json!({"user":{"id":"fixture-user"},"orgId":null}));
                s.local_device_id = Some("mac".into());
                s.devices = vec![
                    serde_json::from_value(json!({
                        "id":"mac","name":"Mac","platform":"macos","lastSeenAt":null
                    }))
                    .unwrap(),
                ];
                // This computer holds two checkouts of the project.
                s.apply_spaces(vec![checkout("zuse"), checkout("zuse-copy")]);
                s.selected_space = Some("zuse-copy".into());
                s
            });
            UnlinkedComputerRows(cx.new(|cx| {
                let mut p = Pickers::new(state, cx);
                p.cloud.owner = Some("fixture-user".into());
                p.cloud.loaded = true;
                p.cloud.context = context;
                p.cloud.rows = vec![json!({
                    "projectId":"zuse","accountId":"fixture-user","providerId":"boxd",
                    "repositoryIdentity":"github.com/o/zuse","displayName":"zuse"
                })];
                p
            }))
        });
        window
            .read_with(cx, |host, cx| {
                let p = host.0.read(cx);
                assert_eq!(
                    p.workspace_choices(cx),
                    [WorkspaceChoice::Worktree, WorkspaceChoice::Local]
                );
                assert!(p.shows_workspace_chip(cx));
                // One row for this computer, on the checkout in use.
                let rows = p.device_rows(cx);
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].space.as_ref().unwrap().id, "zuse-copy");
            })
            .unwrap();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear())
            .unwrap();
        {
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            let row = visual
                .debug_bounds("cloud-destination")
                .expect("Cloud row painted");
            let size = visual
                .debug_bounds("cloud-size-menu")
                .expect("size sits on the Cloud row");
            assert!(row.contains(&size.center()));
            // No separate computer row, and setup isn't offered once set up.
            assert!(visual.debug_bounds("cloud-computer-options").is_none());
            assert!(visual.debug_bounds("connect-project-to-cloud").is_none());
            assert!(visual.debug_bounds("cloud-computer-size-default").is_none());
            visual.simulate_click(size.center(), gpui::Modifiers::default());
        }
        cx.run_until_parked();
        window
            .read_with(cx, |host, cx| {
                let p = host.0.read(cx);
                assert!(p.cloud.sizes_expanded);
                assert!(
                    p.state.read(cx).cloud_project.is_none(),
                    "opening sizes doesn't pick Cloud"
                );
            })
            .unwrap();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear())
            .unwrap();
        {
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            assert!(visual.debug_bounds("cloud-computer-size-large").is_some());
            let row = visual.debug_bounds("cloud-destination").unwrap();
            visual.simulate_click(
                gpui::point(row.left() + px(20.), row.center().y),
                gpui::Modifiers::default(),
            );
        }
        cx.run_until_parked();
        window
            .read_with(cx, |host, cx| {
                let p = host.0.read(cx);
                assert_eq!(
                    p.state.read(cx).cloud_project.as_ref().unwrap()["projectId"],
                    "zuse"
                );
                assert!(!p.shows_workspace_chip(cx), "Cloud has no workspace chip");
            })
            .unwrap();
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
    /// A connection that finishes after the chat moved to another project
    /// lists the repository but leaves the chat where it is.
    #[gpui::test]
    fn a_late_connection_does_not_pull_another_project_onto_cloud(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| {
            let mut s = AppState::new();
            s.apply_cloud_account(json!({"user":{"id":"fixture-user"},"orgId":null}));
            s.selected_space = Some("other".into());
            s
        });
        let p = cx.new(|cx| {
            let mut p = Pickers::new(state.clone(), cx);
            p.cloud.owner = Some("fixture-user".into());
            p.cloud.loaded = true;
            p.cloud.context = provider_context();
            p.cloud.connecting = true;
            p
        });
        let project = || {
            Ok(Some(
                json!({"projectId":"zuse","repositoryIdentity":"github.com/o/zuse",
                "displayName":"zuse","defaultBranch":"main"}),
            ))
        };
        p.update(cx, |p, cx| {
            p.finish_cloud_connect(Some("zuse".into()), "fixture-user".into(), project(), cx);
            assert!(!p.cloud.connecting);
            assert!(p.state.read(cx).cloud_project.is_none());
            assert!(p.cloud.rows.iter().any(|r| r["projectId"] == "zuse"));
            // Still on the project it started from: Cloud is picked.
            p.cloud.connecting = true;
            p.finish_cloud_connect(Some("other".into()), "fixture-user".into(), project(), cx);
            assert!(!p.cloud.connecting);
            assert_eq!(
                p.state.read(cx).cloud_project.as_ref().unwrap()["projectId"],
                "zuse"
            );
        });
    }
    /// Without remote access the computer chip still offers Cloud to a
    /// subscriber's GitHub project before Cloud's destinations have loaded.
    #[gpui::test]
    fn computer_chip_offers_cloud_before_destinations_load(cx: &mut gpui::TestAppContext) {
        let space = |remote: Option<&str>| Space {
            id: "zuse".into(),
            device_id: "mac".into(),
            remote_repository: remote.map(str::to_owned),
            path: "/mac/zuse".into(),
            name: Some("zuse".into()),
            git_detected: true,
            git_checked_at: None,
            checkout_id: None,
            repository_id: None,
            created_at: chrono::DateTime::<chrono::Utc>::UNIX_EPOCH,
        };
        for (remote, subscribed, shown) in [
            (Some("github.com/o/zuse"), true, true),
            (None, true, false),
            (Some("github.com/o/zuse"), false, false),
        ] {
            let state = cx.new(|_| {
                let mut s = AppState::new();
                if subscribed {
                    s.apply_cloud_account(json!({"user":{"id":"fixture-user"},"orgId":null}));
                }
                s.local_device_id = Some("mac".into());
                s.apply_spaces(vec![space(remote)]);
                s.selected_space = Some("zuse".into());
                s
            });
            let p = cx.new(|cx| Pickers::new(state, cx));
            p.update(cx, |p, cx| {
                assert!(p.cloud.context.is_null());
                assert_eq!(
                    p.shows_device_chip(false, cx),
                    shown,
                    "{remote:?} {subscribed}"
                );
                assert!(p.shows_device_chip(true, cx));
            });
        }
    }
    #[gpui::test]
    fn bound_task_locks_provider_and_preserves_sleeping_model_choice(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (send, receive) = tokio::sync::mpsc::channel(1);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| {
            let mut s = AppState::new();
            s.apply_cloud_account(json!({"user":{"id":"fixture-user"},"orgId":null}));
            s
        });
        let p = cx.new(|cx| Pickers::new(state.clone(), cx));
        p.update(cx, |p, cx| {
            p.seed_cloud_creation_for_test(
                provider_context(),
                json!({"projectId":"repository","accountId":"fixture-user","providerId":"e2b"}),
                cx,
            );
            let target = crate::state::CloudTarget {
                controller,
                subject: "fixture-user".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            let choice = ChatConfig {
                harness: HarnessId::Codex,
                model: Some("retained-model".into()),
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
                plan: false,
            };
            p.bind_cloud_task(target.clone(), "e2b".into(), Some(choice.clone()), cx);
            state.update(cx, |state, _| {
                state.connection = crate::state::ConnectionStatus::Failed("Sleeping".into())
            });
            p.bind_cloud_task(target, "boat".into(), Some(choice), cx);
            assert_eq!(p.cloud_launch_provider(cx).unwrap(), "e2b");
            assert_eq!(
                p.cloud_task_choice().unwrap().model.as_deref(),
                Some("retained-model")
            );
            assert!(matches!(
                state.read(cx).connection,
                crate::state::ConnectionStatus::Failed(_)
            ));
        });
        drop(receive);
    }
    /// Render the production project rows, retaining their real click listeners.
    /// No keyboard helper or direct selection call substitutes for the click.
    struct ProjectRows(Entity<Pickers>);

    impl Render for ProjectRows {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .id("pending-cloud-project-row-fixture")
                .debug_selector(|| "pending-cloud-project-row-fixture".into())
                .w(px(400.))
                .h(px(32.))
                .child(
                    self.0
                        .update(cx, |pickers, cx| pickers.cloud_project_rows(cx)),
                )
        }
    }

    #[gpui::test]
    fn task_model_changes_before_ready_survive_history_rebinding_and_sleep(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (send, receive) = tokio::sync::mpsc::channel(1);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.selected_chat = Some("session".into());
            state
        });
        let pickers = cx.new(|cx| Pickers::new(state.clone(), cx));
        pickers.update(cx, |pickers, cx| {
            let target = crate::state::CloudTarget {
                controller,
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            };
            let seed = ChatConfig {
                harness: HarnessId::Codex,
                model: Some("original".into()),
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
                plan: false,
            };
            pickers.bind_cloud_task(target.clone(), "boxd".into(), Some(seed.clone()), cx);
            // Retain an already-authorized account metadata cache. No guest or
            // catalogue RPC participates in changing this pending command intent.
            pickers.cloud.owner = Some("owner".into());
            pickers.cloud.loaded = true;
            pickers.pick_harness(HarnessId::ClaudeCode, cx);
            pickers.pick_model("explicit-model".into(), cx);
            pickers.pick_reasoning(ReasoningLevel::High, cx);
            pickers.pick_option("mode".into(), "fast".into(), false, cx);
            pickers.bind_cloud_task(target.clone(), "boxd".into(), Some(seed.clone()), cx);
            let choice = pickers.cloud_task_choice().unwrap();
            assert_eq!(choice.harness, Some(HarnessId::ClaudeCode));
            assert_eq!(choice.model.as_deref(), Some("explicit-model"));
            assert_eq!(choice.reasoning, Some(ReasoningLevel::High));
            assert_eq!(choice.model_options["mode"], "fast");
            assert!(state.read(cx).engine().is_none());
            state.update(cx, |state, _| {
                state.connection = crate::state::ConnectionStatus::Failed("Sleeping".into())
            });
            pickers.bind_cloud_task(target, "boxd".into(), Some(seed), cx);
            assert_eq!(
                pickers.cloud_task_choice().unwrap().model.as_deref(),
                Some("explicit-model")
            );
            pickers.clear_cloud_task_binding(cx);
            assert!(pickers.cloud_task_choice().is_none());
        });
        drop(receive);
    }

    /// Reopening a cloud chat builds a new composer whose first seed is the
    /// chat's saved settings. A model the user switched to stays picked
    /// there, even when that seed still names the chat's first model.
    #[gpui::test]
    fn switched_task_model_survives_reopening_the_chat(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (send, receive) = tokio::sync::mpsc::channel(1);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let target = |session: &str| crate::state::CloudTarget {
            controller: controller.clone(),
            subject: "owner".into(),
            organization: None,
            workspace: "task".into(),
            initial_session: session.into(),
        };
        let config = |harness, model: &str| ChatConfig {
            harness,
            model: Some(model.into()),
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
            plan: false,
        };
        let first = config(HarnessId::Codex, "gpt-6.1-sol");
        let switched = config(HarnessId::ClaudeCode, "opus-5.5");
        let composer = |cx: &mut gpui::TestAppContext| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.selected_chat = Some("session".into());
                state
            });
            cx.new(|cx| Pickers::new(state, cx))
        };
        let shown = |pickers: &Entity<Pickers>, cx: &mut gpui::TestAppContext| {
            pickers.read_with(cx, |pickers, _| {
                let choice = pickers.cloud_task_choice().unwrap();
                (choice.harness.unwrap(), choice.model.unwrap())
            })
        };

        let open = composer(cx);
        let remembered = |pickers: &Entity<Pickers>, cx: &mut gpui::TestAppContext| {
            pickers.read_with(cx, |p, _| {
                p.defaults
                    .model_for(HarnessId::ClaudeCode)
                    .map(|model| model.id.clone())
            })
        };
        let defaults_before = remembered(&open, cx);
        open.update(cx, |pickers, cx| {
            pickers.bind_cloud_task(target("session"), "boxd".into(), Some(first.clone()), cx);
            pickers.cloud.owner = Some("owner".into());
            pickers.cloud.loaded = true;
            pickers.pick_harness(HarnessId::ClaudeCode, cx);
            pickers.pick_model("opus-5.5".into(), cx);
            // A turn ends and history is read again: still the chat's first
            // settings on the computer.
            pickers.bind_cloud_task(target("session"), "boxd".into(), Some(first.clone()), cx);
        });
        assert_eq!(shown(&open, cx), (HarnessId::ClaudeCode, "opus-5.5".into()));
        assert_eq!(
            remembered(&open, cx),
            defaults_before,
            "a model picked in one chat is not the new-chat model memory"
        );

        // Reopened before any message carried the pick to the server.
        let reopened = composer(cx);
        reopened.update(cx, |pickers, cx| {
            pickers.bind_cloud_task(target("session"), "boxd".into(), Some(first.clone()), cx)
        });
        assert_eq!(
            shown(&reopened, cx),
            (HarnessId::ClaudeCode, "opus-5.5".into())
        );

        // Another conversation on the same computer keeps its own settings.
        let other = composer(cx);
        other.update(cx, |pickers, cx| {
            pickers.bind_cloud_task(target("other"), "boxd".into(), Some(first.clone()), cx)
        });
        assert_eq!(shown(&other, cx), (HarnessId::Codex, "gpt-6.1-sol".into()));

        // A message ran with the pick; the server's record now leads, so a
        // later choice made on another device shows on the next open.
        reopened.update(cx, |pickers, cx| {
            pickers.bind_cloud_task(target("session"), "boxd".into(), Some(switched.clone()), cx)
        });
        let elsewhere = config(HarnessId::Codex, "gpt-6.1-sol-mini");
        let later = composer(cx);
        later.update(cx, |pickers, cx| {
            pickers.bind_cloud_task(target("session"), "boxd".into(), Some(elsewhere), cx)
        });
        assert_eq!(
            shown(&later, cx),
            (HarnessId::Codex, "gpt-6.1-sol-mini".into())
        );
        drop(receive);
    }

    #[gpui::test]
    fn model_uses_its_connected_agent_without_a_global_account_choice(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| AppState::new());
        let pickers = cx.new(|cx| Pickers::new(state, cx));
        pickers.update(cx, |pickers, _| {
            pickers.cloud.owner = Some("owner".into());
            pickers.cloud.context = json!({"accountId":"owner","ownerId":"owner","organizationId":null,"agentConnections":[
                {"connectionId":"claude-connection","agent":"claude","state":"connected"},
                {"connectionId":"codex-connection","agent":"codex","state":"connected"},
                {"connectionId":"grok-connection","agent":"grok","state":"connected"}
            ]});
            for (agent, expected) in [
                (HarnessId::Codex, "codex-connection"),
                (HarnessId::ClaudeCode, "claude-connection"),
                (HarnessId::Grok, "grok-connection"),
                (HarnessId::Codex, "codex-connection"),
            ] {
                assert_eq!(
                    pickers.cloud_connection_for(agent).as_deref(),
                    Some(expected)
                );
            }
            pickers.cloud.context["agentConnections"][1]["state"] = json!("revoked");
            assert!(pickers.cloud_connection_for(HarnessId::Codex).is_none());
            assert_eq!(
                pickers
                    .cloud_connection_for(HarnessId::ClaudeCode)
                    .as_deref(),
                Some("claude-connection")
            );
        });
    }

    #[gpui::test]
    fn clicking_unprepared_cloud_project_selects_it_without_opening_settings(
        cx: &mut gpui::TestAppContext,
    ) {
        let opened_settings = Rc::new(Cell::new(false));
        let observed_settings = opened_settings.clone();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            cx.on_action(move |_: &crate::shell::OpenCloudSettings, _| {
                observed_settings.set(true);
            });
        });
        let handle = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.apply_cloud_account(json!({"user":{"id":"fixture-user"},"orgId":null}));
                state
            });
            ProjectRows(cx.new(|cx| {
                let mut pickers = Pickers::new(state, cx);
                pickers.cloud.owner = Some("fixture-user".into());
                pickers.cloud.loaded = true;
                pickers.cloud.rows = vec![json!({
                    "projectId":"pending-project",
                    "accountId":"fixture-user",
                    "providerId":"boxd",
                    "repositoryIdentity":"fixture/project",
                    "displayName":"Pending project",
                    "prepared":false,
                    "state":"pending"
                })];
                pickers.open.open(PickerKind::Space);
                pickers
            }))
        });
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
        {
            let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
            let row = visual
                .debug_bounds("pending-cloud-project-row-fixture")
                .expect("the real cloud-project row is painted");
            visual.simulate_click(row.center(), gpui::Modifiers::default());
        }
        cx.run_until_parked();
        handle
            .read_with(cx, |host, cx| {
                let pickers = host.0.read(cx);
                assert_eq!(
                    pickers.state.read(cx).cloud_project.as_ref().unwrap()["projectId"],
                    "pending-project",
                    "mouse selection keeps an unprepared project available to the composer"
                );
                assert_eq!(
                    pickers.open_kind(),
                    None,
                    "successful selection closes the menu"
                );
            })
            .unwrap();
        assert!(
            !opened_settings.get(),
            "an unprepared environment is not a reason to send the user to Settings"
        );
        handle
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

/// A cloud repository's name in a list: short, or `owner/repo` when another
/// repository shares it.
fn cloud_project_label(project: &Value, labels: &crate::state::ProjectLabels) -> String {
    project["projectId"]
        .as_str()
        .and_then(|id| labels.cloud.get(id))
        .cloned()
        .unwrap_or_else(|| zuse_protocol::presentation::cloud_project_short_name(project))
}

/// Whether a cloud repository is the same repository as a local project.
fn linked_to_local(project: &Value, catalog: &[Value], spaces: &[zuse_protocol::Space]) -> bool {
    zuse_protocol::presentation::cloud_project_group(project, catalog, spaces)
        .is_some_and(|group| group.local_space.is_some())
}
