//! A model your own account runs and credits sell too. Your account's copy is
//! offered before any credits are spent, and in a new chat when this one's
//! computer cannot switch to it (2026-12-30: a customer with Claude connected
//! spent credits on a Claude model their own account runs).
use super::*;
use zuse_protocol::cloud_launch::{Billing, OfferPayer, Offers};
use zuse_protocol::model_names::same_model;

/// A new cloud chat on a model of the member's own account, asked for from
/// the chat of `workspace`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NewChatOnAccount {
    pub workspace: String,
    pub harness: HarnessId,
    pub model: String,
    pub connection: String,
}
impl gpui::EventEmitter<NewChatOnAccount> for Pickers {}

/// Where the account's own copy of a credits model runs.
#[derive(Debug)]
enum OwnCopy {
    Here(ModelRowData),
    NewChat(NewChatOnAccount),
}

/// A credits model was picked that the member's own account also runs: the
/// menu asks which one to use before anything is spent.
#[derive(Debug)]
pub(super) struct CreditCheck {
    credits: ModelRowData,
    own: OwnCopy,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum CreditAnswer {
    Account,
    Credits,
}

/// Whether running `model` spends credits: a credit model the plan does not
/// include.
pub(super) fn spends_credits(model: &Model) -> bool {
    is_billed_by_zuse(&model.id) && !model.unlimited
}

/// What people call the account that runs `harness`'s models.
fn account_name(harness: HarnessId, model: &str) -> &'static str {
    match Billing::of(harness, model).and_then(Billing::agent) {
        Some(HarnessId::ClaudeCode | HarnessId::ClaudeProxy) => "Claude ",
        Some(HarnessId::Codex) => "ChatGPT ",
        Some(HarnessId::Grok) => "Grok ",
        Some(HarnessId::Antigravity) => "Google ",
        _ => "",
    }
}

impl CreditCheck {
    fn question(&self) -> String {
        let (harness, model) = match &self.own {
            OwnCopy::Here(row) => (row.harness, row.model.id.as_str()),
            OwnCopy::NewChat(chat) => (chat.harness, chat.model.as_str()),
        };
        let account = account_name(harness, model);
        let name = &self.credits.model.label;
        match &self.own {
            OwnCopy::Here(_) => format!("Your {account}account has {name} too."),
            OwnCopy::NewChat(_) => {
                format!("Your {account}account has {name} too, in a new chat.")
            }
        }
    }
    fn account_label(&self) -> &'static str {
        match self.own {
            OwnCopy::Here(_) => "Use my account",
            OwnCopy::NewChat(_) => "New chat",
        }
    }
}

impl Pickers {
    /// The account's own copy of `credits`, when picking it would start
    /// spending credits on a model the member already has.
    fn own_copy(&self, credits: &ModelRowData, cx: &App) -> Option<OwnCopy> {
        if !spends_credits(&credits.model)
            || self.selection(cx).model_id == Some(credits.model.id.as_str())
            || !self.cloud_models_active(cx)
            // An older server lists agents nobody connected.
            || !self.cloud_offers_published()
        {
            return None;
        }
        let mut providers = self.rail_descriptors(cx);
        providers.sort_by_key(|provider| provider.id != credits.harness);
        let here = providers.into_iter().find_map(|provider| {
            let models = self.catalog(cx).models.get(&provider.id)?.ready()?;
            let model = models
                .iter()
                .find(|m| !is_billed_by_zuse(&m.id) && same_model(&m.id, &credits.model.id))?;
            self.rows_on_current_ways(
                vec![ModelRowData {
                    account_id: None,
                    harness: provider.id,
                    harness_name: provider.name.into(),
                    model: model.clone(),
                    selected_only: false,
                    ambiguous: false,
                }],
                cx,
            )
            .pop()
        });
        if let Some(row) = here {
            return Some(OwnCopy::Here(row));
        }
        // This chat's computer cannot run it; a new chat's can.
        let binding = self.cloud.task_binding.as_ref()?;
        let offers: Offers =
            serde_json::from_value(self.cloud.context["providerOffers"][&binding.provider].clone())
                .ok()?;
        offers.usable().find_map(|offer| {
            let OfferPayer::Connection { connection_id, .. } = &offer.payer else {
                return None;
            };
            let model = offer
                .models
                .iter()
                .find(|m| same_model(&m.id, &credits.model.id))?;
            Some(OwnCopy::NewChat(NewChatOnAccount {
                workspace: binding.target.workspace.clone(),
                harness: Billing::of(offer.agent, &model.id)?.harness(),
                model: model.id.clone(),
                connection: connection_id.clone(),
            }))
        })
    }

