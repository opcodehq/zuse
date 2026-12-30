//! Prepared destinations extend the native device picker and keep local picks intact.
use super::*;
use serde_json::{Value, json};

mod connections;
pub(crate) mod launch;
mod providers;
mod reach;
use crate::cloud_destination::{self as availability, CloudOffer};
use crate::cloud_settings::CloudSettings;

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
use connections::ConnectionChoice;
// Catalogs belong to a chat on one computer, within one account scope.
#[derive(Clone, Hash, PartialEq, Eq)]
struct TaskCatalogKey {
    owner: String,
    organization: Option<String>,
    workspace: String,
    session: String,
    provider: String,
}
#[derive(Default)]
struct TaskCatalogCache(HashMap<TaskCatalogKey, Value>);
impl gpui::Global for TaskCatalogCache {}
impl TaskBinding {
    fn catalog_key(&self) -> TaskCatalogKey {
        TaskCatalogKey {
            owner: self.target.subject.clone(),
            organization: self.target.organization.clone(),
            workspace: self.target.workspace.clone(),
            session: self.target.initial_session.clone(),
            provider: self.provider.clone(),
        }
    }
}
pub(super) fn usable_catalog(value: &Value) -> bool {
    serde_json::from_value::<zuse_protocol::cloud_catalog::CloudAgentCatalog>(value.clone())
        .is_ok_and(|catalog| {
            catalog
                .providers
                .iter()
                .any(|agent| !agent.models.is_empty())
        })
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
    pub(super) context: Value,
    pub(super) loaded: bool,
    task: Option<Task<()>>,
    /// Failed context reads in a row; cleared by a successful read.
    failure: Option<reach::Failure>,
    /// The automatic retry after `failure`.
    retry: Option<Task<()>>,
    rows: Vec<Value>,
    error: Option<String>,
    local_checkout: Option<(Option<String>, CheckoutKind)>,
    connection_choices: std::cell::RefCell<ConnectionChoices>,
    /// The account the server says an Intern's chat runs on, by chat. A bound
    /// chat has it among its settings.
    intern_account: Option<(String, String)>,
    pub(super) catalog: Option<zuse_protocol::cloud_catalog::CloudAgentCatalog>,
    /// The offers `catalog` was listed from, kept with it so a selection
    /// resolves against the same server answer the menu shows.
    pub(super) offers: zuse_protocol::cloud_launch::Offers,
    pub(super) harnesses: Loadable<Vec<HarnessDescriptor>>,
    pub(super) models: HashMap<HarnessId, Loadable<Vec<Model>>>,
    pub(super) model_error: Option<String>,
    pub(super) model_waiting: bool,
}
pub(super) struct TaskBinding {
    pub(super) target: crate::state::CloudTarget,
    pub(super) provider: String,
    connection_id: Option<String>,
    pub(super) managed_models: std::collections::HashSet<String>,
    /// The conversation's settings, the same for every composer showing it.
    pub(super) settings: CloudSettings,
    /// `settings.current()` as this picker paints it.
    pub(super) shown: Option<ChatConfig>,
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

    pub(super) fn refresh(&mut self) {
        self.loaded = false;
    }

    fn load_state(&self) -> reach::ContextLoad<'_> {
        reach::state(&self.context, self.task.is_some(), self.failure.as_ref())
    }

    /// Forget read failures: the account or chat changed.
    fn forget_failure(&mut self) {
        self.failure = None;
        self.retry = None;
    }
}
/// The Cloud part of the composer's pickers as the user sees it, for the
/// desktop release gate (`crate::shell::release_gate`).
#[cfg(all(test, feature = "release-gate"))]
#[derive(Debug)]
pub(crate) struct GateCloud {
    /// The Cloud context finished loading (or failed).
    pub(crate) loaded: bool,
    pub(crate) error: Option<String>,
    pub(crate) model_error: Option<String>,
    /// The repositories Run on → Cloud can start on.
    pub(crate) projects: Vec<Value>,
    /// Every model the model menu lists, `harness/model`.
    pub(crate) models: Vec<String>,
    /// The model chip's label and the selection behind it.
    pub(crate) chip: Option<String>,
    pub(crate) harness: Option<HarnessId>,
    pub(crate) model: Option<String>,
    /// Agents the launch offers can run, with how they are paid for, and
    /// those the offers say still need connecting.
    pub(crate) usable: Vec<(String, String)>,
    pub(crate) connect_required: Vec<String>,
    /// Who pays for the selected model: the usable offers that list it.
    pub(crate) selected_payers: Vec<(String, String)>,
    pub(crate) ready: bool,
    pub(crate) notice: Option<String>,
}

#[cfg(all(test, feature = "release-gate"))]
impl GateCloud {
    /// One line for failure output: counts instead of the whole catalogue.
    pub(crate) fn brief(&self) -> String {
        let credits = self
            .models
            .iter()
            .filter(|id| {
                id.split_once('/')
                    .is_some_and(|(_, model)| zuse_protocol::cloud_launch::is_credit_model(model))
            })
            .count();
        format!(
            "Cloud loaded {}, error {:?}, model error {:?}, {} projects, {} models ({credits} credit), chip {:?} ({:?} {:?}) paid by {:?}, usable {:?}, connect required {:?}, ready {}, notice {:?}",
            self.loaded,
            self.error,
            self.model_error,
            self.projects.len(),
            self.models.len(),
            self.chip,
            self.harness,
            self.model,
            self.selected_payers,
            self.usable,
            self.connect_required,
            self.ready,
            self.notice
        )
    }
}

#[cfg(all(test, feature = "release-gate"))]
impl Pickers {
    pub(crate) fn gate_cloud(&self, cx: &App) -> GateCloud {
        use zuse_protocol::cloud_launch::OfferPayer;
        let selection = self.selection(cx);
        let offers = self.cloud_offers();
        let payer = |offer: &zuse_protocol::cloud_launch::Offer| {
            let payer = match &offer.payer {
                OfferPayer::Connection { owner, .. } => format!("connection ({owner:?})"),
                OfferPayer::Credits => "credits".to_owned(),
                OfferPayer::ConnectRequired => "connect required".to_owned(),
            };
            (String::from(offer.agent), payer)
        };
        GateCloud {
            loaded: self.cloud.loaded && self.cloud.task.is_none() && !self.cloud.context.is_null(),
            error: self.cloud.error.clone(),
            model_error: self.cloud.model_error.clone(),
            projects: self
                .cloud
                .rows
                .iter()
                .filter(|row| availability::launchable(row))
                .cloned()
                .collect(),
            models: self
                .cloud
                .catalog
                .iter()
                .flat_map(|catalog| catalog.providers.iter())
                .flat_map(|provider| {
                    provider
                        .models
                        .iter()
                        .map(move |model| format!("{}/{}", String::from(provider.id), model.id))
                })
                .collect(),
            chip: selection.label(),
            harness: selection.harness,
            model: selection.model_id.map(str::to_owned),
            usable: offers.usable().map(payer).collect(),
            selected_payers: selection
                .model_id
                .map(|model| {
                    offers
                        .usable()
                        .filter(|offer| offer.resolve(model).is_some())
                        .map(payer)
                        .collect()
                })
                .unwrap_or_default(),
            connect_required: offers
                .offers
                .iter()
                .filter(|offer| matches!(offer.payer, OfferPayer::ConnectRequired))
                .map(|offer| String::from(offer.agent))
                .collect(),
            ready: self.cloud_model_ready(cx),
            notice: self.cloud_model_notice(cx).map(|(text, _)| text),
        }
    }

