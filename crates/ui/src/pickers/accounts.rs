//! Per-chat account choices for the desktop model picker.
use super::*;
use zuse_protocol::{AgentAccount, AgentAccountsSnapshot};

pub(super) const OPTION: &str = "zuseAgentAccount";

#[derive(Default)]
pub(super) struct State {
    pub rows: Vec<AgentAccount>,
    pub selected: Option<(HarnessId, String)>,
    loaded: bool,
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

/// The rail tab's tooltip and accessible name for a saved account.
pub(super) fn tab_label(provider: &str, account: &AgentAccount) -> SharedString {
    format!("{provider} · {}", identity(account)).into()
}

/// The names that tell a provider's saved accounts apart: short names,
/// else full identities when two accounts share a short name.
fn names(accounts: &[&AgentAccount]) -> Vec<String> {
    let short: Vec<_> = accounts.iter().map(|a| handle(a)).collect();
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

/// One-letter rail badges for a provider's saved accounts: the name's first
/// letter, else its last part's ("alex" A, "alex.work" W), else two-letter
/// initials, numbering them only when nothing else differs.
pub(super) fn badges(accounts: &[&AgentAccount]) -> Vec<SharedString> {
    let names = names(accounts);
    // An email's parts end with its domain's name, not its top-level domain.
    let parts = |name: &String| -> Vec<char> {
        let (local, domain) = name.split_once('@').unwrap_or((name, ""));
        local
            .split(|c: char| c.is_whitespace() || matches!(c, '.' | '_' | '-'))
            .chain(domain.split('.').next())
            .filter_map(|part| part.chars().next())
            .collect()
    };
    let upper = |chars: &mut dyn Iterator<Item = char>| -> String {
        chars.flat_map(char::to_uppercase).collect()
    };
    let candidates: [&dyn Fn(&String) -> String; 3] = [
        &|name| upper(&mut name.chars().take(1)),
        &|name| upper(&mut parts(name).into_iter().last().into_iter()),
        &|name| upper(&mut parts(name).into_iter().take(2)),
    ];
    for candidate in candidates {
        let tags: Vec<_> = names.iter().map(candidate).collect();
        if unique(&tags) {
            return tags.into_iter().map(Into::into).collect();
        }
    }
    (1..=accounts.len()).map(|n| n.to_string().into()).collect()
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
            .filter(|a| a.harness == harness && selectable(a))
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
        self.accounts.rows = rows;
        self.catalog_rev += 1;
        self.model_menu.hover.reset();
        self.config_row = None;
        self.active = self.selected_model_index(cx);
    }

    /// A provider's saved accounts the picker offers, when it has more than
    /// one: each gets its own rail tab and model group. Saved accounts live
    /// on this computer, so a Cloud destination offers none: its agents run
    /// on the account's cloud connections.
    pub(super) fn account_choices(&self, harness: HarnessId, cx: &App) -> Vec<&AgentAccount> {
        if self.cloud_models_active(cx) {
            return vec![];
        }
        self.local_account_choices(harness)
    }

    /// [`Self::account_choices`] for this computer, whatever the destination.
    fn local_account_choices(&self, harness: HarnessId) -> Vec<&AgentAccount> {
        let choices: Vec<_> = self
            .accounts
            .rows
            .iter()
            .filter(|a| a.harness == harness && selectable(a))
            .collect();
        if choices.len() > 1 { choices } else { vec![] }
    }

    /// The account's short name beside a row whose list mixes accounts
    /// (favorites, single-line lists); `None` when the provider has one.
    pub(super) fn account_tag(&self, row: &ModelRowData) -> Option<SharedString> {
        let id = row.account_id.as_deref()?;
        let choices = self.local_account_choices(row.harness);
        let index = choices.iter().position(|a| a.id == id)?;
        names(&choices).into_iter().nth(index).map(Into::into)
    }

    pub(super) fn effective_account_id(&self, harness: HarnessId, cx: &App) -> Option<String> {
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
        self.accounts
            .rows
            .iter()
            .find(|a| a.harness == harness && a.active)
            .map(|a| a.id.clone())
    }

    pub(super) fn pick_row_account(&mut self, row: &ModelRowData, cx: &mut Context<Self>) {
        let Some(id) = &row.account_id else { return };
        self.accounts.selected = Some((row.harness, id.clone()));
        if self.edits_saved_choice(cx) {
            let id = id.clone();
            self.update_chat_config(cx, move |config| {
                config.model_options.insert(OPTION.into(), id.into());
            });
        }
        if self.state.read(cx).selected_chat.is_some() || self.is_automation() {
            self.accounts.selected = None;
        }
        self.catalog_rev += 1;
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

    /// Fixture: click the rail tab of the saved account at `index`.
    pub fn fixture_scope_account(&mut self, index: usize, cx: &mut Context<Self>) {
        let id = self.local_account_choices(HarnessId::ClaudeCode)[index]
            .id
            .clone();
        self.scope_model_account(Some(HarnessId::ClaudeCode), Some(id), cx);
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

    #[test]
    fn two_accounts_have_separate_model_groups_named_by_identity() {
        let rows = expand_rows(
            vec![model_row()],
            &[
                account("personal", HarnessId::ClaudeCode, true),
                account("work", HarnessId::ClaudeCode, false),
                account("other", HarnessId::Codex, true),
            ],
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].account_id.as_deref(), Some("personal"));
        assert_eq!(rows[1].account_id.as_deref(), Some("work"));
        assert_eq!(rows[0].harness_name.as_ref(), "Claude Code · personal");
        assert_eq!(rows[1].harness_name.as_ref(), "Claude Code · work");
        assert_eq!(rows[0].model.id, rows[1].model.id);
    }

    #[test]
    fn rail_badges_tell_accounts_apart_without_numbers_when_they_can() {
        let named = |id: &str| account(id, HarnessId::ClaudeCode, false);
        let tags = |ids: &[&str]| {
            let accounts: Vec<_> = ids.iter().map(|id| named(id)).collect();
            badges(&accounts.iter().collect::<Vec<_>>())
                .into_iter()
                .map(|tag| tag.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(tags(&["personal", "work"]), ["P", "W"]);
        assert_eq!(tags(&["alex", "alex.work"]), ["A", "W"]);
        assert_eq!(tags(&["sam.one", "sam.two"]), ["O", "T"]);
        assert_eq!(tags(&["sam.x", "sid.x"]), ["1", "2"]);
        // One name on two domains: the emails tell them apart.
        let mut home = named("home");
        home.email = Some("sam@gmail.com".into());
        let mut work = named("work");
        work.email = Some("sam@acme.dev".into());
        let accounts = [&home, &work];
        assert_eq!(names(&accounts), ["sam@gmail.com", "sam@acme.dev"]);
        assert_eq!(badges(&accounts), ["G", "A"].map(SharedString::from));
    }

    #[gpui::test]
    fn account_tab_lists_only_that_accounts_models_under_plain_names(
        cx: &mut gpui::TestAppContext,
    ) {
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
                prepare_picker(picker);
                picker.apply_account_rows(
                    vec![
                        account("personal", HarnessId::ClaudeCode, true),
                        account("work", HarnessId::ClaudeCode, false),
                    ],
                    cx,
                );
                assert_eq!(picker.model_rows(cx).len(), 4);
                picker.model_scope = Some(HarnessId::ClaudeCode);
                picker.model_account = Some("work".into());
                let rows = picker.model_rows(cx);
                assert_eq!(rows.len(), 2);
                for row in rows.iter() {
                    assert_eq!(row.account_id.as_deref(), Some("work"));
                    assert_eq!(row.harness_name.as_ref(), "Claude Code · work");
                    assert_eq!(picker.account_tag(row).as_deref(), Some("work"));
                }
                assert_eq!(picker.model_name(cx), ModelName::Named("Opus".into()));
            })
            .unwrap();
    }

    #[test]
    fn single_account_keeps_provider_name_and_unreadable_inactive_accounts_are_excluded() {
        let mut unavailable = account("unavailable", HarnessId::ClaudeCode, false);
        unavailable.switchable = false;
        let rows = expand_rows(
            vec![model_row()],
            &[
                account("personal", HarnessId::ClaudeCode, true),
                unavailable,
            ],
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].harness_name.as_ref(), "Claude Code");
        assert_eq!(expand_rows(vec![model_row()], &[]).len(), 1);
    }

    #[test]
    fn model_changes_keep_the_selected_account_and_drop_unsupported_traits() {
        let options =
            serde_json::from_value(serde_json::json!({(OPTION): "work", "contextWindow": "1m"}))
                .unwrap();
        let result = offered_options(&model_row().model, options);
        assert_eq!(result.get(OPTION).and_then(|v| v.as_str()), Some("work"));
        assert!(!result.contains_key("contextWindow"));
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
    #[test]
    fn unreadable_active_login_never_attaches_an_unresolvable_account_id() {
        for harness in [HarnessId::ClaudeCode, HarnessId::Codex] {
            let mut unreadable = account("unreadable", harness, true);
            unreadable.switchable = false;
            let mut row = model_row();
            row.harness = harness;
            let rows = expand_rows(vec![row.clone()], &[unreadable.clone()]);
            assert_eq!(rows.len(), 1);
            assert!(rows[0].account_id.is_none());
            let rows = expand_rows(vec![row], &[unreadable, account("saved", harness, false)]);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].account_id.as_deref(), Some("saved"));
        }
    }