    /// Ask before `row` spends credits the member's own account would save.
    /// Whether it asked; the row is not picked then.
    pub(super) fn asks_before_credits(
        &mut self,
        row: &ModelRowData,
        cx: &mut Context<Self>,
    ) -> bool {
        self.credit_check = self.own_copy(row, cx).map(|own| CreditCheck {
            credits: row.clone(),
            own,
        });
        if self.credit_check.is_some() {
            // A click left the keyboard on its row, where Enter would only ask
            // again. The menu takes it back, so the keys answer the question.
            self.focus_on_mount = true;
            cx.notify();
        }
        self.credit_check.is_some()
    }

    pub(super) fn answer_credit_check(&mut self, answer: CreditAnswer, cx: &mut Context<Self>) {
        let Some(check) = self.credit_check.take() else {
            return;
        };
        let row = match (answer, check.own) {
            (CreditAnswer::Credits, _) => check.credits,
            (CreditAnswer::Account, OwnCopy::Here(row)) => row,
            (CreditAnswer::Account, OwnCopy::NewChat(chat)) => {
                self.close(cx);
                cx.emit(chat);
                return;
            }
        };
        if self.take_model_row(&row, cx) {
            self.close(cx);
        }
        cx.notify();
    }

    /// The question's keys: Enter uses the account, Escape goes back to the
    /// list. Any other key goes on to the menu. Whether the key was taken.
    pub(super) fn credit_check_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if self.credit_check.is_none() {
            return false;
        }
        match key {
            "enter" => self.answer_credit_check(CreditAnswer::Account, cx),
            "escape" => self.credit_check = None,
            "tab" => return false,
            _ => {
                self.credit_check = None;
                cx.notify();
                return false;
            }
        }
        cx.notify();
        true
    }

    /// A new chat's canvas starts on the account's model it was opened for.
    pub(crate) fn start_on_account(&mut self, chat: &NewChatOnAccount, cx: &mut Context<Self>) {
        // These picks are the new canvas's: leaving the chat must not drop them.
        self.draft_owner = self.state.read(cx).selected_chat.clone();
        if self.selection(cx).harness != Some(chat.harness) {
            self.pick_harness(chat.harness, cx);
        }
        let agent = Billing::of(chat.harness, &chat.model)
            .and_then(Billing::agent)
            .unwrap_or(chat.harness);
        self.select_account(agent, chat.connection.clone(), cx);
        self.pick_model(chat.model.clone(), cx);
    }

    /// The question, pinned under the model list.
    pub(super) fn render_credit_check(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let check = self.credit_check.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let button = |el: gpui::Div, id: &'static str, label: &'static str, answer| {
            el.id(id)
                .debug_selector(move || id.into())
                .role(gpui::Role::Button)
                .aria_label(label)
                .tab_index(0)
                .on_click(cx.listener(move |this, _, _, cx| this.answer_credit_check(answer, cx)))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        cx.stop_propagation();
                        this.answer_credit_check(answer, cx);
                    }
                }))
        };
        Some(
            div()
                .id("credit-check")
                .debug_selector(|| "credit-check".into())
                .flex_none()
                .px(px(12.))
                .py(px(10.))
                .border_t_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text)
                        .child(SharedString::from(check.question())),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.))
                        .child(button(
                            popover::btn_ghost(&theme, "Use credits", "credit-check-credits"),
                            "credit-check-credits",
                            "Use credits",
                            CreditAnswer::Credits,
                        ))
                        .child(button(
                            popover::btn_primary(&theme, check.account_label()),
                            "credit-check-account",
                            check.account_label(),
                            CreditAnswer::Account,
                        )),
                )
                .into_any_element(),
        )
    }
}