    /// The composer's model chip as shown: its label and the model behind it.
    pub(crate) fn gate_chip(&self, cx: &App) -> (Option<String>, Option<String>) {
        let selection = self.selection(cx);
        (selection.label(), selection.model_id.map(str::to_owned))
    }

    /// What the model picker offers: its rows, and the credits copy a row's
    /// card can switch to, as `(model id, selected)`.
    pub(crate) fn gate_model_rows(&self, cx: &App) -> Vec<(String, bool)> {
        let selected = self.selection(cx).model_id.map(str::to_owned);
        self.model_rows(cx)
            .iter()
            .filter(|row| !row.selected_only)
            .flat_map(|row| {
                let credits = self.pay_with(row, cx).map(|pay| pay.credits.model.id);
                [
                    Some(row.model.id.clone()),
                    credits.filter(|id| *id != row.model.id),
                ]
            })
            .flatten()
            .map(|id| {
                let selected = selected.as_ref() == Some(&id);
                (id, selected)
            })
            .collect()
    }

    /// Click the model row `model_id`, as a person does in the picker, or
    /// switch its model to credits in the card.
    pub(crate) fn gate_pick_model(
        &mut self,
        model_id: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let rows = self.model_rows(cx);
        let credits = rows
            .iter()
            .filter_map(|row| self.pay_with(row, cx))
            .find(|pay| pay.credits.model.id == model_id);
        if let Some(pay) = credits {
            self.pay_with_credits(&pay.credits, cx);
            self.close(cx);
            return Ok(());
        }
        let row = rows
            .iter()
            .find(|row| row.model.id == model_id && !row.selected_only)
            .cloned()
            .ok_or_else(|| format!("the model picker does not list {model_id}"))?;
        if self.pick_model_row(&row, cx) {
            Ok(())
        } else {
            Err(format!(
                "the model picker refused {model_id} (agent locked)"
            ))
        }
    }

    /// Load the Cloud destinations, as opening the Run on picker does.
    pub(crate) fn gate_load_cloud(&mut self, cx: &mut Context<Self>) {
        self.ensure_cloud(cx);
    }

    /// Run on → Cloud, then the repository `project_id` when Cloud asks
    /// which one: the clicks a person makes in the Run on picker.
    pub(crate) fn gate_run_on_cloud(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match self.cloud_offer(cx) {
            CloudOffer::Repository(row) if row["projectId"] == project_id => {
                self.select_cloud(row, cx);
            }
            CloudOffer::Repository(_) | CloudOffer::ChooseRepository => {
                let row = self
                    .cloud
                    .rows
                    .iter()
                    .find(|row| availability::launchable(row) && row["projectId"] == project_id)
                    .cloned()
                    .ok_or_else(|| format!("Run on → Cloud does not list {project_id}"))?;
                self.cloud.choose_repository = false;
                self.select_cloud(row, cx);
            }
            CloudOffer::Connect(repository) => {
                return Err(format!("Run on → Cloud asks to connect {repository} first"));
            }
            CloudOffer::Unavailable(why) => {
                return Err(format!("Run on → Cloud is unavailable: {why}"));
            }
            CloudOffer::Loading => return Err("Run on → Cloud is still loading".into()),
            CloudOffer::Unreachable => {
                return Err("Run on → Cloud couldn't reach Zuse Cloud".into());
            }
            CloudOffer::Hidden => return Err("Run on does not offer Cloud".into()),
        }
        let picked = self
            .state
            .read(cx)
            .cloud_project
            .as_ref()
            .map(|p| p["projectId"].clone());
        if picked.as_ref().and_then(Value::as_str) != Some(project_id) {
            return Err(format!(
                "Run on → Cloud did not take (cloud error: {:?})",
                self.cloud.error
            ));
        }
        Ok(())
    }
}

/// Why a cloud Intern's create request can't be built yet.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CloudInternRequestError {
    /// The Cloud offers it launches on are still being read.
    Loading,
    /// Something the member must change, said as such.
    Refused(String),
}

