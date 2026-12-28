//! What a cloud conversation runs with (agent, model, reasoning, options,
//! access): one answer, which every picker, chip and send of this app reads.
//!
//! ```text
//! the server's record ─▶ saved ───────────┐
//! a pick here ─▶ picked (field by field) ─┴─▶ current() ─▶ picker, next message
//!                  └─ the next message carries it; the server's record then has it
//! ```
//!
//! The server owns the settings and changes them only when it takes a
//! message; `picked` holds only what no message carried yet, so a pick shows
//! at once and survives the computer sleeping, a lost connection and the
//! chat being reopened (a saved draft keeps it). The
//! settings of a chat on this device or a paired one belong to that chat's
//! own row instead ([`crate::chat_configuration`]).
use crate::state::CloudTarget;
use gpui::App;
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use zuse_protocol::{
    AGENT_ACCOUNT_OPTION, ChatConfig, ChatConfigPatch, HarnessId,
    cloud_launch::Billing,
    cloud_task_commands::RunSelection,
    messages::{MessageRecord, MessageState, SettingsView},
};

/// Account, organization, computer, conversation.
type Key = (String, Option<String>, String, String);
#[derive(Default)]
struct Conversations(HashMap<Key, CloudSettings>);
impl gpui::Global for Conversations {}

/// The settings each message sent from here named, by message id, until its
/// record says whether the conversation took them.
#[derive(Default)]
struct Carried(HashMap<String, ChatConfig>);
impl gpui::Global for Carried {}

/// Message `id` is on its way with `settings`.
pub(crate) fn carries(id: &str, settings: RunSelection, cx: &mut App) {
    let carried = &mut cx.default_global::<Carried>().0;
    carried.insert(id.to_owned(), config(settings));
}
/// What the messages of `records` sent from here named and the conversation
/// did not take: it kept its own (`settingsKept`). Each is said once.
pub(crate) fn not_taken(records: &[MessageRecord], cx: &mut App) -> Vec<ChatConfig> {
    let carried = &mut cx.default_global::<Carried>().0;
    let named = records.iter().filter_map(|record| {
        let named = carried.remove(&record.message_id)?;
        record.settings_kept.is_some().then_some(named)
    });
    named.collect()
}
/// `shown` once a message that named `named` was not given it: the
/// conversation's own `kept`, with only what was picked here after it.
pub(crate) fn without(named: &ChatConfig, shown: ChatConfig, kept: &ChatConfig) -> ChatConfig {
    ChatConfigPatch::between(Some(named), shown).apply_to(kept)
}

/// One conversation's settings, shared by everything that shows it.
#[derive(Clone, Default)]
pub(crate) struct CloudSettings(Rc<RefCell<State>>);

#[derive(Default)]
struct State {
    saved: Option<ChatConfig>,
    /// The server's order of `saved`; older reads change nothing.
    revision: i64,
    /// What the running turn uses, when the server says.
    running: Option<ChatConfig>,
    picked: ChatConfigPatch,
    /// `picked` comes from a saved draft, made on top of this. Until the
    /// conversation is read, somebody may have picked something newer.
    unchecked: Option<Base>,
    /// The conversation was read.
    read: bool,
}

/// The settings a pick was made on top of.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Base {
    revision: i64,
    settings: Option<ChatConfig>,
}
/// A pick the conversation doesn't have yet, as a saved draft keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UnsavedPick {
    picked: ChatConfigPatch,
    base: Base,
}

/// What one read of the conversation says about its settings.
pub(crate) struct Observed {
    /// `None` until something is picked or sent in a chat opened empty.
    pub(crate) config: Option<ChatConfig>,
    revision: i64,
    running: Option<ChatConfig>,
}

fn config(selection: RunSelection) -> ChatConfig {
    in_its_agent(ChatConfig {
        harness: selection.harness,
        model: Some(selection.model),
        reasoning: selection.reasoning,
        model_options: selection.model_options,
        sandbox: selection.sandbox,
        plan: selection.plan.unwrap_or(false),
    })
}
/// A native subscription's model runs in the Zuse agent.
fn in_its_agent(mut config: ChatConfig) -> ChatConfig {
    let model = config.model.as_deref();
    if model
        .and_then(zuse_protocol::cloud_catalog::native_provider)
        .is_some()
    {
        config.harness = zuse_protocol::HarnessId::Zuse;
    }
    config
}

/// The agent whose account runs `config`; `None` when credits pay.
fn payer(config: &ChatConfig) -> Option<HarnessId> {
    let model = config.model.as_deref().unwrap_or_default();
    Billing::of(config.harness, model).and_then(Billing::agent)
}