/// Fixture: a cloud chat whose Claude and ChatGPT accounts have models that
/// credits sell too.
#[cfg(feature = "compact-picker-fixture")]
impl Pickers {
    pub fn fixture_cloud_credits(&mut self, cx: &mut Context<Self>) {
        let row = |id: &str, label: &str| serde_json::json!({"id": id, "label": label});
        let account = |agent: &str, name: &str, id: &str, models: serde_json::Value| {
            serde_json::json!({"id": id, "agent": agent, "name": name, "models": models,
                "payer": {"kind":"connection","connectionId":id,"owner":"personal"}})
        };
        let offers = serde_json::json!({"offers": [
            account("codex", "Codex", "gpt_a", serde_json::json!([
                row("chatgpt/gpt-6-luna", "GPT-6 Luna"), row("chatgpt/gpt-6.1-sol", "GPT-6.1 Sol")])),
            account("claude-code", "Claude Code", "claude_a", serde_json::json!([
                row("claude-opus-5-6", "Opus 5.6"), row("claude-sonnet-5-6", "Sonnet 5.6")])),
            {"id":"zuse:credits","agent":"zuse","name":"Zuse","payer":{"kind":"credits"},"models":[
                row("managed/claude-sonnet-5.6", "Claude Sonnet 5.6"),
                row("managed/gpt-6-luna", "GPT-6 Luna"), row("managed/kimi-k3", "Kimi K3")]},
        ]});
        self.state
            .update(cx, |state, _| state.hosted_on_cloud_computer = true);
        self.cloud.context = serde_json::json!({"taskWorkspaceId": "w", "taskOffers": offers});
        let parsed: Offers = serde_json::from_value(offers).unwrap();
        self.config.harness = Some(HarnessId::Zuse);
        self.config.model = Some("chatgpt/gpt-6-luna".into());
        self.receive_cloud_models(serde_json::json!(parsed.picker_catalog().unwrap()), cx);
        self.catalog_rev += 1;
        cx.notify();
    }

