//! Per-chat account choices for the desktop model picker: this computer's
//! saved accounts, or a Cloud chat's agent connections.
use super::*;
use zuse_protocol::{AgentAccount, AgentAccountsSnapshot};

pub(super) const OPTION: &str = "zuseAgentAccount";

#[derive(Default)]
pub(super) struct State {
    pub rows: Vec<AgentAccount>,
    pub selected: Option<(HarnessId, String)>,
    loaded: bool,
    /// Account labels from Settings → Accounts ("Work", "Personal").
    pub labels: HashMap<String, String>,
    task: Option<Task<()>>,
}

fn selectable(account: &AgentAccount) -> bool {
    matches!(account.harness, HarnessId::ClaudeCode | HarnessId::Codex) && account.switchable
}

/// A short name for a saved account: its display name, else the part of its
/// email before the `@`.
fn handle(account: &AgentAccount) -> String {
    account
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| {
            account
                .email
                .as_deref()
                .and_then(|email| email.split('@').next())
        })
        .filter(|name| !name.is_empty())
        .unwrap_or(&account.id)
        .to_owned()
}

/// The full identity a group heading and tooltip show for an account.
fn identity(account: &AgentAccount) -> &str {
    account
        .email
        .as_deref()
        .or(account.display_name.as_deref())
        .unwrap_or(&account.id)
}

/// The names that tell a provider's saved accounts apart: short names,
/// else full identities when two accounts share a short name.
fn names(accounts: &[AgentAccount]) -> Vec<String> {
    let short: Vec<_> = accounts.iter().map(handle).collect();
    if unique(&short) {
        return short;
    }
    accounts.iter().map(|a| identity(a).to_owned()).collect()
}

fn unique(tags: &[String]) -> bool {
    tags.iter()
        .enumerate()
        .all(|(i, tag)| !tag.is_empty() && !tags[..i].contains(tag))
}

pub(super) fn expand_rows(rows: Vec<ModelRowData>, accounts: &[AgentAccount]) -> Vec<ModelRowData> {
    let mut result = Vec::new();
    let mut start = 0;
    while start < rows.len() {
        let harness = rows[start].harness;
        let end = start
            + rows[start..]
                .iter()
                .take_while(|r| r.harness == harness)
                .count();
        let choices: Vec<_> = accounts
            .iter()
            .filter(|a| a.harness == harness)
            .cloned()
            .collect();
        if choices.is_empty() {
            result.extend_from_slice(&rows[start..end]);
        } else {
            let names = names(&choices);
            for (account, name) in choices.iter().zip(&names) {
                for row in &rows[start..end] {
                    let mut row = row.clone();
                    row.account_id = Some(account.id.clone());
                    if choices.len() > 1 {
                        row.harness_name = format!("{} · {name}", row.harness_name).into();
                    }
                    result.push(row);
                }
            }
        }
        start = end;
    }
    result
}

/// One way a provider's models run.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Way {
    /// One of the provider's saved accounts.
    Account(String),
    /// Claude Code's own login, beside CLIProxyAPI.
    Login,
    /// Claude Code through CLIProxyAPI.
    Proxy,
}

/// A way, as its rail tab names it.
#[derive(Clone, Debug)]
pub(super) struct WayChoice {
    pub way: Way,
    pub label: SharedString,
}

/// CLIProxyAPI's label key.
pub(super) const PROXY_LABEL_KEY: &str = "cliproxyapi";

/// The provider a harness's models are listed under: CLIProxyAPI runs
/// Claude Code.
pub(super) fn family(harness: HarnessId) -> HarnessId {
    if harness == HarnessId::ClaudeProxy {
        HarnessId::ClaudeCode
    } else {
        harness
    }
}

/// The agent whose accounts run `model` on `harness` in a cloud chat: the Zuse
/// agent runs the models of a connected ChatGPT or SuperGrok plan.
pub(super) fn paying_agent(harness: HarnessId, model: Option<&str>) -> HarnessId {
    match (
        harness,
        model.and_then(zuse_protocol::cloud_catalog::native_provider),
    ) {
        (HarnessId::Zuse, Some("codex")) => HarnessId::Codex,
        (HarnessId::Zuse, Some("grok")) => HarnessId::Grok,
        _ => harness,
    }
}

pub(super) fn label_key(harness: HarnessId, account: Option<&str>) -> String {
    let harness = String::from(harness);
    account.map_or_else(|| harness.clone(), |id| format!("{harness}/{id}"))
}