/// What the server's `view` of a conversation and its `records` say.
pub(crate) fn read(view: &SettingsView, records: &[MessageRecord]) -> Observed {
    let mut settings = view.settings.clone().map(config);
    if let (Some(settings), Some(account)) = (&mut settings, &view.account) {
        settings
            .model_options
            .insert(AGENT_ACCOUNT_OPTION.into(), account.clone().into());
    }
    Observed {
        config: settings,
        revision: view.revision,
        running: records
            .iter()
            .filter(|message| message.state == MessageState::Started)
            .max_by_key(|message| message.started_at)
            .and_then(|message| message.input.run_selection.clone())
            .map(config),
    }
}
fn has_model(config: &ChatConfig) -> bool {
    config
        .model
        .as_deref()
        .is_some_and(|model| !model.trim().is_empty())
}

impl CloudSettings {
    pub(crate) fn of(target: &CloudTarget, cx: &mut App) -> Self {
        let key = (
            target.subject.clone(),
            target.organization.clone(),
            target.workspace.clone(),
            target.initial_session.clone(),
        );
        cx.default_global::<Conversations>()
            .0
            .entry(key)
            .or_default()
            .clone()
    }

    /// The settings in effect: what the picker shows and the next message
    /// carries.
    pub(crate) fn current(&self) -> Option<ChatConfig> {
        let state = self.0.borrow();
        match &state.saved {
            Some(saved) => Some(state.over(saved)),
            None => state.picked.complete(),
        }
    }
    /// What a message sent now would be joining, if a turn runs.
    pub(crate) fn running(&self) -> Option<ChatConfig> {
        let state = self.0.borrow();
        state.running.clone().or_else(|| state.saved.clone())
    }
    pub(crate) fn models(&self) -> Vec<String> {
        [self.current(), self.running()]
            .into_iter()
            .flatten()
            .filter_map(|config| config.model)
            .collect()
    }

    /// What the conversation was opened with, until its record is read.
    pub(crate) fn seed(&self, config: ChatConfig) {
        let mut state = self.0.borrow_mut();
        if state.saved.is_none() && has_model(&config) {
            state.saved = Some(config);
        }
    }
    pub(crate) fn observe(&self, observed: Observed) {
        let mut state = self.0.borrow_mut();
        if observed.revision < state.revision {
            return;
        }
        state.revision = observed.revision;
        state.running = observed.running;
        if observed.config.is_some() {
            state.saved = observed.config;
        }
        state.read = true;
        state.check();
        state.settle();
    }