    /// Fixture: click the row of `model`.
    pub fn fixture_click_model(&mut self, model: &str, cx: &mut Context<Self>) {
        let rows = self.model_rows(cx);
        if let Some(index) = rows.iter().position(|row| row.model.id == model) {
            self.active = index;
            self.activate_model_index(index, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::bare_model;
    use super::*;
    use serde_json::{Value, json};

    const CREDITS: &str = "managed/claude-sonnet-5.6";

    fn offer(agent: &str, connection: Option<&str>, models: &[(&str, &str)]) -> Value {
        json!({
            "id": format!("{agent}:{}", connection.unwrap_or("credits")),
            "agent": agent, "name": agent,
            "payer": match connection {
                Some(id) => json!({"kind":"connection","connectionId":id,"owner":"personal"}),
                None => json!({"kind":"credits"}),
            },
            "models": models.iter().map(|(id, label)| json!({"id":id,"label":label}))
                .collect::<Vec<_>>(),
        })
    }

    /// A started cloud chat on ChatGPT's Luna whose computer runs `here`; a
    /// new chat could run `new`.
    fn chat(here: Vec<Value>, new: Vec<Value>, cx: &mut gpui::TestAppContext) -> Entity<Pickers> {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::composer::init(cx, Default::default());
        });
        let (send, _receive) = tokio::sync::mpsc::channel(1);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| AppState::new());
        let picker = cx.new(|cx| Pickers::new(state, cx));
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
                Some(ChatConfig {
                    harness: HarnessId::Zuse,
                    model: Some("chatgpt/gpt-6-luna".into()),
                    reasoning: None,
                    model_options: Default::default(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                    plan: false,
                }),
                cx,
            );
            let offers: Offers = serde_json::from_value(json!({"offers": here})).unwrap();
            picker.seed_cloud_context_for_test(json!({
                "accountId": "owner", "taskWorkspaceId": "computer",
                "taskOffers": {"offers": here},
                "providerOffers": {"boxd": {"offers": new}},
                "agentConnections": [
                    {"connectionId":"claude_a","agent":"claude","state":"connected",
                     "connectionScope":"personal","method":"oauth"},
                    {"connectionId":"gpt_a","agent":"codex","state":"connected",
                     "connectionScope":"personal","method":"oauth"}
                ],
            }));
            picker.receive_cloud_models(json!(offers.picker_catalog().unwrap()), cx);
            picker.open.open(PickerKind::HarnessModel);
        });
        picker
    }

    fn chatgpt() -> Value {
        offer(
            "codex",
            Some("gpt_a"),
            &[("chatgpt/gpt-6-luna", "GPT-6 Luna")],
        )
    }
    fn claude() -> Value {
        offer(
            "claude-code",
            Some("claude_a"),
            &[("claude-sonnet-5-6", "Sonnet 5.6")],
        )
    }
    fn credits() -> Value {
        offer(
            "zuse",
            None,
            &[
                (CREDITS, "Claude Sonnet 5.6"),
                ("managed/kimi-k3", "Kimi K3"),
            ],
        )
    }
    fn pick(picker: &mut Pickers, model: &str, cx: &mut Context<Pickers>) {
        let index = picker
            .model_rows(cx)
            .iter()
            .position(|row| row.model.id == model)
            .unwrap();
        picker.activate_model_index(index, cx);
    }

    /// Prod 2026-12-30: the credits copy was listed first, under the agent the
    /// chat ran on, though the member's own account had the same model.
    #[gpui::test]
    fn your_own_accounts_come_before_credits(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let picker = chat(vec![chatgpt(), claude(), credits()], vec![], cx);
        picker.update(cx, |picker, cx| {
            let ids: Vec<_> = picker
                .model_rows(cx)
                .iter()
                .map(|row| row.model.id.clone())
                .collect();
            assert_eq!(
                ids,
                [
                    "chatgpt/gpt-6-luna",
                    "claude-sonnet-5-6",
                    CREDITS,
                    "managed/kimi-k3"
                ]
            );
        });
    }

    #[gpui::test]
    fn credits_are_asked_about_when_your_account_has_the_model(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let picker = chat(vec![chatgpt(), claude(), credits()], vec![], cx);
        picker.update(cx, |picker, cx| {
            let model = |picker: &Pickers, cx: &App| {
                let selection = picker.selection(cx);
                (selection.harness, selection.model_id.map(str::to_owned))
            };
            let before = model(picker, cx);
            pick(picker, CREDITS, cx);
            // Nothing is picked until the question is answered.
            assert_eq!(model(picker, cx), before);
            assert!(picker.is_open());
            assert_eq!(
                picker.credit_check.as_ref().unwrap().question(),
                "Your Claude account has Claude Sonnet 5.6 too."
            );
            // Escape goes back to the list; Enter takes the account.
            assert!(picker.credit_check_key("escape", cx));
            assert_eq!(model(picker, cx), before);
            pick(picker, CREDITS, cx);
            assert!(picker.credit_check_key("enter", cx));
            assert_eq!(
                model(picker, cx),
                (
                    Some(HarnessId::ClaudeCode),
                    Some("claude-sonnet-5-6".into())
                )
            );
            assert!(!picker.is_open());
            // Credits stay one click away.
            picker.open.open(PickerKind::HarnessModel);
            pick(picker, CREDITS, cx);
            picker.answer_credit_check(CreditAnswer::Credits, cx);
            assert_eq!(
                model(picker, cx),
                (Some(HarnessId::Zuse), Some(CREDITS.into()))
            );
        });
    }

    /// The keyboard stayed on the clicked row, so Enter asked again and
    /// Escape did nothing once the row had scrolled away.
    #[gpui::test]
    fn after_a_click_the_keys_answer_the_question(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_reduce_motion(true);
            let mut settings = crate::settings::UiSettings::default();
            settings.compact_model_picker = true;
            crate::settings::init(settings, dir.path(), cx);
        });
        let picker = chat(vec![chatgpt(), claude(), credits()], vec![], cx);
        let shown = picker.clone();
        let window = cx.add_window(|_, _| Shown(shown));
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| {
                picker.dismiss(cx);
                picker.open_model_menu(window, cx);
            })
        });
        let click = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            let row = picker.update(cx, |picker, cx| {
                let rows = picker.model_rows(cx);
                let row = rows.iter().find(|row| row.model.id == CREDITS).unwrap();
                format!("model-row-{}-{}", row.harness_name, row.model.id)
            });
            let bounds = cx.debug_bounds(row.leak()).expect("the row is on screen");
            cx.simulate_click(bounds.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            assert!(picker.read_with(cx, |picker, _| picker.credit_check.is_some()));
        };
        click(&mut cx);
        cx.simulate_keystrokes("escape");
        picker.read_with(&cx, |picker, _| {
            assert!(picker.credit_check.is_none());
            assert!(picker.is_open());
        });
        click(&mut cx);
        cx.simulate_keystrokes("enter");
        picker.read_with(&cx, |picker, cx| {
            assert!(picker.credit_check.is_none());
            assert_eq!(picker.selection(cx).model_id, Some("claude-sonnet-5-6"));
        });
    }

    struct Shown(Entity<Pickers>);
    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.clone()
        }
    }

    /// Only credits sell it: no question, as before.
    #[gpui::test]
    fn a_model_only_credits_have_is_picked_at_once(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let picker = chat(vec![chatgpt(), claude(), credits()], vec![], cx);
        picker.update(cx, |picker, cx| {
            pick(picker, "managed/kimi-k3", cx);
            assert!(picker.credit_check.is_none());
            assert_eq!(picker.selection(cx).model_id, Some("managed/kimi-k3"));
        });
    }

    #[gpui::test]
    fn an_account_this_chat_cannot_switch_to_offers_a_new_chat(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let picker = chat(
            vec![chatgpt(), credits()],
            vec![chatgpt(), claude(), credits()],
            cx,
        );
        let asked = std::rc::Rc::new(std::cell::RefCell::new(None));
        let heard = asked.clone();
        let _events = cx.update(|cx| {
            cx.subscribe(&picker, move |_, chat: &NewChatOnAccount, _| {
                *heard.borrow_mut() = Some(chat.clone());
            })
        });
        picker.update(cx, |picker, cx| {
            pick(picker, CREDITS, cx);
            let check = picker.credit_check.as_ref().unwrap();
            assert_eq!(check.account_label(), "New chat");
            picker.answer_credit_check(CreditAnswer::Account, cx);
            // This chat keeps its model.
            assert_eq!(picker.selection(cx).model_id, Some("chatgpt/gpt-6-luna"));
        });
        cx.run_until_parked();
        assert_eq!(
            asked.borrow_mut().take(),
            Some(NewChatOnAccount {
                workspace: "computer".into(),
                harness: HarnessId::ClaudeCode,
                model: "claude-sonnet-5-6".into(),
                connection: "claude_a".into(),
            })
        );
    }

    #[test]
    fn an_included_model_spends_nothing() {
        let mut model = bare_model("managed/kimi-k3", "Kimi K3");
        assert!(spends_credits(&model));
        model.unlimited = true;
        assert!(!spends_credits(&model));
        assert!(!spends_credits(&bare_model("claude-sonnet-5-6", "Sonnet")));
    }
}