    fn prepare_picker(picker: &mut Pickers) {
        picker.defaults = ComposerDefaults::default();
        picker.config.harness = Some(HarnessId::ClaudeCode);
        picker.harnesses = Loadable::Ready(vec![super::super::tests::descriptor(
            HarnessId::ClaudeCode,
            "Claude Code",
        )]);
        picker.models.insert(
            HarnessId::ClaudeCode,
            Loadable::Ready(vec![
                model_row().model,
                super::super::tests::bare_model("sonnet", "Sonnet"),
            ]),
        );
        picker.open.open(PickerKind::HarnessModel);
    }

    #[gpui::test]
    fn loading_accounts_keeps_enter_on_the_saved_account_and_model(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::composer::init(cx, Default::default());
        });
        let handle = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.chats.push(serde_json::from_value(serde_json::json!({
                    "id":"saved-chat", "deviceId":"device", "archived":false, "createdAt":"2026-09-01T00:00:00Z",
                    "config":{"harness":"claude-code", "model":"sonnet", "sandbox":"workspace-write", "modelOptions":{(OPTION):"work"}}
                })).unwrap());
                state.selected_chat = Some("saved-chat".into());
                state
            });
            Pickers::new(state, cx)
        });
        handle
            .update(cx, |picker, _, cx| {
                prepare_picker(picker);
                picker.active = picker.selected_model_index(cx);
                assert_eq!(picker.active, 1);
                picker.apply_account_rows(
                    vec![
                        account("personal", HarnessId::ClaudeCode, true),
                        account("work", HarnessId::ClaudeCode, false),
                    ],
                    cx,
                );
                assert_eq!(picker.active, 3);
                let row = &picker.model_rows(cx)[picker.active];
                assert_eq!(row.account_id.as_deref(), Some("work"));
                assert_eq!(row.model.id, "sonnet");
                picker.activate_model_index(picker.active, cx);
                let run = picker.resolved(cx);
                assert_eq!(run.model.as_deref(), Some("sonnet"));
                assert_eq!(
                    run.model_options.get(OPTION).and_then(|v| v.as_str()),
                    Some("work")
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn detail_favorite_keeps_the_hovered_account_without_changing_selection(
        cx: &mut gpui::TestAppContext,
    ) {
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
                prepare_picker(picker);
                picker.apply_account_rows(
                    vec![
                        account("personal", HarnessId::ClaudeCode, true),
                        account("work", HarnessId::ClaudeCode, false),
                    ],
                    cx,
                );
                picker.activate_model_index(0, cx);
                picker.open.open(PickerKind::HarnessModel);
                picker.active = 3;
                for favorite in [true, false] {
                    picker.toggle_detail_favorite(HarnessId::ClaudeCode, "sonnet", cx);
                    let detail = picker.model_detail(cx).unwrap();
                    assert_eq!(detail.row.account_id.as_deref(), Some("work"));
                    assert_eq!(detail.row.model.id, "sonnet");
                    assert_eq!(detail.favorite, favorite);
                    assert_eq!(
                        picker
                            .effective_account_id(HarnessId::ClaudeCode, cx)
                            .as_deref(),
                        Some("personal")
                    );
                }
            })
            .unwrap();
    }
}
