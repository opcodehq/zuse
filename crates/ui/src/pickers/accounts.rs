//! Per-chat account choices for the desktop model picker.
use super::*;
use zuse_protocol::{AgentAccount, AgentAccountsSnapshot};

pub(super) const OPTION: &str = "zuseAgentAccount";

#[derive(Default)]
pub(super) struct State {
    pub rows: Vec<AgentAccount>,
    pub selected: Option<(HarnessId, String)>,
    loaded: bool,
    pub labels: HashMap<String, String>,
    pub editing: Option<(String, Entity<ComposerInput>, bool)>,
    label_error: Option<String>,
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

pub(super) fn label_key(harness: HarnessId, account: Option<&str>) -> String {
    let harness = String::from(harness);
    account.map_or_else(|| harness.clone(), |id| format!("{harness}/{id}"))
}

impl Pickers {
    pub(super) fn account_badges(&self, accounts: &[&AgentAccount]) -> Vec<SharedString> {
        accounts
            .iter()
            .zip(badges(accounts))
            .map(|(account, fallback)| {
                self.accounts
                    .labels
                    .get(&label_key(account.harness, Some(&account.id)))
                    .cloned()
                    .map(Into::into)
                    .unwrap_or(fallback)
            })
            .collect()
    }

    pub(super) fn edit_account_label(
        &mut self,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = self.accounts.labels.get(&key).cloned().unwrap_or_default();
        let input = cx.new(|cx| ComposerInput::with_context("Account label", "PaletteSearch", cx));
        input.update(cx, |input, cx| input.set_text(&value, cx));
        window.focus(&input.focus_handle(cx), cx);
        let left =
            f32::from(window.mouse_position().x) + 224. > f32::from(window.viewport_size().width);
        self.accounts.editing = Some((key, input, left));
        self.accounts.label_error = None;
        cx.notify();
    }

    fn save_account_label(&mut self, cx: &mut Context<Self>) {
        let Some((key, input, _)) = &self.accounts.editing else {
            return;
        };
        let Some(engine) = self.engine(cx) else {
            return;
        };
        let params = serde_json::json!({"key":key,"label":input.read(cx).text(),"targetDeviceId":self.space_target(cx)});
        let generation = self.target_generation;
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<HashMap<String, String>>(methods::SET_PICKER_LABEL, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.target_generation {
                    return;
                }
                match result {
                    Ok(labels) => {
                        this.accounts.labels = labels;
                        this.accounts.editing = None;
                        this.accounts.label_error = None;
                        if let Some(window) = this.settings_model.window {
                            let focus = this.focus.clone();
                            cx.defer(move |cx| {
                                let _ = cx.update_window(window, |_, window, cx| {
                                    window.focus(&focus, cx)
                                });
                            });
                        }
                    }
                    Err(error) => this.accounts.label_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn account_label_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some((_, input, _)) = &self.accounts.editing else {
            return div().into_any_element();
        };
        let theme = Theme::of(cx).for_popup();
        popover::popover_card(&theme)
            .w(px(208.))
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => this.save_account_label(cx),
                    "escape" => {
                        this.accounts.editing = None;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text)
                    .child("Account label"),
            )
            .child(div().h(px(28.)).child(input.clone()))
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(theme.text_muted)
                    .child("One or two letters, or a symbol"),
            )
            .when_some(self.accounts.label_error.clone(), |el, error| {
                el.child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme.warning)
                        .child(error),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("save-account-label")
                            .role(gpui::Role::Button)
                            .tab_index(0)
                            .cursor_pointer()
                            .child("Save")
                            .on_click(cx.listener(|this, _, _, cx| this.save_account_label(cx))),
                    )
                    .child(
                        div()
                            .id("cancel-account-label")
                            .role(gpui::Role::Button)
                            .tab_index(0)
                            .cursor_pointer()
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.accounts.editing = None;
                                window.focus(&this.focus, cx);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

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
        if self.state.read(cx).selected_chat.is_some() {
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