    /// The person's own pick. `config` is everything the picker shows; only
    /// what changed is theirs. The account shown for one agent is no pick for
    /// another, nor for credits.
    pub(crate) fn pick(&self, mut config: ChatConfig) {
        let current = self.current();
        let account = |config: &ChatConfig| config.model_options.get(AGENT_ACCOUNT_OPTION).cloned();
        if let Some(current) = &current
            && payer(current) != payer(&config)
            && account(current) == account(&config)
        {
            config.model_options.remove(AGENT_ACCOUNT_OPTION);
        }
        let mut state = self.0.borrow_mut();
        state
            .picked
            .merge(ChatConfigPatch::between(current.as_ref(), config));
        state.settle();
    }
    /// A message named `named` and the conversation kept its own settings:
    /// the picks it carried are over. One made since stays.
    pub(crate) fn drop_named(&self, named: &ChatConfig) {
        let mut state = self.0.borrow_mut();
        state.picked = ChatConfigPatch::between(Some(named), state.picked.apply_to(named));
        state.settle();
    }
    /// The picks the conversation doesn't have yet, kept with a saved draft.
    pub(crate) fn unsaved(&self) -> Option<UnsavedPick> {
        let state = self.0.borrow();
        let base = || Base {
            revision: state.revision,
            settings: state.saved.clone(),
        };
        (!state.picked.is_empty()).then(|| UnsavedPick {
            picked: state.picked.clone(),
            base: state.unchecked.clone().unwrap_or_else(base),
        })
    }
    /// Picks from a saved draft. Whatever others picked since stays; a newer
    /// pick here wins.
    pub(crate) fn restore(&self, pick: UnsavedPick) {
        let mut state = self.0.borrow_mut();
        if state.picked.is_empty() {
            state.picked = pick.picked;
            state.unchecked = Some(pick.base);
            if state.read {
                state.check();
            }
            state.settle();
        }
    }
}
impl State {
    /// `saved` with the picks over it. A pick that names no account stays on
    /// the one its agent already runs on, as the server reads it.
    fn over(&self, saved: &ChatConfig) -> ChatConfig {
        let mut config = self.picked.apply_to(saved);
        if payer(&config) == payer(saved)
            && !config.model_options.contains_key(AGENT_ACCOUNT_OPTION)
            && let Some(account) = saved.model_options.get(AGENT_ACCOUNT_OPTION)
        {
            config
                .model_options
                .insert(AGENT_ACCOUNT_OPTION.into(), account.clone());
        }
        config
    }
    /// The conversation was read: drop the restored picks it has newer ones
    /// of.
    fn check(&mut self) {
        if let Some(base) = self.unchecked.take()
            && (base.revision != self.revision || self.revision == 0)
            && let Some(saved) = &self.saved
        {
            self.picked.keep_unchanged(base.settings.as_ref(), saved);
        }
    }
    /// Forget picks the conversation already has.
    fn settle(&mut self) {
        if self
            .saved
            .as_ref()
            .is_some_and(|saved| self.over(saved) == *saved)
        {
            self.picked = ChatConfigPatch::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zuse_protocol::SandboxLevel;

    fn chose(model: &str, sandbox: SandboxLevel) -> ChatConfig {
        ChatConfig {
            harness: HarnessId::Codex,
            model: Some(model.into()),
            reasoning: None,
            model_options: Default::default(),
            sandbox,
            plan: false,
        }
    }
    fn seen(revision: i64, model: &str, sandbox: SandboxLevel) -> Observed {
        let view = json!({"sessionId":"s","revision":revision,
            "settings":{"harness":"codex","model":model,"sandbox":sandbox}});
        read(&serde_json::from_value(view).unwrap(), &[])
    }
    const EDIT: SandboxLevel = SandboxLevel::WorkspaceWrite;
    const FULL: SandboxLevel = SandboxLevel::DangerFullAccess;

    /// A pick is this person's until a message carries it: it shows at once,
    /// others' changes of other settings stay, and the record of the message
    /// that carried it settles it.
    #[test]
    fn a_pick_shows_at_once_and_is_settled_by_the_message_that_carries_it() {
        let settings = CloudSettings::default();
        settings.seed(chose("launch", EDIT));
        assert_eq!(settings.current(), Some(chose("launch", EDIT)));
        settings.observe(seen(3, "one", EDIT));
        settings.pick(chose("two", EDIT));
        assert_eq!(settings.current(), Some(chose("two", EDIT)));
        assert!(settings.unsaved().is_some(), "no message carried it yet");
        // Someone else changes access meanwhile; an older read arrives late.
        settings.observe(seen(4, "one", FULL));
        settings.observe(seen(2, "zero", EDIT));
        assert_eq!(settings.current(), Some(chose("two", FULL)));
        // The message that carried it was taken.
        settings.observe(seen(5, "two", FULL));
        assert_eq!(settings.current(), Some(chose("two", FULL)));
        assert_eq!(settings.unsaved(), None, "nothing left to carry");
    }

    /// The conversation kept its own model: the pick a message carried is
    /// over and the picker is back on the chat's. A pick made after that
    /// message is not.
    #[test]
    fn a_pick_the_conversation_did_not_take_is_dropped() {
        let settings = CloudSettings::default();
        settings.observe(seen(3, "one", EDIT));
        settings.pick(chose("gone", EDIT));
        settings.drop_named(&chose("gone", EDIT));
        assert_eq!(settings.current(), Some(chose("one", EDIT)));
        assert_eq!(settings.unsaved(), None);

        settings.pick(chose("gone", EDIT));
        settings.pick(chose("newer", FULL));
        settings.drop_named(&chose("gone", EDIT));
        assert_eq!(settings.current(), Some(chose("newer", FULL)));
        // The same for a chat whose choices are its computer's row.
        let (named, kept) = (chose("gone", EDIT), chose("one", EDIT));
        assert_eq!(without(&named, chose("gone", EDIT), &kept), kept);
        assert_eq!(
            without(&named, chose("gone", FULL), &kept),
            chose("one", FULL)
        );
    }

    /// A draft kept over a restart brings back its own pick, not the access
    /// someone else changed meanwhile.
    #[test]
    fn a_restored_pick_keeps_what_others_changed_since() {
        let before = CloudSettings::default();
        before.observe(seen(1, "one", EDIT));
        assert_eq!(before.unsaved(), None);
        before.pick(chose("two", EDIT));
        let kept = serde_json::to_value(before.unsaved().unwrap()).unwrap();

        let after = CloudSettings::default();
        after.observe(seen(2, "one", FULL));
        after.restore(serde_json::from_value(kept).unwrap());
        assert_eq!(after.current(), Some(chose("two", FULL)));
    }

    /// Someone else picked another model while this app was closed. Theirs is
    /// the newer pick, whichever of the two is read first here.
    #[test]
    fn a_restored_pick_never_undoes_a_newer_one_of_the_same_setting() {
        let before = CloudSettings::default();
        before.observe(seen(1, "one", EDIT));
        before.pick(chose("two", FULL));
        let kept = serde_json::to_value(before.unsaved().unwrap()).unwrap();
        for read_first in [true, false] {
            let after = CloudSettings::default();
            after.seed(chose("one", EDIT));
            if read_first {
                after.observe(seen(2, "three", EDIT));
            }
            after.restore(serde_json::from_value(kept.clone()).unwrap());
            if !read_first {
                after.observe(seen(2, "three", EDIT));
            }
            assert_eq!(after.current(), Some(chose("three", FULL)));
        }
    }

    /// The account is a pick like the model is: it shows at once and the
    /// message that carries it settles it. A pick that names none, such as
    /// another agent's model, is settled by the account the server names.
    #[test]
    fn a_picked_account_settles_like_any_other_pick() {
        let on = |revision: i64, model: &str, account: &str| {
            let view = json!({"sessionId":"s","revision":revision,"account":account,
                "settings":{"harness":"codex","model":model,"sandbox":EDIT}});
            read(&serde_json::from_value(view).unwrap(), &[])
        };
        let account = |config: Option<ChatConfig>| {
            zuse_protocol::cloud_account(&config.unwrap().model_options).map(str::to_owned)
        };
        let settings = CloudSettings::default();
        settings.observe(on(1, "one", "connection_a"));
        assert_eq!(account(settings.current()).as_deref(), Some("connection_a"));

        let mut pick = settings.current().unwrap();
        pick.model_options
            .insert(AGENT_ACCOUNT_OPTION.into(), "connection_b".into());
        settings.pick(pick);
        assert_eq!(account(settings.current()).as_deref(), Some("connection_b"));
        assert!(settings.unsaved().is_some(), "no message carried it yet");
        settings.observe(on(2, "one", "connection_b"));
        assert_eq!(settings.unsaved(), None);

        settings.pick(chose("two", EDIT));
        assert_eq!(account(settings.current()).as_deref(), Some("connection_b"));
        settings.observe(on(3, "two", "connection_b"));
        assert_eq!(settings.unsaved(), None);
    }

    /// Credits, and another agent's plan, never run on the ChatGPT account the
    /// chat showed before, so the server naming none settles the pick.
    #[test]
    fn an_account_stays_behind_with_its_agent() {
        let on = |revision: i64, model: &str, account: Option<&str>| {
            let view = json!({"sessionId":"s","revision":revision,"account":account,
                "settings":{"harness":"zuse","model":model,"sandbox":EDIT}});
            read(&serde_json::from_value(view).unwrap(), &[])
        };
        for (model, account) in [
            ("managed/glm-5", None),
            ("supergrok/grok-4", Some("connection_g")),
        ] {
            let settings = CloudSettings::default();
            settings.observe(on(1, "chatgpt/gpt-6-luna", Some("connection_a")));
            let mut pick = settings.current().unwrap();
            pick.model = Some(model.into());
            settings.pick(pick);
            let now = settings.current().unwrap();
            assert_eq!(zuse_protocol::cloud_account(&now.model_options), None);
            settings.observe(on(2, model, account));
            assert_eq!(settings.unsaved(), None, "{model}");
        }
    }

    /// A chat opened empty takes a pick before it has any settings.
    #[test]
    fn the_first_pick_of_an_empty_chat_is_kept_for_its_first_message() {
        let settings = CloudSettings::default();
        let view = json!({"sessionId":"s","revision":0});
        settings.observe(read(&serde_json::from_value(view).unwrap(), &[]));
        assert_eq!(settings.current(), None);
        settings.pick(chose("one", EDIT));
        assert_eq!(settings.current(), Some(chose("one", EDIT)));
    }

    #[test]
    fn a_pick_changed_back_is_no_pick() {
        let settings = CloudSettings::default();
        settings.observe(seen(1, "one", EDIT));
        settings.pick(chose("two", EDIT));
        settings.pick(chose("one", EDIT));
        assert_eq!(settings.current(), Some(chose("one", EDIT)));
        assert_eq!(settings.unsaved(), None);
    }

    /// A saved pick is not what the running turn uses: a message sent now
    /// waits for the next turn instead of joining with other settings.
    #[test]
    fn the_running_turn_keeps_the_settings_it_started_with() {
        let view = json!({"sessionId":"s","revision":9,
            "settings":{"harness":"codex","model":"two","sandbox":EDIT}});
        let records = json!([{"messageId":"m","sessionId":"s","state":"started",
            "attempt":1,"revision":1,"acceptedAt":1,"startedAt":2,
            "input":{"text":"go","runSelection":{"harness":"codex","model":"one","sandbox":EDIT}}}]);
        let records: Vec<MessageRecord> = serde_json::from_value(records).unwrap();
        let settings = CloudSettings::default();
        settings.observe(read(&serde_json::from_value(view).unwrap(), &records));
        assert_eq!(settings.current(), Some(chose("two", EDIT)));
        assert_eq!(settings.running(), Some(chose("one", EDIT)));
    }
}