impl Pickers {
    /// The state whose Cloud plan these offers belong to: this computer's,
    /// whose engine is the controller every Cloud read goes through
    /// ([`crate::computers::local_engine`]). The account itself is the same
    /// in every state (`state::cloud_account`), but only this computer's
    /// state reads the plan. Never the computer the picker is shown on: in
    /// 0.28.0 a picker on a cloud Intern's computer read no account and no
    /// plan, so every Cloud Create was refused as "nothing connected".
    pub(super) fn cloud_account<'a>(&self, cx: &'a App) -> &'a AppState {
        match crate::computers::this_computer_state(cx) {
            Some(state) => state.read(cx),
            None => self.state.read(cx),
        }
    }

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
    /// The Cloud context of the open chat, as read.
    #[cfg(test)]
    pub(crate) fn seed_cloud_context_for_test(&mut self, context: Value) {
        self.cloud.owner = context["accountId"].as_str().map(str::to_owned);
        self.cloud.organization = context["organizationId"].as_str().map(str::to_owned);
        self.cloud.task = None;
        self.cloud.loaded = true;
        self.cloud.context = context;
    }
    /// The offers of the workspace a new launch would run in, as read.
    #[cfg(test)]
    pub(crate) fn seed_cloud_offers_for_test(&mut self, offers: Value) {
        self.cloud.task = None;
        self.cloud.loaded = true;
        self.cloud.context = json!({
            "taskWorkspaceId": "w", "taskOffers": {"offers": offers},
            "commandAdmissionVersion": 2,
            "computerCapabilities": {"providers": [{
                "id": "boxd", "configured": true, "managedBaseReady": true,
                "commandAdmissionVersion": 2, "preservesDisk": true, "preservesMemory": true,
                "supportsSnapshots": true, "supportsDocker": false,
                "sizes": [{"id": "default", "label": "Standard", "vcpus": 2,
                    "memoryMib": 2048, "diskGib": 8}],
                "unavailableReason": null,
            }]},
            "providerAgentCatalogs": {"boxd": {"providers": [{
                "id": "codex", "name": "Codex", "defaultModel": "gpt-6.1-sol",
                "models": [{"id": "gpt-6.1-sol", "label": "GPT-6.1 Sol"}],
            }]}},
        });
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
        let account = self.cloud_account(cx);
        let expected = account
            .cloud_organization_id()
            .map(|id| format!("organization:{id}"))
            .or_else(|| account.cloud_user_id().map(str::to_owned));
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
            self.load_cloud_catalog(&provider, cx);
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
        connection_id: Option<String>,
        managed_models: std::collections::HashSet<String>,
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
            self.cloud.forget_failure();
            self.cloud.catalog = None;
            self.cloud.models.clear();
            self.cloud.harnesses = Loadable::Idle;
            self.catalog_rev += 1;
            let settings = CloudSettings::of(&target, cx);
            self.cloud.task_binding = Some(TaskBinding {
                target,
                provider,
                connection_id,
                managed_models,
                settings,
                shown: None,
            });
        } else if let Some(binding) = self.cloud.task_binding.as_mut() {
            if connection_id.is_some() {
                binding.connection_id = connection_id;
            }
            if binding.managed_models != managed_models {
                binding.managed_models = managed_models;
                let provider = binding.provider.clone();
                if !self.cloud.context.is_null() {
                    self.load_cloud_catalog(&provider, cx);
                }
            }
        }
        if let (Some(seed), Some(binding)) = (seed, &self.cloud.task_binding) {
            binding.settings.seed(seed);
        }
        self.cloud_settings_changed(cx);
    }
    /// The conversation's record was read again.
    pub(crate) fn observe_cloud_settings(
        &mut self,
        observed: Option<crate::cloud_settings::Observed>,
        created_with: Option<ChatConfig>,
        cx: &mut Context<Self>,
    ) {
        let Some(binding) = &self.cloud.task_binding else {
            let account = observed.and_then(|observed| {
                let options = observed.config?.model_options;
                zuse_protocol::cloud_account(&options).map(str::to_owned)
            });
            let chat = self.state.read(cx).selected_chat.clone();
            let account = chat.zip(account);
            if self.cloud.intern_account != account {
                self.cloud.intern_account = account;
                self.catalog_rev += 1;
                cx.notify();
            }
            return;
        };
        if let Some(observed) = observed {
            binding.settings.observe(observed);
        }
        if let Some(config) = created_with {
            binding.settings.seed(config);
        }
        self.cloud_settings_changed(cx);
    }
    /// A message named `named` and the conversation kept its own settings,
    /// `kept`: the picker shows those again, except for what was picked here
    /// since.
    pub(crate) fn cloud_settings_kept(
        &mut self,
        named: &ChatConfig,
        kept: Option<&ChatConfig>,
        cx: &mut Context<Self>,
    ) {
        if let Some(binding) = &self.cloud.task_binding {
            binding.settings.drop_named(named);
            self.cloud_settings_changed(cx);
            return;
        }
        // An Intern's choices are its chat's row on its computer.
        self.state.update(cx, |state, cx| {
            let shown = state
                .selected_chat_row()
                .and_then(|chat| chat.config.clone());
            let (Some(shown), Some(kept)) = (shown, kept) else {
                return;
            };
            let back = crate::cloud_settings::without(named, shown.clone(), kept);
            if back != shown {
                let patch = zuse_protocol::ChatConfigPatch::between(Some(&shown), back);
                state.stage_chat_configuration(patch, shown, cx);
            }
        });
    }
    fn cloud_settings_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(binding) = &mut self.cloud.task_binding {
            binding.shown = binding.settings.current();
        }
        self.catalog_rev += 1;
        cx.notify();
    }
    pub(crate) fn clear_cloud_task_binding(&mut self, cx: &mut Context<Self>) {
        self.cloud.task_binding = None;
        self.cloud.task = None;
        self.cloud.context = Value::Null;
        self.cloud.forget_failure();
        self.cloud.models.clear();
        self.cloud.catalog = None;
        self.cloud.harnesses = Loadable::Idle;
        self.cloud.model_waiting = false;
        self.cloud.loaded = false;
        cx.notify();
    }
    #[cfg(test)]
    pub(crate) fn change_cloud_task_model_for_test(&mut self, model: &str, cx: &mut Context<Self>) {
        let mut choice = self.cloud_settings().unwrap();
        choice.model = Some(model.into());
        self.pick_cloud_task_choice(choice, cx);
    }
    /// The bound cloud conversation's settings in effect.
    pub(super) fn cloud_settings(&self) -> Option<ChatConfig> {
        self.cloud.task_binding.as_ref()?.settings.current()
    }
    /// The user's own picks the conversation doesn't have yet.
    pub(super) fn unsent_cloud_task_choice(&self) -> Option<crate::cloud_settings::UnsavedPick> {
        self.cloud.task_binding.as_ref()?.settings.unsaved()
    }
    pub(crate) fn cloud_task_choice(&self) -> Option<ResolvedRunConfig> {
        let choice = self.cloud_settings()?;
        Some(ResolvedRunConfig::from_cloud_choice(
            &choice,
            self.cloud.catalog.as_ref(),
        ))
    }
    /// Resolve the explicit `Payer` for the currently selected cloud model from
    /// the loaded `Offers` (returns `None` when offers aren't published yet).
    pub(crate) fn cloud_task_payer(&self) -> Option<zuse_protocol::cloud_launch::Payer> {
        use zuse_protocol::cloud_launch::{Billing, OfferPayer, Payer};
        let choice = self.cloud_settings()?;
        let model = choice.model.as_deref()?;
        if matches!(Billing::of(choice.harness, model), Some(Billing::Credits)) {
            return Some(Payer::Credits);
        }
        let target_agent = Billing::of(choice.harness, model)
            .and_then(Billing::agent)
            .unwrap_or(choice.harness);
        let preferred_conn = self.bound_cloud_account(target_agent);
        self.cloud
            .offers
            .offers
            .iter()
            .filter(|offer| offer.agent == target_agent && offer.resolve(model).is_some())
            .find_map(|offer| match &offer.payer {
                OfferPayer::Connection { connection_id, .. }
                    if preferred_conn.is_none()
                        || preferred_conn.as_deref() == Some(connection_id.as_str()) =>
                {
                    Some(Payer::Connection {
                        connection_id: connection_id.clone(),
                    })
                }
                _ => None,
            })
    }
    /// Change a bound cloud task's access mode; its next message carries it.
    pub(crate) fn set_cloud_task_sandbox(
        &mut self,
        level: SandboxLevel,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut choice) = self.cloud_settings() else {
            return false;
        };
        choice.sandbox = level;
        self.pick_cloud_task_choice(choice, cx);
        true
    }
    /// The user's own pick in a bound cloud conversation: it shows at once,
    /// its next message carries it, and reopening the conversation keeps it.
    pub(super) fn pick_cloud_task_choice(&mut self, choice: ChatConfig, cx: &mut Context<Self>) {
        let Some(binding) = &self.cloud.task_binding else {
            return;
        };
        binding.settings.pick(choice);
        self.cloud_settings_changed(cx);
    }

    /// Picks a saved draft kept, back in the conversation it belongs to.
    pub(super) fn restore_cloud_task_choice(
        &mut self,
        picked: crate::cloud_settings::UnsavedPick,
        cx: &mut Context<Self>,
    ) {
        let Some(binding) = &self.cloud.task_binding else {
            return;
        };
        binding.settings.restore(picked);
        self.cloud_settings_changed(cx);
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
        let was_cloud = self
            .state
            .update(cx, |state, _| state.cloud_project.take().is_some());
        self.config.revalidate_local_model |= was_cloud;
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
        let state = self.cloud_account(cx);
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
        let provider = row["providerId"].as_str().unwrap_or("").to_owned();
        if self.cloud.context["providerAgentCatalogs"].is_object()
            || self.cloud.context["providerOffers"].is_object()
        {
            self.cloud.catalog = None;
            self.cloud.models.clear();
            self.cloud.harnesses = Loadable::Idle;
            self.load_cloud_catalog(&provider, cx);
        }
        self.cloud
            .local_checkout
            .get_or_insert_with(|| (self.config.branch.clone(), self.config.checkout));
        self.config.branch = None;
        self.catalog_rev += 1;
        self.state.update(cx, |state, cx| {
            state.missing_repository = None;
            state.cloud_project = Some(row);
            cx.notify();
        });
        self.close(cx);
        true
    }
    pub(super) fn ensure_cloud(&mut self, cx: &mut Context<Self>) {
        // Local-only builds never load cloud destinations, so the device and
        // project pickers list only this computer's projects.
        if !crate::cloud_beta() || !zuse_viewport::cloud_gate::enabled() {
            return;
        }
        let on_cloud_computer = self.on_cloud_computer(cx);
        let state = self.cloud_account(cx);
        // New cloud destinations are for Cloud subscribers. An open cloud
        // chat keeps its own binding, and a computer already in Cloud lists
        // what it may run. Losing the subscription clears the loaded
        // destinations (the owner below becomes `None`).
        let offered = self.cloud.task_binding.is_some()
            || on_cloud_computer
            || state.cloud_access().offers_cloud();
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
            .map(|binding| binding.target.controller.engine())
            .or_else(|| crate::computers::local_engine(cx));
        if self.cloud.owner != owner || self.cloud.organization != organization {
            self.cloud.frozen = false;
            self.cloud.sizes_expanded = false;
            self.cloud.owner = owner.clone();
            self.cloud.organization = organization.clone();
            self.cloud.context = Value::Null;
            self.cloud.loaded = false;
            self.cloud.rows.clear();
            self.cloud.task = None;
            self.cloud.forget_failure();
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
        // Nothing can be read: a computer in Cloud says so, with Retry,
        // instead of "Checking available agents…" forever.
        let unreadable = match (&owner, &engine) {
            (None, _) => Some("Sign in to Cloud to list this computer's models. Retry."),
            (_, None) => Some("Cloud models are unavailable. Retry."),
            _ => None,
        };
        if let Some(message) = unreadable {
            if on_cloud_computer && !matches!(self.cloud.harnesses, Loadable::Error(_)) {
                self.cloud.model_error = Some(message.to_owned());
                self.cloud.harnesses = Loadable::Error(message.to_owned());
                self.catalog_rev += 1;
            }
            return;
        }
        let (Some(owner), Some(engine)) = (owner, engine) else {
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
        if self.cloud.context.is_null()
            && let Some(value) = cached
        {
            self.apply_cloud_context(value, &owner, cx);
        }
        let request_owner = owner.clone();
        let request_organization = organization.clone();
        let task_workspace = self
            .cloud
            .task_binding
            .as_ref()
            .map(|b| b.target.workspace.clone())
            .or_else(|| {
                on_cloud_computer
                    .then(|| {
                        self.state
                            .read(cx)
                            .engine()
                            .and_then(|engine| engine.cloud_target())
                            .map(|target| target.workspace)
                    })
                    .flatten()
            });
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(methods::CLOUD_CONTEXT, json!({"expectedAccountId":request_owner,"expectedOrganizationId":request_organization,"workspaceId":task_workspace}))
                .await
        });
        self.cloud.task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let account = this.cloud_account(cx);
                let current=this.cloud.task_binding.as_ref().map(|binding|(Some(binding.target.subject.as_str()),binding.target.organization.as_deref()))
                    .unwrap_or_else(||(account.cloud_user_id(),account.cloud_organization_id()));
                if current!=(Some(owner.as_str()),organization.as_deref())||this.cloud.owner.as_deref()!=Some(owner.as_str()){return;}
                this.cloud.task = None;
                match result {
                    Ok(Ok(value))
                        if value["accountId"].as_str() == Some(owner.as_str()) && value["organizationId"].as_str()==organization.as_deref() =>
                    {
                        cx.default_global::<CloudContextCache>()
                            .0
                            .insert((owner.clone(), organization.clone()), value.clone());
                        this.cloud.forget_failure();
                        this.apply_cloud_context(value, &owner, cx);
                    }
                    result => {
                        let error = match result {
                            Ok(Err(error)) => error,
                            _ => {
                                zuse_rpc::RpcError::Failed("Could not load Cloud destinations. Open the picker again to retry.".into())
                            }
                        };
                        tracing::warn!(%error, "cloud context read failed");
                        this.schedule_cloud_retry(cx);
                        this.receive_cloud_model_error(error, cx);
                    }
                }
                cx.notify();
            });
        }));
    }
    /// A failed context read reads again with backoff until one succeeds or
    /// the backoff is spent; opening the picker or Retry reads at once.
    fn schedule_cloud_retry(&mut self, cx: &mut Context<Self>) {
        let failure = reach::Failure::after(self.cloud.failure.as_ref(), std::time::Instant::now());
        let retry_at = failure.retry_at;
        self.cloud.failure = Some(failure);
        self.cloud.retry = retry_at.map(|at| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(at.saturating_duration_since(std::time::Instant::now()))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.cloud.retry = None;
                    if this.cloud.failure.is_some() {
                        this.cloud.refresh();
                        this.ensure_cloud(cx);
                        cx.notify();
                    }
                });
            })
        });
    }
    /// Read the Cloud context again now (the Unreachable row's Retry).
    pub(super) fn retry_cloud_context(&mut self, cx: &mut Context<Self>) {
        self.cloud.retry = None;
        self.cloud.refresh();
        self.ensure_cloud(cx);
        cx.notify();
    }
    /// List `provider`'s models from the loaded context, the same way every
    /// time: from the server's offers when it publishes them (credits
    /// included), else its older per-provider catalogue.
    pub(super) fn load_cloud_catalog(&mut self, provider: &str, cx: &mut Context<Self>) {
        let context = self.cloud.context.clone();
        let catalog = self.cloud_context_catalog(&context, provider, cx);
        self.receive_cloud_models(catalog, cx);
    }
    /// Prefer this chat's task catalog, then its cached copy, then the provider.
    pub(super) fn cloud_context_catalog(
        &self,
        value: &Value,
        provider: &str,
        cx: &mut App,
    ) -> Value {
        // Servers that publish offers: the picker lists exactly what they
        // offer, the same for new and existing chats.
        if let Some(catalog) = launch::picker_catalog(&launch::offers_in(
            value,
            Some(provider).filter(|p| !p.is_empty()),
            self.cloud.task_binding.as_ref(),
        )) {
            return json!(catalog);
        }
        if let Some(binding) = &self.cloud.task_binding {
            let key = binding.catalog_key();
            if value["taskLegacyCatalog"] != true
                && value["taskWorkspaceId"] == binding.target.workspace
                && usable_catalog(&value["taskAgentCatalog"])
            {
                let catalog = value["taskAgentCatalog"].clone();
                cx.default_global::<TaskCatalogCache>()
                    .0
                    .insert(key, catalog.clone());
                return catalog;
            }
            if let Some(catalog) = cx.default_global::<TaskCatalogCache>().0.get(&key) {
                return catalog.clone();
            }
        }
        let provider_catalog = &value["providerAgentCatalogs"][provider];
        let catalog = if usable_catalog(provider_catalog) {
            provider_catalog.clone()
        } else if !value["providerAgentCatalogs"].is_object() {
            value["agentCatalog"].clone()
        } else {
            Value::Null
        };
        if usable_catalog(&catalog)
            && let Some(binding) = &self.cloud.task_binding
        {
            cx.default_global::<TaskCatalogCache>()
                .0
                .insert(binding.catalog_key(), catalog.clone());
        }
        catalog
    }

    fn apply_cloud_context(&mut self, value: Value, owner: &str, cx: &mut Context<Self>) {
        let previous_provider = providers::select(&self.cloud.context).ok();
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
        let catalog = self.cloud_context_catalog(&value, &provider, cx);
        if self.cloud.task_binding.is_none()
            && previous_provider.is_some_and(|previous| previous != provider)
        {
            self.cloud.catalog = None;
            self.cloud.models.clear();
            self.cloud.harnesses = Loadable::Idle;
        }
        self.receive_cloud_models(catalog, cx);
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
    /// The new computer a chat of `space` moves to on Hand off → Cloud, as
    /// `MoveChatToCloud` takes it: the space's cloud project, the chat's
    /// agent and model when the cloud runs them (else the cloud's first
    /// connected agent), the plan size. `Err` says why the move can't start.
    pub(crate) fn cloud_handoff_request(
        &mut self,
        space: Option<&zuse_protocol::Space>,
        config: Option<&ChatConfig>,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        self.ensure_cloud(cx);
        if !crate::cloud_beta() || !zuse_viewport::cloud_gate::enabled() {
            return Err("Cloud isn't available in this build.".into());
        }
        if self.cloud.owner.is_none() {
            return Err("Sign in to Cloud to hand off this chat.".into());
        }
        if self.cloud.rows.is_empty() && self.cloud.task.is_some() {
            return Err("Loading your cloud repositories…".into());
        }
        let wanted = space
            .and_then(|space| {
                [
                    space.remote_repository.as_deref(),
                    space.repository_id.as_deref(),
                ]
                .into_iter()
                .flatten()
                .find_map(zuse_protocol::presentation::repository_key)
            })
            .ok_or_else(|| "This project has no GitHub remote for Cloud.".to_owned())?;
        let project = self
            .cloud
            .rows
            .iter()
            .find(|row| {
                row["canCreate"] != false
                    && row["repositoryIdentity"]
                        .as_str()
                        .and_then(zuse_protocol::presentation::repository_key)
                        .as_ref()
                        == Some(&wanted)
            })
            .cloned()
            .ok_or_else(|| "Add this repository to Cloud to hand off this chat.".to_owned())?;
        let preference = config
            .map(|config| {
                launch::preference(
                    config.harness,
                    config.model.as_deref(),
                    config.reasoning,
                    Some(config.model_options.clone()),
                    None,
                )
            })
            .unwrap_or_default();
        let choice =
            self.cloud_launch_choice(&preference, zuse_protocol::cloud_launch::Purpose::Handoff)?;
        let mode = config.map(|config| config.sandbox);
        self.cloud_request_for_project(project, &choice, mode, cx)
    }

    /// Reload the offers a new cloud Intern launches from. The New Intern
    /// page keeps its draft while the member connects an agent elsewhere
    /// (Settings), so offers loaded earlier may still list it unconnected.
    pub(crate) fn prepare_cloud_intern(&mut self, cx: &mut Context<Self>) {
        if self.cloud.task.is_none() {
            self.cloud.refresh();
        }
        self.ensure_cloud(cx);
    }

    /// The create request of a cloud Intern on `project`. Its coordinator
    /// runs on `default` (the model the form shows) or the request is
    /// refused; with none named, on what the offers pick.
    ///
    /// `project` is the one the New Intern form chose, from the account's
    /// project catalog; this picker only adds what it launches on (agent,
    /// provider, size). While those offers are still being read the answer
    /// is [`CloudInternRequestError::Loading`]: Create waits for them rather
    /// than refusing a project the form lists.
    pub(crate) fn cloud_intern_request(
        &mut self,
        project: &Value,
        default: Option<&zuse_protocol::interns::InternModel>,
        cx: &mut Context<Self>,
    ) -> Result<Value, CloudInternRequestError> {
        self.ensure_cloud(cx);
        if project["projectId"].as_str().is_none_or(str::is_empty) || project["canCreate"] == false
        {
            return Err(CloudInternRequestError::Refused(
                "Choose an available Cloud project".into(),
            ));
        }
        // The offers' own copy of the project (its provider spelled as
        // they launch it) when they list it; else the form's.
        let project = self
            .cloud
            .rows
            .iter()
            .find(|row| row["projectId"] == project["projectId"])
            .cloned()
            .unwrap_or_else(|| project.clone());
        let request = self
            .cloud_intern_choice(default)
            .and_then(|choice| self.cloud_request_for_project(project, &choice, None, cx));
        match request {
            Err(_) if self.cloud_offers_loading() => Err(CloudInternRequestError::Loading),
            // The read failed: offers that were never read are not
            // "nothing connected". Say why; the next try reads them again.
            Err(_) if self.cloud.context.is_null() => {
                self.cloud.refresh();
                Err(CloudInternRequestError::Refused(
                    self.cloud
                        .error
                        .clone()
                        .unwrap_or_else(|| "Could not load Cloud destinations. Try again.".into()),
                ))
            }
            request => request.map_err(CloudInternRequestError::Refused),
        }
    }

    /// Whether the Cloud offers are not read yet: being read (see
    /// `ensure_cloud`), or waiting for the account they are read for.
    pub(crate) fn cloud_offers_loading(&self) -> bool {
        cloud_offers_pending(
            self.cloud.task.is_some(),
            self.cloud.loaded,
            &self.cloud.context,
        )
    }

    /// Why a new cloud Intern cannot run on `default`, once the offers that
    /// say so are read.
    pub(crate) fn cloud_intern_refusal(
        &self,
        default: Option<&zuse_protocol::interns::InternModel>,
    ) -> Option<String> {
        if self.cloud_offers_loading() || self.cloud.context.is_null() {
            return None;
        }
        self.cloud_intern_choice(default).err()
    }

    /// The Launch choice a new cloud Intern's coordinator runs on: the one
    /// the New Intern form shows and Create asks for.
    pub(crate) fn cloud_intern_choice(
        &self,
        default: Option<&zuse_protocol::interns::InternModel>,
    ) -> Result<zuse_protocol::cloud_launch::LaunchChoice, String> {
        let preference = default
            .and_then(|model| {
                let harness = HarnessId::try_from(model.harness.clone()).ok()?;
                Some(self.cloud_preference(
                    harness,
                    model.model.as_deref(),
                    None,
                    model.model_options.clone(),
                ))
            })
            .unwrap_or_default();
        self.cloud_new_launch_choice(&preference, zuse_protocol::cloud_launch::Purpose::Intern)
    }

    fn cloud_request_for_project(
        &self,
        project: Value,
        choice: &zuse_protocol::cloud_launch::LaunchChoice,
        sandbox: Option<SandboxLevel>,
        cx: &App,
    ) -> Result<Value, String> {
        let provider = providers::select(&self.cloud.context).unwrap_or_else(|_| {
            project["providerId"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        });
        if !self.cloud_v2_available(&provider) {
            return Err("Cloud can't start this on that provider yet.".into());
        }
        let size = self.cloud_launch_size(&provider, cx)?;
        let runtime_mode = match sandbox {
            Some(SandboxLevel::Auto) => "auto",
            Some(SandboxLevel::DangerFullAccess) => "full-access",
            _ => "approval-required",
        };
        let mut request = json!({
            "runtimeMode": runtime_mode,
            "projectId": project["projectId"],
            "providerId": provider,
            "sizeId": size,
            "baseRef": project["defaultBranch"].as_str().unwrap_or("main"),
            "idempotencyKey": "",
            "initialMessageDelivery": "server-admitted-v2",
        });
        request
            .as_object_mut()
            .expect("object")
            .extend(launch::launch_fields(choice));
        Ok(request)
    }
    fn cloud_credential_harness(&self, harness: HarnessId) -> HarnessId {
        let model = match self.bound_choice() {
            Some(choice) => choice.model.as_deref(),
            None => self.config.model.as_deref(),
        };
        accounts::paying_agent(harness, model)
    }
    pub(crate) fn cloud_connection_for(&self, agent: HarnessId) -> Option<String> {
        self.cloud_connection_of(self.cloud_credential_harness(agent))
    }
    /// The connection `agent` (the agent whose credential pays) runs on.
    pub(crate) fn cloud_connection_of(&self, agent: HarnessId) -> Option<String> {
        self.cloud.connection_choices.borrow_mut().resolve(
            &self.cloud.context,
            self.cloud.owner.as_deref()?,
            self.cloud.organization.as_deref(),
            agent,
        )
    }
    /// The connections a cloud chat for `harness` can run on, a new one or
    /// an open one.
    pub(super) fn cloud_connection_choices(&self, harness: HarnessId) -> Vec<ConnectionChoice> {
        let harness = self.cloud_credential_harness(harness);
        let Some(owner) = self.cloud.owner.as_deref() else {
            return vec![];
        };
        ConnectionChoices::choices(
            &self.cloud.context,
            owner,
            self.cloud.organization.as_deref(),
            harness,
        )
    }
    /// Run new cloud drafts for `harness` on connection `id`.
    pub(super) fn choose_cloud_connection(&self, harness: HarnessId, id: &str) -> bool {
        let harness = self.cloud_credential_harness(harness);
        let Some(owner) = self.cloud.owner.as_deref() else {
            return false;
        };
        self.cloud.connection_choices.borrow_mut().choose(
            &self.cloud.context,
            owner,
            self.cloud.organization.as_deref(),
            harness,
            id,
        )
    }
    /// Whether connection `id` is `agent`'s, as far as the context says.
    fn account_is_for(&self, id: &str, agent: HarnessId) -> bool {
        let rows = self.cloud.context["agentConnections"].as_array();
        rows.into_iter()
            .flatten()
            .find(|row| row["connectionId"] == id)
            .is_none_or(|row| row["agent"] == connections::agent_name(agent).as_str())
    }
    /// The account a bound chat runs `agent` on: the one picked or in use,
    /// else the one its computer started with.
    fn bound_cloud_account(&self, agent: HarnessId) -> Option<String> {
        let binding = self.cloud.task_binding.as_ref()?;
        let options = binding.shown.as_ref().map(|choice| &choice.model_options);
        options
            .and_then(zuse_protocol::cloud_account)
            .or(binding.connection_id.as_deref())
            .filter(|id| self.account_is_for(id, agent))
            .map(str::to_owned)
    }
    /// The account `options` (a saved choice's) name for `agent`, if any.
    fn saved_cloud_account(
        &self,
        options: Option<&serde_json::Map<String, Value>>,
        agent: HarnessId,
    ) -> Option<String> {
        options
            .and_then(zuse_protocol::cloud_account)
            .filter(|id| self.account_is_for(id, agent))
            .map(str::to_owned)
    }
    /// The connection a cloud row runs on: the row's own (`connection`), the
    /// saved choice's or open chat's, else what a new chat for `harness`
    /// would take.
    pub(super) fn cloud_connection_in_use(
        &self,
        harness: HarnessId,
        connection: Option<&str>,
        cx: &App,
    ) -> Option<String> {
        if let Some(connection) = connection {
            return Some(connection.to_owned());
        }
        let agent = self.cloud_credential_harness(harness);
        let own = if let Some(saved) = &self.automation {
            self.saved_cloud_account(Some(&saved.choice.model_options), agent)
        } else if self.cloud.task_binding.is_some() {
            self.bound_cloud_account(agent)
        } else if self.on_cloud_computer(cx) {
            self.intern_cloud_account(agent, cx)
        } else {
            None
        };
        own.or_else(|| self.cloud_connection_for(harness))
    }
    /// The account an Intern's chat runs `agent` on: the one picked in it,
    /// else the one the server says it uses.
    fn intern_cloud_account(&self, agent: HarnessId, cx: &App) -> Option<String> {
        let chat = self.state.read(cx).selected_chat_row()?;
        let options = chat.config.as_ref().map(|config| &config.model_options);
        let seen = self.cloud.intern_account.as_ref();
        options
            .and_then(zuse_protocol::cloud_account)
            .or_else(|| {
                seen.filter(|(id, _)| *id == chat.id)
                    .map(|(_, id)| id.as_str())
            })
            .filter(|id| self.account_is_for(id, agent))
            .map(str::to_owned)
    }
    pub(super) fn cloud_model_runs_on(
        &self,
        harness: HarnessId,
        connection: Option<&str>,
        model: &str,
        cx: &App,
    ) -> Option<zuse_viewport::model_runs_on::RunsOn> {
        let harness = zuse_protocol::cloud_launch::Billing::of(harness, model)
            .and_then(zuse_protocol::cloud_launch::Billing::agent)
            .unwrap_or(harness);
        let connection_id = self.cloud_connection_in_use(harness, connection, cx)?;
        let harness = self.cloud_credential_harness(harness);
        let agent = connections::agent_name(harness);
        let connection = self.cloud.context["agentConnections"]
            .as_array()?
            .iter()
            .find(|row| {
                row["connectionId"] == connection_id
                    && row["agent"] == agent
                    && row["state"] == "connected"
            })?;
        Some(zuse_viewport::model_runs_on::cloud_connection(
            &agent,
            connection["method"].as_str(),
            connection["connectionScope"].as_str(),
            None,
        ))
    }
    pub(crate) fn cloud_launch_provider(&self, _cx: &App) -> Result<String, String> {
        if let Some(binding) = &self.cloud.task_binding {
            return Ok(binding.provider.clone());
        }
        if let Some(error) = self.cloud.load_state().launch_error() {
            return Err(error.to_owned());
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
                .and_then(|space| space.remote_repository.as_deref())
                .or_else(|| {
                    state
                        .missing_repository
                        .as_ref()
                        .map(|repo| repo.key.as_str())
                }),
            &self.cloud.rows,
        )
    }
    fn open_cloud_setup(&mut self, cx: &mut Context<Self>) {
        let target = {
            let state = self.cloud_account(cx);
            crate::computers::local_controller(cx)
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
            let state = self.cloud_account(cx);
            let Some(engine) = crate::computers::local_engine(cx) else {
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
        let origin = self.state.read(cx).current_canvas_target();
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
        origin: crate::state::CanvasTarget,
        scope: String,
        result: Result<Option<Value>, String>,
        cx: &mut Context<Self>,
    ) {
        self.cloud.connecting = false;
        let current = self.state.read(cx).current_canvas_target() == origin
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
        let reach = self.cloud.load_state().reach(
            self.cloud.task_binding.is_some(),
            ready.as_ref().map(|_| ()).map_err(String::as_str),
        );
        availability::offer(&availability::Facts {
            offers_cloud: self.cloud.task_binding.is_some()
                || self.cloud_account(cx).cloud_access().offers_cloud(),
            selected: state.cloud_project.as_ref(),
            local_repository: state
                .selected_space_row()
                .and_then(|space| space.remote_repository.as_deref())
                .or_else(|| {
                    state
                        .missing_repository
                        .as_ref()
                        .map(|repo| repo.key.as_str())
                }),
            rows: &self.cloud.rows,
            reach,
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
            CloudOffer::Unreachable => self.retry_cloud_context(cx),
            CloudOffer::Unavailable(_) | CloudOffer::Hidden | CloudOffer::Loading => {}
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
    pub(super) fn cloud_rows(
        &mut self,
        computer_count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
        let active = self.active == computer_count;
        let choices = (matches!(offer, CloudOffer::ChooseRepository)
            && self.cloud.choose_repository)
            .then(|| self.cloud_repository_choices(cx));
        let connecting = self.cloud.connecting;
        let needs_setup = self.cloud_account(cx).cloud_access().offers_cloud()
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
                                        "cloud",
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
                                    .child(SensitiveText::new(reason)),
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
                                "cloud",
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
                            "cloud",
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
                                "cloud",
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
                                .child(SensitiveText::new(reason)),
                        )
                },
            )
            // No answer from Zuse Cloud yet: a short state, never "not set
            // up"; an unreachable Cloud retries on click.
            .when_some(
                reach::pending_row(&self.cloud.load_state())
                    .filter(|_| matches!(offer, CloudOffer::Loading | CloudOffer::Unreachable)),
                |view, row| {
                    view.child(zuse_viewport::creation_style::separator())
                        .child(
                            zuse_viewport::creation_style::option(
                                "cloud-destination",
                                "Cloud",
                                "cloud",
                                false,
                            )
                            .debug_selector(|| "cloud-unreachable".into())
                            .opacity(0.6)
                            .tooltip(crate::settings::widgets::text_tooltip(SharedString::from(
                                row.tooltip,
                            )))
                            .when(row.retry && active, |v| v.bg(theme.element_hover))
                            .child(zuse_viewport::creation_style::meta(row.meta))
                            .when(row.retry, |v| {
                                v.on_click(cx.listener(|this, _, _, cx| {
                                    this.retry_cloud_context(cx);
                                }))
                            }),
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
                            "cloud",
                            false,
                        )
                        .debug_selector(|| "connect-project-to-cloud".into())
                        .role(gpui::Role::Button)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let target = {
                                let state = this.cloud_account(cx);
                                crate::computers::local_controller(cx)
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
                        .child(SensitiveText::new(error)),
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

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[gpui::test]
    fn task_catalog_falls_back_without_losing_destinations(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        cx.update(|cx| gpui_tokio::init_from_handle(cx, runtime.handle().clone()));
        let (send, _receive) = tokio::sync::mpsc::channel(1);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| AppState::new());
        let picker = cx.new(|cx| Pickers::new(state, cx));
        let catalog = |model: &str| {
            json!({"providers":[{
                "id":"codex","name":"Codex","defaultModel":model,
                "models":[{"id":model,"label":model}]
            }]})
        };
        picker.update(cx, |picker, cx| {
            picker.bind_cloud_task(
                crate::state::CloudTarget {
                    controller: controller.into(),
                    subject: "owner".into(),
                    organization: None,
                    workspace: "computer".into(),
                    initial_session: "chat".into(),
                },
                "boxd".into(),
                None,
                Default::default(),
                None,
                cx,
            );
            let provider = catalog("provider-model");
            let mut context = json!({"accountId":"owner","projects":[{"projectId":"project"}],
                "providerAgentCatalogs":{"boxd":provider}});
            // No task catalog: provider choices and destinations both arrive.
            picker.apply_cloud_context(context.clone(), "owner", cx);
            assert_eq!(
                picker.cloud.catalog.as_ref().unwrap().providers[0].default_model,
                "provider-model"
            );
            assert_eq!(picker.cloud.rows.len(), 1);
            assert!(!picker.cloud.model_waiting);
            // A task catalog wins and survives a subsequent missing/legacy reply.
            context["taskWorkspaceId"] = json!("computer");
            context["taskAgentCatalog"] = catalog("chat-model");
            picker.apply_cloud_context(context.clone(), "owner", cx);
            picker.cloud.catalog = None;
            picker.cloud.models.clear();
            picker.cloud.harnesses = Loadable::Idle;
            context["taskAgentCatalog"] = Value::Null;
            context["taskLegacyCatalog"] = json!(true);
            picker.apply_cloud_context(context.clone(), "owner", cx);
            assert_eq!(
                picker.cloud.catalog.as_ref().unwrap().providers[0].default_model,
                "chat-model"
            );
            picker.receive_cloud_model_error(zuse_rpc::RpcError::Closed, cx);
            assert_eq!(
                picker.cloud.catalog.as_ref().unwrap().providers[0].default_model,
                "chat-model"
            );
            assert!(picker.cloud.model_error.is_none());
            // Another chat/computer/account scope cannot borrow that cache.
            let original = picker.cloud.task_binding.as_ref().unwrap().catalog_key();
            for field in ["session", "workspace", "owner", "organization", "provider"] {
                let mut key = original.clone();
                match field {
                    "session" => key.session = "other".into(),
                    "workspace" => key.workspace = "other".into(),
                    "owner" => key.owner = "other".into(),
                    "organization" => key.organization = Some("other".into()),
                    _ => key.provider = "other".into(),
                }
                assert!(!cx.default_global::<TaskCatalogCache>().0.contains_key(&key));
            }
            picker
                .cloud
                .task_binding
                .as_mut()
                .unwrap()
                .target
                .initial_session = "other".into();
            context["taskLegacyCatalog"] = json!(false);
            context["taskWorkspaceId"] = json!("different-computer");
            context["taskAgentCatalog"] = catalog("wrong-model");
            picker.apply_cloud_context(context.clone(), "owner", cx);
            assert_eq!(
                picker.cloud.catalog.as_ref().unwrap().providers[0].default_model,
                "provider-model"
            );
            // Neither source exists: terminate loading with the retryable error state.
            picker
                .cloud
                .task_binding
                .as_mut()
                .unwrap()
                .target
                .initial_session = "uncached".into();
            picker.cloud.catalog = None;
            picker.cloud.models.clear();
            context["providerAgentCatalogs"] = json!({});
            picker.apply_cloud_context(context, "owner", cx);
            assert!(matches!(picker.cloud.harnesses, Loadable::Error(_)));
            assert!(picker.cloud.model_error.as_ref().unwrap().contains("Retry"));
            picker.cloud.model_waiting = true;
            picker.receive_cloud_model_error(zuse_rpc::RpcError::Closed, cx);
            assert!(!picker.cloud.model_waiting);
            assert!(matches!(picker.cloud.harnesses, Loadable::Error(_)));
            picker.cloud.loaded = true;
            picker.retry(PickerKind::HarnessModel, cx);
            assert!(
                !picker.cloud.loaded || picker.cloud.model_read_pending(),
                "Retry must invalidate the completed context read or start a new one"
            );
        });
    }

    /// A new cloud Intern runs on the model named for it or is refused with
    /// the reason: it never starts on another offer instead. With nothing
    /// named, the offers pick.
    #[gpui::test]
    fn a_new_cloud_intern_runs_on_the_named_model_or_is_refused(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        let picker = cx.new(|cx| Pickers::new(state, cx));
        let named = |harness: &str, model: &str| zuse_protocol::interns::InternModel {
            harness: harness.into(),
            model: Some(model.into()),
            model_options: None,
        };
        picker.update(cx, |picker, _| {
            // Only Codex is connected in this workspace.
            picker.seed_cloud_offers_for_test(json!([{
                "id":"codex:c1","agent":"codex","name":"Codex",
                "payer":{"kind":"connection","connectionId":"c1","owner":"personal"},
                "models":[{"id":"gpt-6.1-sol","label":"GPT-6.1 Sol"}],
                "defaultModel":"gpt-6.1-sol"
            }]));
            let offered = named("codex", "gpt-6.1-sol");
            let choice = picker.cloud_intern_choice(Some(&offered)).unwrap();
            assert_eq!(choice.agent, HarnessId::Codex);
            assert_eq!(choice.model, "gpt-6.1-sol");
            assert_eq!(picker.cloud_intern_refusal(Some(&offered)), None);

            let unconnected = named("claude-code", "claude-opus-5");
            let refusal = picker.cloud_intern_choice(Some(&unconnected)).unwrap_err();
            assert_eq!(
                refusal,
                "Connect Claude for this workspace to run this Intern on Cloud."
            );
            assert_eq!(
                picker.cloud_intern_refusal(Some(&unconnected)),
                Some(refusal)
            );
            let unlisted = named("codex", "gpt-0");
            assert_eq!(
                picker.cloud_intern_choice(Some(&unlisted)).unwrap_err(),
                "That model isn't available here. Choose another model to run this Intern on Cloud."
            );

            assert_eq!(
                picker.cloud_intern_choice(None).unwrap().model,
                "gpt-6.1-sol"
            );
        });
    }

    #[gpui::test]
    fn connecting_a_missing_repository_respects_a_later_opt_out(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        let picker = cx.new(|cx| Pickers::new(state.clone(), cx));
        let origin = state.update(cx, |state, cx| {
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            state.select_space(None, cx);
            state.missing_repository =
                crate::state::MissingRepository::new("github.com/acme/api", None);
            state.current_canvas_target()
        });
        picker.update(cx, |picker, cx| {
            picker.pick_no_project(cx);
            picker.finish_cloud_connect(
                origin,
                "owner".into(),
                Ok(Some(
                    json!({"projectId":"api","repositoryIdentity":"github.com/acme/api"}),
                )),
                cx,
            );
            assert_eq!(picker.cloud.rows[0]["projectId"], "api");
            assert!(state.read(cx).cloud_project.is_none());
            assert!(state.read(cx).missing_repository.is_none());
        });
    }
}

/// Offers are pending while a read runs, or before any read started (the
/// account they belong to is not known yet). A finished read, even a failed
/// one, is not pending.
pub(crate) fn cloud_offers_pending(reading: bool, started: bool, context: &Value) -> bool {
    reading || (!started && context.is_null())
}

#[cfg(test)]
mod offers_pending_tests {
    use super::*;

    /// 0.28.0: offers never read (no account on the computer in front) were
    /// refused as "Connect Claude or Codex …". Unread offers are pending;
    /// only a finished read decides what is connected.
    #[test]
    fn offers_that_were_never_read_are_pending_not_nothing_connected() {
        assert!(cloud_offers_pending(false, false, &Value::Null));
        assert!(cloud_offers_pending(true, true, &Value::Null));
        assert!(cloud_offers_pending(true, true, &json!({"offers": []})));
        assert!(!cloud_offers_pending(false, true, &Value::Null));
        assert!(!cloud_offers_pending(false, true, &json!({"offers": []})));
        assert!(!cloud_offers_pending(false, false, &json!({"offers": []})));
    }
}
