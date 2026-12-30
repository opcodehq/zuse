//! A model your own account runs and credits sell too. The menu lists it once,
//! on your account; the card's "Pay with" switches it to credits. When this
//! chat's computer cannot run your account's copy, the row opens a new chat on
//! it (2026-12-30: a customer with Claude connected spent credits on a Claude
//! model their own account runs).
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
#[derive(Clone, Debug)]
pub(super) enum OwnCopy {
    Here(ModelRowData),
    NewChat(NewChatOnAccount),
}

/// The card's "Pay with" switch.
pub(super) struct PayWith {
    pub own: OwnCopy,
    pub credits: ModelRowData,
    pub on_credits: bool,
}

impl PayWith {
    /// What people call the account that runs the model.
    pub fn account(&self) -> &'static str {
        let (harness, model) = match &self.own {
            OwnCopy::Here(row) => (row.harness, row.model.id.as_str()),
            OwnCopy::NewChat(chat) => (chat.harness, chat.model.as_str()),
        };
        match Billing::of(harness, model).and_then(Billing::agent) {
            Some(HarnessId::ClaudeCode | HarnessId::ClaudeProxy) => "Claude",
            Some(HarnessId::Codex) => "ChatGPT",
            Some(HarnessId::Grok) => "Grok",
            Some(HarnessId::Antigravity) => "Google",
            _ => "My account",
        }
    }

    /// The account's copy, which only a new chat can run, is what the card
    /// describes: this chat has nothing to set for it.
    pub fn in_new_chat(&self) -> bool {
        !self.on_credits && matches!(self.own, OwnCopy::NewChat(_))
    }
}

/// Whether running `model` spends credits: a credit model the plan does not
/// include.
pub(super) fn spends_credits(model: &Model) -> bool {
    is_billed_by_zuse(&model.id) && !model.unlimited
}

/// One model, paid for by an account and by credits.
fn pays_two_ways(a: &str, b: &str) -> bool {
    is_billed_by_zuse(a) != is_billed_by_zuse(b) && same_model(a, b)
}