impl Pickers {
    pub(super) fn ensure_accounts(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.cloud_models_active(cx)
            || self.is_settings_model()
            || self.accounts.task.is_some()
            || (self.accounts.loaded && !force)
        {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        let target = self.space_target(cx);
        let generation = self.target_generation;
        self.accounts.task = Some(cx.spawn(async move |this, cx| {
            let mut params = serde_json::json!({"forceUsage": false});
            if let Some(target) = target {
                params["targetDeviceId"] = target.into();
            }
            let labels = engine
                .client()
                .call_as::<HashMap<String, String>>(methods::LIST_PICKER_LABELS, params.clone())
                .await;
            let result = engine
                .client()
                .call(methods::LIST_AGENT_ACCOUNTS, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.target_generation != generation {
                    return;
                }
                this.accounts.task = None;
                this.accounts.loaded = true;
                if let Ok(labels) = labels {
                    this.accounts.labels = labels;
                }
                if let Ok(value) = result
                    && let Ok(snapshot) = serde_json::from_value::<AgentAccountsSnapshot>(value)
                {
                    this.apply_account_rows(snapshot.accounts, cx);
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn apply_account_rows(&mut self, rows: Vec<AgentAccount>, cx: &mut Context<Self>) {
        if self.accounts.rows == rows {
            return;
        }
        let previous = self.highlighted_model(cx);
        self.accounts.rows = rows;
        // Prune any remembered account that was removed on this device so new
        // chats don't launch with a stale account id.
        let mut pruned = false;
        self.defaults.account_by_harness.retain(|harness, id| {
            let has_harness = self
                .accounts
                .rows
                .iter()
                .any(|a| a.harness == *harness && selectable(a));
            let keep = !has_harness
                || self
                    .accounts
                    .rows
                    .iter()
                    .any(|a| a.harness == *harness && selectable(a) && a.id == *id);
            if !keep {
                pruned = true;
            }
            keep
        });
        if pruned {
            self.save_defaults();
        }
        self.catalog_rev += 1;
        self.model_menu.hover.cancel();
        self.config_row = None;
        self.restore_model_highlight(previous, cx);
    }

    /// Every account the picker can run models on. Saved accounts live on
    /// this computer; a Cloud chat runs its agents on the account's cloud
    /// connections instead, so it offers those, new or open.
    pub(super) fn picker_accounts(&self, cx: &App) -> Vec<AgentAccount> {
        if self.cloud_models_active(cx) {
            return self.cloud_accounts(cx);
        }
        self.accounts
            .rows
            .iter()
            .filter(|a| selectable(a))
            .cloned()
            .collect()
    }

    /// The cloud connections of each agent, as accounts the picker lists.
    fn cloud_accounts(&self, cx: &App) -> Vec<AgentAccount> {
        [HarnessId::ClaudeCode, HarnessId::Codex, HarnessId::Grok]
            .into_iter()
            .flat_map(|harness| {
                let active = self.cloud_connection_in_use(harness, None, cx);
                self.cloud_connection_choices(harness)
                    .into_iter()
                    .filter_map(move |choice| {
                        serde_json::from_value(serde_json::json!({
                            "id": choice.id, "harness": harness, "email": null,
                            "planLabel": null, "displayName": choice.label,
                            "active": active.as_deref() == Some(choice.id.as_str()),
                            "switchable": true
                        }))
                        .ok()
                    })
            })
            .collect()
    }

    /// A provider's accounts the picker offers, when it has more than one:
    /// each gets its own rail tab and model group.
    pub(super) fn account_choices(&self, harness: HarnessId, cx: &App) -> Vec<AgentAccount> {
        let choices: Vec<_> = self
            .picker_accounts(cx)
            .into_iter()
            .filter(|a| a.harness == harness)
            .collect();
        if choices.len() > 1 { choices } else { vec![] }
    }

    /// The agent whose accounts run `model` when it is picked on `harness`.
    pub(super) fn account_agent(
        &self,
        harness: HarnessId,
        model: Option<&str>,
        cx: &App,
    ) -> HarnessId {
        if self.cloud_models_active(cx) {
            paying_agent(harness, model)
        } else {
            harness
        }
    }

    pub(super) fn row_agent(&self, row: &ModelRowData, cx: &App) -> HarnessId {
        self.account_agent(row.harness, Some(&row.model.id), cx)
    }

    /// The agent whose accounts run the selected model.
    pub(super) fn selected_agent(&self, cx: &App) -> Option<HarnessId> {
        let selection = self.selection(cx);
        Some(self.account_agent(selection.harness?, selection.model_id, cx))
    }

    /// The account's short name beside a row whose list mixes accounts
    /// (favorites, single-line lists); `None` when the provider has one.
    pub(super) fn account_tag(&self, row: &ModelRowData, cx: &App) -> Option<SharedString> {
        let id = row.account_id.as_deref()?;
        let choices = self.account_choices(self.row_agent(row, cx), cx);
        let index = choices.iter().position(|a| a.id == id)?;
        Some(self.account_names(&choices).swap_remove(index))
    }

    /// What the picker calls each of a provider's saved accounts: its label
    /// from Settings, else its short name.
    fn account_names(&self, accounts: &[AgentAccount]) -> Vec<SharedString> {
        accounts
            .iter()
            .zip(names(accounts))
            .map(|(account, name)| {
                self.accounts
                    .labels
                    .get(&label_key(account.harness, Some(&account.id)))
                    .cloned()
                    .unwrap_or(name)
                    .into()
            })
            .collect()
    }

    /// The ways a provider's models run, as the labeled choices in its
    /// group heading: each saved account, and CLIProxyAPI beside Claude
    /// Code's own login. Empty when there is only one way.
    pub(super) fn ways(&self, family: HarnessId, cx: &App) -> Vec<WayChoice> {
        if self.is_settings_model() {
            return vec![];
        }
        let cloud = self.cloud_models_active(cx);
        let offered = if cloud {
            vec![]
        } else {
            self.rail_descriptors(cx)
        };
        let offers = |id: HarnessId| offered.iter().any(|d| d.id == id);
        // A proxy-only chat cannot switch to saved direct logins, even
        // when other chats on this device have several of them.
        if !cloud && family == HarnessId::ClaudeCode && !offers(family) {
            return vec![];
        }
        let accounts = self.account_choices(family, cx);
        let mut ways: Vec<WayChoice> = accounts
            .iter()
            .zip(self.account_names(&accounts))
            .map(|(account, label)| WayChoice {
                way: Way::Account(account.id.clone()),
                label,
            })
            .collect();
        if family == HarnessId::ClaudeCode && offers(HarnessId::ClaudeProxy) {
            if ways.is_empty() && offers(HarnessId::ClaudeCode) {
                let own = self
                    .accounts
                    .rows
                    .iter()
                    .find(|a| a.harness == family && a.active);
                ways.push(WayChoice {
                    way: Way::Login,
                    label: own
                        .and_then(|a| self.accounts.labels.get(&label_key(family, Some(&a.id))))
                        .cloned()
                        .or_else(|| own.map(handle))
                        .unwrap_or_else(|| "Claude login".into())
                        .into(),
                });
            }
            ways.push(WayChoice {
                way: Way::Proxy,
                label: self
                    .accounts
                    .labels
                    .get(PROXY_LABEL_KEY)
                    .cloned()
                    .unwrap_or_else(|| "CLIProxy".into())
                    .into(),
            });
        }
        if ways.len() < 2 { vec![] } else { ways }
    }

    /// The label of the way a row runs on (its account, or CLIProxyAPI),
    /// when its provider has more than one.
    pub(super) fn way_label(&self, row: &ModelRowData, cx: &App) -> Option<SharedString> {
        let ways = self.ways(family(self.row_agent(row, cx)), cx);
        let way = if row.harness == HarnessId::ClaudeProxy {
            Way::Proxy
        } else if let Some(id) = &row.account_id {
            Way::Account(id.clone())
        } else {
            Way::Login
        };
        ways.into_iter().find(|w| w.way == way).map(|w| w.label)
    }

    /// The way a provider's group lists its models: the one shown last in
    /// this opening of the menu, else the one the run uses.
    pub(super) fn current_way(&self, family: HarnessId, cx: &App) -> Option<Way> {
        let ways = self.ways(family, cx);
        if ways.is_empty() {
            return None;
        }
        if let Some(way) = self.ways_view.get(&family)
            && ways.iter().any(|w| w.way == *way)
        {
            return Some(way.clone());
        }
        if family == HarnessId::ClaudeCode
            && self.selection(cx).harness == Some(HarnessId::ClaudeProxy)
        {
            return Some(Way::Proxy);
        }
        let account = self.effective_account_id(family, cx);
        ways.iter()
            .find(|w| matches!(&w.way, Way::Account(id) if Some(id) == account.as_ref()))
            .or_else(|| ways.first())
            .map(|w| w.way.clone())
    }

    /// Show a provider's models as they run on `way`; picking a model then
    /// runs it there.
    pub(super) fn show_way(&mut self, family: HarnessId, way: Way, cx: &mut Context<Self>) {
        if way == Way::Proxy {
            self.ensure_models(HarnessId::ClaudeProxy, false, cx);
        }
        self.ways_view.insert(family, way);
        self.catalog_rev += 1;
        self.model_menu.hover.reset();
        self.config_row = None;
        self.active = self.selected_model_index(cx);
        cx.notify();
    }

    /// `rows` as each provider's chosen way runs them: one copy of each
    /// model, carrying the account it would run on.
    pub(super) fn rows_on_current_ways(
        &self,
        rows: Vec<ModelRowData>,
        cx: &App,
    ) -> Vec<ModelRowData> {
        let mut current: HashMap<HarnessId, Option<Way>> = HashMap::new();
        rows.into_iter()
            .filter_map(|mut row| {
                let family = family(self.row_agent(&row, cx));
                let way = current
                    .entry(family)
                    .or_insert_with(|| self.current_way(family, cx))
                    .clone();
                match way {
                    None => Some(row),
                    Some(Way::Proxy) => (row.harness == HarnessId::ClaudeProxy).then_some(row),
                    Some(_) if row.harness == HarnessId::ClaudeProxy => None,
                    Some(Way::Account(id)) => {
                        row.account_id = Some(id);
                        Some(row)
                    }
                    Some(Way::Login) => Some(row),
                }
            })
            .collect()
    }

    pub(super) fn effective_account_id(&self, harness: HarnessId, cx: &App) -> Option<String> {
        if self.cloud_models_active(cx) {
            return self.cloud_connection_in_use(harness, None, cx);
        }
        if let Some((selected_harness, id)) = &self.accounts.selected
            && *selected_harness == harness
        {
            return Some(id.clone());
        }
        if let Some(choice) = self.automation.as_ref().map(|b| &b.choice) {
            return choice
                .model_options
                .get(OPTION)
                .and_then(|v| v.as_str())
                .map(str::to_owned)
                .or_else(|| {
                    self.accounts
                        .rows
                        .iter()
                        .find(|a| a.harness == harness && a.active)
                        .map(|a| a.id.clone())
                });
        }
        if let Some(chat) = self.state.read(cx).selected_chat_row()
            && let Some(id) = chat
                .config
                .as_ref()
                .and_then(|c| c.model_options.get(OPTION))
                .and_then(|v| v.as_str())
        {
            return Some(id.to_owned());
        }
        if self.state.read(cx).selected_chat.is_none()
            && let Some(id) = self.defaults.account_for(harness)
            && (!self.accounts.loaded
                || self
                    .accounts
                    .rows
                    .iter()
                    .any(|a| a.harness == harness && selectable(a) && a.id == id))
        {
            return Some(id.to_owned());
        }
        self.accounts
            .rows
            .iter()
            .find(|a| a.harness == harness && a.active)
            .map(|a| a.id.clone())
    }

    /// The account id currently selected for the composer's active harness.
    pub fn selected_account_id(&self, cx: &App) -> Option<String> {
        if self.cloud_models_active(cx) {
            return None;
        }
        let harness = self.selection(cx).harness?;
        self.effective_account_id(harness, cx)
    }

    /// The short/custom label of the selected account when the current harness
    /// has more than one account (for the composer model pill).
    pub(super) fn selected_account_label(&self, cx: &App) -> Option<SharedString> {
        let harness = self.selected_agent(cx)?;
        let choices = self.account_choices(harness, cx);
        let id = self.effective_account_id(harness, cx)?;
        let index = choices.iter().position(|a| a.id == id)?;
        Some(self.account_names(&choices).swap_remove(index))
    }

    /// Immediately select `id` for `harness` on the current chat or new-chat
    /// draft (and remember it for future new chats), without requiring a global
    /// CLI account switch.
    pub fn select_account(&mut self, harness: HarnessId, id: String, cx: &mut Context<Self>) {
        self.ways_view
            .insert(family(harness), Way::Account(id.clone()));
        if self.cloud_models_active(cx) && !self.edits_saved_choice(cx) {
            if self.choose_cloud_connection(harness, &id) {
                self.catalog_rev += 1;
                cx.notify();
            }
            return;
        }
        if self.edits_saved_choice(cx) {
            let id = id.clone();
            self.update_chat_config(cx, move |config| {
                config.model_options.insert(OPTION.into(), id.into());
            });
            self.accounts.selected = None;
        } else {
            self.accounts.selected = Some((harness, id.clone()));
            self.defaults.remember_account(harness, id);
            self.save_defaults();
        }
        self.catalog_rev += 1;
        cx.notify();
    }

    pub(super) fn pick_row_account(&mut self, row: &ModelRowData, cx: &mut Context<Self>) {
        let Some(id) = row.account_id.clone() else {
            return;
        };
        self.select_account(self.row_agent(row, cx), id, cx);
    }
}

/// Two saved Claude Code accounts for the isolated compact-picker fixture.
#[cfg(feature = "compact-picker-fixture")]
impl Pickers {
    pub fn fixture_saved_accounts(&mut self, cx: &mut Context<Self>) {
        let rows = ["alex@example.com", "alex.work@example.com"]
            .into_iter()
            .enumerate()
            .map(|(index, email)| {
                serde_json::from_value(serde_json::json!({
                    "id": format!("account-{index}"), "harness": "claude-code", "email": email,
                    "planLabel": null, "active": index == 0, "switchable": true
                }))
                .unwrap()
            })
            .collect();
        self.accounts.loaded = true;
        self.apply_account_rows(rows, cx);
        cx.notify();
    }

    /// Fixture: Settings labels for the two saved accounts.
    pub fn fixture_account_labels(&mut self, cx: &mut Context<Self>) {
        for (index, label) in ["Personal", "Work"].into_iter().enumerate() {
            self.accounts.labels.insert(
                label_key(HarnessId::ClaudeCode, Some(&format!("account-{index}"))),
                label.into(),
            );
        }
        self.catalog_rev += 1;
        cx.notify();
    }

    /// Fixture: click Claude Code's CLIProxyAPI rail tab.
    pub fn fixture_show_proxy(&mut self, cx: &mut Context<Self>) {
        self.show_way(HarnessId::ClaudeCode, Way::Proxy, cx);
    }

    /// Fixture: close the model menu if it is open, as Escape would.
    pub fn fixture_close_model_menu(&mut self, cx: &mut Context<Self>) {
        if self.open_kind().is_some() {
            self.model_menu.open_option = None;
            self.close(cx);
        }
    }

    /// Fixture: pick the highlighted row, as a click on it would.
    pub fn fixture_pick_highlighted(&mut self, cx: &mut Context<Self>) {
        self.activate_model_index(self.active, cx);
    }

    /// Fixture: the rail's All tab, every provider's models.
    pub fn fixture_scope_all(&mut self, cx: &mut Context<Self>) {
        self.scope_model_menu(None, cx);
    }

    /// Fixture: click the rail tab of the saved account at `index`.
    pub fn fixture_scope_account(&mut self, index: usize, cx: &mut Context<Self>) {
        let id = self.account_choices(HarnessId::ClaudeCode, cx)[index]
            .id
            .clone();
        self.show_way(HarnessId::ClaudeCode, Way::Account(id), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, harness: HarnessId, active: bool) -> AgentAccount {
        serde_json::from_value(serde_json::json!({
            "id": id, "harness": harness, "email": format!("{id}@example.com"),
            "planLabel": null, "active": active, "switchable": true
        }))
        .unwrap()
    }

    fn model_row() -> ModelRowData {
        ModelRowData {
            account_id: None,
            harness: HarnessId::ClaudeCode,
            harness_name: "Claude Code".into(),
            selected_only: false,
            ambiguous: false,
            model: serde_json::from_value(serde_json::json!({"id":"opus", "label":"Opus"}))
                .unwrap(),
        }
    }

    #[gpui::test]
    fn a_new_cloud_chat_offers_each_connection_and_launches_on_the_pick(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::composer::init(cx, Default::default());
        });
        let handle = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.apply_cloud_account(serde_json::json!({"user":{"id":"actor"},"orgId":null}));
                state
            });
            Pickers::new(state, cx)
        });
        handle
            .update(cx, |picker, _, cx| {
                let context = serde_json::json!({"accountId":"actor","ownerId":"actor","organizationId":null,
                    "agentConnections":[
                        {"agent":"codex","state":"connected","connectionId":"codex-personal","method":"device-code","connectionScope":"personal"},
                        {"agent":"codex","state":"connected","connectionId":"codex-work","method":"api-key","accountLabel":"Work key","connectionScope":"personal"},
                        {"agent":"codex","state":"revoked","connectionId":"codex-old","method":"api-key","connectionScope":"personal"}]});
                picker.seed_cloud_creation_for_test(
                    context,
                    serde_json::json!({"projectId":"repository","accountId":"actor","providerId":"boxd",
                        "defaultBranch":"main","canCreate":true}),
                    cx,
                );
                picker.receive_cloud_models(
                    serde_json::json!({"providers":[{"id":"codex","name":"Codex",
                        "defaultModel":"gpt","models":[{"id":"gpt","label":"GPT"}]}]}),
                    cx,
                );
                assert!(picker.cloud_models_active(cx));
                picker.config.harness = Some(HarnessId::Codex);
                picker.config.model = Some("gpt".into());
                let ways: Vec<_> = picker
                    .ways(HarnessId::Codex, cx)
                    .into_iter()
                    .map(|w| (w.way, w.label.to_string()))
                    .collect();
                assert_eq!(
                    ways,
                    [
                        (Way::Account("codex-personal".into()), "Account 1".into()),
                        (Way::Account("codex-work".into()), "Work key".into()),
                    ]
                );
                assert_eq!(
                    picker.cloud_connection_for(HarnessId::Codex).as_deref(),
                    Some("codex-personal")
                );
                picker.open.open(PickerKind::HarnessModel);
                assert!(picker.compact_model_picker(cx));
                // Cloud uses the compact picker: the group heading's tab
                // shows the other connection's models, then one is picked.
                picker.show_way(HarnessId::Codex, Way::Account("codex-work".into()), cx);
                let rows = picker.model_rows(cx);
                let index = rows
                    .iter()
                    .position(|r| r.account_id.as_deref() == Some("codex-work"))
                    .expect("the second connection's copy of the model is listed");
                assert!(!picker.row_is_selected(&rows[index], cx));
                picker.activate_model_index(index, cx);
                assert_eq!(
                    picker.cloud_connection_for(HarnessId::Codex).as_deref(),
                    Some("codex-work")
                );
                assert!(picker.row_is_selected(&picker.model_rows(cx)[index], cx));
                // The connection never leaks into the model options a launch sends.
                assert!(picker.resolved(cx).model_options.get(OPTION).is_none());
            })
            .unwrap();
    }

    /// An agent with two accounts, and a model it runs: Claude Code itself,
    /// or the Zuse agent on a connected ChatGPT plan.
    #[derive(Clone, Copy)]
    struct TwoAccounts {
        agent: HarnessId,
        harness: &'static str,
        model: &'static str,
    }
    const CLAUDE: TwoAccounts = TwoAccounts {
        agent: HarnessId::ClaudeCode,
        harness: "claude-code",
        model: "opus",
    };
    const CHATGPT: TwoAccounts = TwoAccounts {
        agent: HarnessId::Codex,
        harness: "zuse",
        model: "chatgpt/gpt-6",
    };
    impl TwoAccounts {
        fn context(self) -> serde_json::Value {
            let (agent, other) = match self.agent {
                HarnessId::Codex => ("codex", "claude"),
                _ => ("claude", "codex"),
            };
            serde_json::json!({"accountId":"owner","ownerId":"owner","organizationId":null,
                "agentConnections":[
                    {"agent":agent,"state":"connected","connectionId":"connection_a","method":"setup-token","connectionScope":"personal"},
                    {"agent":agent,"state":"connected","connectionId":"connection_b","method":"setup-token","connectionScope":"personal"},
                    {"agent":other,"state":"connected","connectionId":"connection_x","method":"device-code","connectionScope":"personal"}]})
        }
        fn models(self) -> serde_json::Value {
            serde_json::json!({"providers":[{"id":self.harness,"name":"Agent",
                "defaultModel":self.model,"models":[{"id":self.model,"label":"Model"}]}]})
        }
        /// What the server says an open chat runs with.
        fn runs_on(self, revision: i64, account: &str) -> crate::cloud_settings::Observed {
            let view = serde_json::json!({"sessionId":"chat","revision":revision,"account":account,
                "settings":{"harness":self.harness,"model":self.model,"sandbox":"workspace-write"}});
            crate::cloud_settings::read(&serde_json::from_value(view).unwrap(), &[])
        }
        /// The heading lists both accounts, the one in use is current, and
        /// picking the model on the other one moves the chat there.
        fn pick_the_second(self, picker: &mut Pickers, cx: &mut Context<Pickers>) {
            let agent = self.agent;
            let ways: Vec<_> = picker
                .ways(agent, cx)
                .into_iter()
                .map(|w| w.label)
                .collect();
            assert_eq!(ways, ["Account 1", "Account 2"]);
            let current = |picker: &Pickers, cx: &App| picker.effective_account_id(agent, cx);
            assert_eq!(current(picker, cx).as_deref(), Some("connection_a"));
            assert_eq!(
                picker.selected_account_label(cx).as_deref(),
                Some("Account 1")
            );
            picker.open.open(PickerKind::HarnessModel);
            picker.show_way(agent, Way::Account("connection_b".into()), cx);
            let rows = picker.model_rows(cx);
            let index = rows
                .iter()
                .position(|row| row.account_id.as_deref() == Some("connection_b"))
                .expect("the other account's copy of the model is listed");
            assert!(!picker.row_is_selected(&rows[index], cx));
            picker.activate_model_index(index, cx);
            assert_eq!(current(picker, cx).as_deref(), Some("connection_b"));
            assert!(picker.row_is_selected(&picker.model_rows(cx)[index], cx));
        }
    }

    /// 2026-12-28: the picker hid the accounts of an open cloud chat, so a
    /// second subscription could be picked only for a new one. The pick shows
    /// at once and the next message carries it, as on this computer.
    #[gpui::test]
    fn an_open_cloud_chat_moves_to_the_account_picked_in_it(cx: &mut gpui::TestAppContext) {
        open_chat_moves(CLAUDE, cx);
    }

    /// The Zuse agent runs a ChatGPT plan's models: its accounts were in no
    /// list, not even for a new chat.
    #[gpui::test]
    fn an_open_cloud_chat_moves_between_chatgpt_accounts(cx: &mut gpui::TestAppContext) {
        open_chat_moves(CHATGPT, cx);
    }

    fn open_chat_moves(accounts: TwoAccounts, cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::composer::init(cx, Default::default());
        });
        let (send, _receive) = tokio::sync::mpsc::channel(1);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let handle = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Pickers::new(state, cx)
        });
        handle
            .update(cx, |picker, _, cx| {
                picker.bind_cloud_task(
                    crate::state::CloudTarget {
                        controller: controller.into(),
                        subject: "owner".into(),
                        organization: None,
                        workspace: "computer".into(),
                        initial_session: "chat".into(),
                    },
                    "boxd".into(),
                    Some("connection_a".into()),
                    Default::default(),
                    None,
                    cx,
                );
                picker.seed_cloud_context_for_test(accounts.context());
                picker.receive_cloud_models(accounts.models(), cx);
                picker.observe_cloud_settings(Some(accounts.runs_on(1, "connection_a")), None, cx);
                accounts.pick_the_second(picker, cx);
                let sent = picker.cloud_task_choice().unwrap().model_options;
                assert_eq!(zuse_protocol::cloud_account(&sent), Some("connection_b"));
                assert!(picker.unsent_cloud_task_choice().is_some());
                // The message that carried it was taken.
                picker.observe_cloud_settings(Some(accounts.runs_on(2, "connection_b")), None, cx);
                assert!(picker.unsent_cloud_task_choice().is_none());
            })
            .unwrap();
    }

    /// An Intern's chat is one of its computer's: the same pick, kept in the
    /// chat's own settings.
    #[gpui::test]
    fn a_cloud_intern_moves_to_the_account_picked_in_its_chat(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::composer::init(cx, Default::default());
        });
        let handle = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.hosted_on_cloud_computer = true;
                state.chats = vec![
                    serde_json::from_value(serde_json::json!({
                        "id":"coordinator", "deviceId":"intern-computer",
                        "createdAt":"2026-12-28T08:36:00Z", "archived":false,
                        "config":{"harness":"claude-code","model":"opus","reasoning":null,
                            "modelOptions":{},"sandbox":"workspace-write","plan":false}
                    }))
                    .unwrap(),
                ];
                state.selected_chat = Some("coordinator".into());
                state
            });
            Pickers::new(state, cx)
        });
        handle
            .update(cx, |picker, _, cx| {
                picker.seed_cloud_context_for_test(CLAUDE.context());
                picker.receive_cloud_models(CLAUDE.models(), cx);
                picker.observe_cloud_settings(Some(CLAUDE.runs_on(1, "connection_a")), None, cx);
                CLAUDE.pick_the_second(picker, cx);
                let sent = picker.resolved(cx).model_options;
                assert_eq!(zuse_protocol::cloud_account(&sent), Some("connection_b"));
            })
            .unwrap();
    }

    /// 2026-12-28: New Intern's Model field refused the second account as a
    /// model setting it did not know, so a cloud Intern could only start on
    /// the first. The account picked there is the one its launch pays with.
    #[gpui::test]
    fn a_new_cloud_intern_starts_on_the_account_picked_for_it(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::composer::init(cx, Default::default());
        });
        let choice: ChatConfig = serde_json::from_value(serde_json::json!({
            "harness":"claude-code","model":"opus","reasoning":null,
            "modelOptions":{},"sandbox":"workspace-write","plan":false}))
        .unwrap();
        let handle = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Pickers::new_for_intern(state, choice, None, true, cx)
        });
        handle
            .update(cx, |picker, _, cx| {
                let mut context = CLAUDE.context();
                let offer = |connection: &str| {
                    serde_json::json!({"id":connection,"agent":"claude-code","name":"Claude",
                        "payer":{"kind":"connection","connectionId":connection,"owner":"personal"},
                        "models":[{"id":"opus","label":"Model"}],"defaultModel":"opus"})
                };
                context["taskWorkspaceId"] = "w".into();
                context["taskOffers"] = serde_json::json!(
                    {"offers":[offer("connection_a"), offer("connection_b")]});
                picker.seed_cloud_context_for_test(context);
                picker.receive_cloud_models(CLAUDE.models(), cx);
                CLAUDE.pick_the_second(picker, cx);
                let picked = picker.automation.as_ref().unwrap().choice.clone();
                let model = zuse_protocol::interns::InternModel {
                    harness: String::from(picked.harness),
                    model: picked.model,
                    model_options: Some(picked.model_options),
                };
                let launch = picker.cloud_intern_choice(Some(&model)).unwrap();
                assert_eq!(launch.connection_id(), Some("connection_b"));
                assert!(launch.model_options.is_empty());
                // The pick is this Intern's: new chats keep their account.
                assert_eq!(
                    picker.cloud_connection_of(HarnessId::ClaudeCode).as_deref(),
                    Some("connection_a")
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn proxy_only_rail_excludes_direct_logins(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::composer::init(cx, Default::default());
        });
        let handle = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Pickers::new(state, cx)
        });
        handle
            .update(cx, |picker, _, cx| {
                picker.config.harness = Some(HarnessId::ClaudeProxy);
                picker.harnesses = Loadable::Ready(vec![super::super::tests::descriptor(
                    HarnessId::ClaudeProxy,
                    "CLIProxy",
                )]);
                picker.accounts.rows = vec![
                    account("personal", HarnessId::ClaudeCode, true),
                    account("work", HarnessId::ClaudeCode, false),
                ];
                assert!(picker.ways(HarnessId::ClaudeCode, cx).is_empty());
                let mut row = model_row();
                row.harness = HarnessId::ClaudeProxy;
                assert_eq!(picker.rows_on_current_ways(vec![row], cx).len(), 1);
            })
            .unwrap();
    }

    #[gpui::test]
    fn picking_second_account_pins_it_to_the_run_config(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::composer::init(cx, Default::default());
        });
        let handle = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Pickers::new(state, cx)
        });
        handle
            .update(cx, |picker, _, cx| {
                picker.config.harness = Some(HarnessId::ClaudeCode);
                picker.harnesses = Loadable::Ready(vec![super::super::tests::descriptor(
                    HarnessId::ClaudeCode,
                    "Claude Code",
                )]);
                picker.models.insert(
                    HarnessId::ClaudeCode,
                    Loadable::Ready(vec![model_row().model]),
                );
                picker.accounts.rows = vec![
                    account("personal", HarnessId::ClaudeCode, true),
                    account("work", HarnessId::ClaudeCode, false),
                ];
                picker.open.open(PickerKind::HarnessModel);
                let rows = picker.model_rows(cx);
                assert_eq!(rows.len(), 2);
                assert!(picker.row_is_selected(&rows[0], cx));
                assert!(!picker.row_is_selected(&rows[1], cx));
                picker.activate_model_index(1, cx);
                assert_eq!(
                    picker
                        .resolved(cx)
                        .model_options
                        .get(OPTION)
                        .and_then(|v| v.as_str()),
                    Some("work")
                );
                assert_eq!(picker.selected_model_index(cx), 1);
                assert!(!picker.row_is_selected(&rows[0], cx));
                assert!(picker.row_is_selected(&rows[1], cx));
                picker.pick_model("opus".into(), cx);
                assert_eq!(
                    picker
                        .resolved(cx)
                        .model_options
                        .get(OPTION)
                        .and_then(|v| v.as_str()),
                    Some("work")
                );
            })
            .unwrap();
    }
}