impl Pickers {
    /// The account's own copy of a credits model.
    pub(super) fn own_copy(&self, credits: &ModelRowData, cx: &App) -> Option<OwnCopy> {
        if !spends_credits(&credits.model) || !self.lists_models_once(cx) {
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

    /// Settings menus have no card to switch in, and an older server lists
    /// agents nobody connected.
    fn lists_models_once(&self, cx: &App) -> bool {
        self.cloud_models_active(cx) && self.cloud_offers_published() && !self.is_settings_model()
    }

    /// The credits copy of a model the member's own account runs here.
    fn credits_copy(&self, own: &ModelRowData, cx: &App) -> Option<ModelRowData> {
        if is_billed_by_zuse(&own.model.id) || !self.lists_models_once(cx) {
            return None;
        }
        let zuse = self
            .rail_descriptors(cx)
            .into_iter()
            .find(|provider| provider.id == HarnessId::Zuse)?;
        let models = self.catalog(cx).models.get(&HarnessId::Zuse)?.ready()?;
        let model = models
            .iter()
            .find(|m| spends_credits(m) && same_model(&m.id, &own.model.id))?;
        Some(ModelRowData {
            account_id: None,
            harness: HarnessId::Zuse,
            harness_name: zuse.name.into(),
            model: model.clone(),
            selected_only: false,
            ambiguous: false,
        })
    }

    /// `rows` with each model once: the account's copy, or the credits copy in
    /// its place while the chat runs on that one. What only credits pay for
    /// comes last.
    pub(super) fn list_once(&self, rows: Vec<ModelRowData>, cx: &App) -> Vec<ModelRowData> {
        let (own, credits): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .partition(|row| !spends_credits(&row.model));
        let (mut listed, mut paid) = (own, vec![]);
        for row in credits {
            match self.own_copy(&row, cx) {
                Some(OwnCopy::Here(own)) => listed.push(own),
                Some(OwnCopy::NewChat(_)) => listed.push(row),
                None => paid.push(row),
            }
        }
        listed.append(&mut paid);
        let mut seen = std::collections::HashSet::new();
        listed.retain(|row| seen.insert((row.harness, row.model.id.clone())));
        let selection = self.selection(cx);
        if let Some(id) = selection.model_id.filter(|id| is_billed_by_zuse(id))
            && let Some(own) = listed
                .iter_mut()
                .find(|row| pays_two_ways(&row.model.id, id))
            && let Some(credits) = self.credits_copy(own, cx)
            && credits.model.id == id
        {
            *own = credits;
        }
        listed
    }

    /// The new chat a click on `row` opens, when this chat cannot run it on
    /// the account and does not already pay for it with credits.
    pub(super) fn opens_new_chat(&self, row: &ModelRowData, cx: &App) -> Option<NewChatOnAccount> {
        match self.own_copy(row, cx)? {
            OwnCopy::NewChat(chat) if !self.row_is_selected(row, cx) => Some(chat),
            _ => None,
        }
    }

    pub(super) fn pay_with(&self, row: &ModelRowData, cx: &App) -> Option<PayWith> {
        if let Some(own) = self.own_copy(row, cx) {
            let on_credits = matches!(own, OwnCopy::Here(_)) || self.row_is_selected(row, cx);
            return Some(PayWith {
                own,
                credits: row.clone(),
                on_credits,
            });
        }
        self.credits_copy(row, cx).map(|credits| PayWith {
            own: OwnCopy::Here(row.clone()),
            credits,
            on_credits: false,
        })
    }

    pub(super) fn pay_with_credits(&mut self, credits: &ModelRowData, cx: &mut Context<Self>) {
        self.switch_copy(credits, cx);
    }

    pub(super) fn pay_with_account(&mut self, own: &OwnCopy, cx: &mut Context<Self>) {
        match own {
            OwnCopy::Here(row) => self.switch_copy(row, cx),
            OwnCopy::NewChat(chat) => self.open_new_chat(chat.clone(), cx),
        }
    }

    pub(super) fn open_new_chat(&mut self, chat: NewChatOnAccount, cx: &mut Context<Self>) {
        self.close(cx);
        cx.emit(chat);
    }

    /// Run the other copy of the card's model. The menu stays open, as for
    /// every setting in the card.
    fn switch_copy(&mut self, row: &ModelRowData, cx: &mut Context<Self>) {
        let first = self.selection(cx).harness;
        self.model_menu.listed_first = self.model_menu.listed_first.or(first);
        if self.take_model_row(row, cx) {
            self.follow_row(row.harness, &row.model.id, row.account_id.as_deref(), cx);
        }
        cx.notify();
    }

    /// A star belongs to the model, whichever way it is paid.
    pub(super) fn is_starred(&self, row: &ModelRowData) -> bool {
        self.defaults.favorites.iter().any(|star| {
            (star.harness == row.harness && star.model == row.model.id)
                || pays_two_ways(&star.model, &row.model.id)
        })
    }

    pub(super) fn toggle_star(&mut self, harness: HarnessId, model: &str) {
        let stars: Vec<_> = self
            .defaults
            .favorites
            .iter()
            .filter(|star| {
                (star.harness == harness && star.model == model)
                    || pays_two_ways(&star.model, model)
            })
            .map(|star| (star.harness, star.model.clone()))
            .collect();
        if stars.is_empty() {
            self.defaults.toggle_favorite(harness, model);
        }
        for (harness, model) in stars {
            self.defaults.toggle_favorite(harness, &model);
        }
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
        // Nobody is signed in here: opening the menu asked in vain.
        self.cloud.loaded = true;
        self.cloud.catalog = None;
        let parsed: Offers = serde_json::from_value(offers).unwrap();
        self.config.harness = Some(HarnessId::Zuse);
        self.config.model = Some("chatgpt/gpt-6-luna".into());
        self.receive_cloud_models(serde_json::json!(parsed.picker_catalog().unwrap()), cx);
        self.catalog_rev += 1;
        cx.notify();
    }

    /// Fixture: run the card's model on credits.
    pub fn fixture_pay_with_credits(&mut self, model: &str, cx: &mut Context<Self>) {
        self.fixture_highlight_model(model, cx);
        if let Some(pay) = self.detail_row(cx).and_then(|row| self.pay_with(&row, cx)) {
            self.pay_with_credits(&pay.credits, cx);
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

    fn ids(picker: &Pickers, cx: &App) -> Vec<String> {
        picker
            .model_rows(cx)
            .iter()
            .map(|row| row.model.id.clone())
            .collect()
    }
    fn card(picker: &mut Pickers, model: &str, cx: &mut Context<Pickers>) -> Option<PayWith> {
        let index = ids(picker, cx).iter().position(|id| id == model).unwrap();
        picker.active = index;
        picker.model_detail(cx).unwrap().pay
    }

    /// Prod 2026-12-30: the credits copy was listed first, under the agent the
    /// chat ran on, though the member's own account had the same model.
    #[gpui::test]
    fn a_model_is_listed_once_on_your_own_account(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let picker = chat(vec![chatgpt(), claude(), credits()], vec![], cx);
        picker.update(cx, |picker, cx| {
            assert_eq!(
                ids(picker, cx),
                ["chatgpt/gpt-6-luna", "claude-sonnet-5-6", "managed/kimi-k3"]
            );
            // A click runs it on the account.
            pick(picker, "claude-sonnet-5-6", cx);
            let selection = picker.selection(cx);
            assert_eq!(selection.harness, Some(HarnessId::ClaudeCode));
            assert_eq!(selection.model_id, Some("claude-sonnet-5-6"));
            assert!(!picker.is_open());
        });
    }

    #[gpui::test]
    fn the_card_switches_a_model_to_credits_and_back(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let picker = chat(vec![chatgpt(), claude(), credits()], vec![], cx);
        picker.update(cx, |picker, cx| {
            // Only one way to pay: nothing to switch.
            assert!(card(picker, "chatgpt/gpt-6-luna", cx).is_none());
            assert!(card(picker, "managed/kimi-k3", cx).is_none());

            let pay = card(picker, "claude-sonnet-5-6", cx).unwrap();
            assert_eq!(pay.account(), "Claude");
            assert!(!pay.on_credits);
            picker.pay_with_credits(&pay.credits, cx);
            assert_eq!(picker.selection(cx).model_id, Some(CREDITS));
            assert!(picker.is_open());
            // The same place in the list, now as the credits copy.
            assert_eq!(
                ids(picker, cx),
                ["chatgpt/gpt-6-luna", CREDITS, "managed/kimi-k3"]
            );
            assert_eq!(picker.active, 1);
            let on_credits = picker.headings(cx);

            let pay = picker.model_detail(cx).unwrap().pay.unwrap();
            assert!(pay.on_credits);
            picker.pay_with_account(&pay.own, cx);
            assert_eq!(picker.selection(cx).model_id, Some("claude-sonnet-5-6"));
            assert_eq!(picker.active, 1);
            assert_eq!(picker.headings(cx), on_credits);
        });
    }

    #[gpui::test]
    fn a_star_stays_with_the_model_however_it_is_paid(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let picker = chat(vec![chatgpt(), claude(), credits()], vec![], cx);
        picker.update(cx, |picker, cx| {
            // Starred while it was only listed as a credits model.
            picker.defaults.toggle_favorite(HarnessId::Zuse, CREDITS);
            picker.catalog_rev += 1;
            assert_eq!(
                ids(picker, cx),
                ["claude-sonnet-5-6", "chatgpt/gpt-6-luna", "managed/kimi-k3"]
            );
            picker.toggle_star(HarnessId::ClaudeCode, "claude-sonnet-5-6");
            assert!(picker.defaults.favorites.is_empty());
        });
    }

    #[gpui::test]
    fn an_account_this_chat_cannot_switch_to_opens_a_new_chat(cx: &mut gpui::TestAppContext) {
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
            let pay = card(picker, CREDITS, cx).unwrap();
            assert!(pay.in_new_chat());
            pick(picker, CREDITS, cx);
            // This chat keeps its model.
            assert_eq!(picker.selection(cx).model_id, Some("chatgpt/gpt-6-luna"));
            assert!(!picker.is_open());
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
        // Credits still pay for it here, from the card.
        picker.update(cx, |picker, cx| {
            picker.open.open(PickerKind::HarnessModel);
            let pay = card(picker, CREDITS, cx).unwrap();
            picker.pay_with_credits(&pay.credits, cx);
            assert_eq!(picker.selection(cx).model_id, Some(CREDITS));
            assert!(card(picker, CREDITS, cx).unwrap().on_credits);
        });
        cx.run_until_parked();
        assert_eq!(asked.borrow_mut().take(), None);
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
