//! What a cloud conversation runs with (agent, model, reasoning, options,
//! access): one answer, which every picker, chip and send of this app reads.
//!
//! ```text
//! the server's record ─▶ saved ───────────┐
//! a pick here ─▶ picked (field by field) ─┴─▶ current() ─▶ picker, next message
//!                  ├─ saved by the server for everyone in the chat
//!                  └─ a server that doesn't keep picks: the next message carries it
//! ```
//!
//! The server owns the settings and orders every change; `picked` holds only
//! what it has not confirmed yet, so a pick shows at once and survives the
//! computer sleeping, a lost connection and the chat being reopened. The
//! settings of a chat on this device or a paired one belong to that chat's
//! own row instead ([`crate::chat_configuration`]).
use crate::state::CloudTarget;
use gpui::App;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use zuse_protocol::{
    ChatConfig, ChatConfigPatch,
    cloud_launch::Payer,
    cloud_task_commands::RunSelection,
    messages::{
        CONVERSATION_SETTINGS_VERSION, MessageRecord, MessageState, SettingsPick, SettingsView,
    },
};

/// Account, organization, computer, conversation.
type Key = (String, Option<String>, String, String);
#[derive(Default)]
struct Conversations(HashMap<Key, CloudSettings>);
impl gpui::Global for Conversations {}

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
    /// The server keeps picks. False for servers from before it did.
    shared: bool,
    /// `picked` is on its way to the server.
    sharing: bool,
    /// The server refused it. The next message carries it and says why.
    refused: bool,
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
    config: Option<ChatConfig>,
    /// `None` from a server that doesn't keep picks.
    revision: Option<i64>,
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

/// The settings `history` records for `session`; `None` when it has none.
pub(crate) fn read(history: &Value, session: &str) -> Option<Observed> {
    let version = history["conversationSettingsVersion"].as_u64().unwrap_or(0);
    if version < u64::from(CONVERSATION_SETTINGS_VERSION) {
        // The record of the conversation follows every message; the
        // computer's copy keeps the settings the chat was created with.
        let registered: Vec<zuse_protocol::Chat> =
            serde_json::from_value(history["registeredConversations"].clone()).unwrap_or_default();
        return registered
            .into_iter()
            .find(|chat| chat.id == session)
            .and_then(|chat| chat.config)
            .filter(has_model)
            .map(|config| Observed {
                config: Some(in_its_agent(config)),
                revision: None,
                running: None,
            });
    }
    let view: SettingsView = serde_json::from_value(history["conversationSettings"].clone())
        .inspect_err(|error| tracing::warn!(%error, "conversation settings could not be read"))
        .ok()?;
    if view.session_id != session {
        return None;
    }
    let messages: Vec<MessageRecord> =
        serde_json::from_value(history["messages"].clone()).unwrap_or_default();
    Some(Observed {
        config: view.settings.map(config),
        revision: Some(view.revision),
        running: messages
            .into_iter()
            .filter(|message| message.state == MessageState::Started)
            .max_by_key(|message| message.started_at)
            .and_then(|message| message.input.run_selection)
            .map(config),
    })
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
            Some(saved) => Some(state.picked.apply_to(saved)),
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
        state.shared = observed.revision.is_some();
        if let Some(revision) = observed.revision {
            if revision < state.revision {
                return;
            }
            state.revision = revision;
        }
        state.running = observed.running;
        if observed.config.is_some() {
            state.saved = observed.config;
        }
        state.read = true;
        state.check();
        state.settle();
    }

    /// The person's own pick. `config` is everything the picker shows; only
    /// what changed is theirs.
    pub(crate) fn pick(&self, config: ChatConfig) {
        let current = self.current();
        let mut state = self.0.borrow_mut();
        state
            .picked
            .merge(ChatConfigPatch::between(current.as_ref(), config));
        state.refused = false;
        if !state.sharing {
            state.settle();
        }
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
        if state.picked.is_empty() && !state.sharing {
            state.picked = pick.picked;
            state.unchecked = Some(pick.base);
            if state.read {
                state.check();
            }
            state.settle();
        }
    }
    /// The picks to save on the server now, if any. Answer with
    /// [`Self::shared`].
    pub(crate) fn share(&self, payer: Option<Payer>) -> Option<SettingsPick> {
        let mut state = self.0.borrow_mut();
        if !state.shared
            || state.sharing
            || state.refused
            || state.unchecked.is_some()
            || state.picked.is_empty()
        {
            return None;
        }
        state.sharing = true;
        Some(state.picked.settings_pick(payer))
    }
    /// The server's answer. `Err(true)`: it will not take this pick; else it
    /// was not reached, and the next read tries again.
    pub(crate) fn shared(&self, answer: Result<SettingsView, bool>) {
        let mut state = self.0.borrow_mut();
        state.sharing = false;
        match answer {
            Ok(view) => {
                if view.revision >= state.revision
                    && let Some(settings) = view.settings
                {
                    state.revision = view.revision;
                    state.saved = Some(config(settings));
                }
                state.settle();
            }
            Err(refused) => state.refused = refused,
        }
    }
}
impl State {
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
        if !self.sharing
            && self
                .saved
                .as_ref()
                .is_some_and(|saved| self.picked.apply_to(saved) == *saved)
        {
            self.picked = ChatConfigPatch::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zuse_protocol::{HarnessId, SandboxLevel};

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
    fn view(revision: i64, model: &str, sandbox: SandboxLevel) -> Value {
        json!({"sessionId":"s","revision":revision,
            "settings":{"harness":"codex","model":model,"sandbox":sandbox}})
    }
    fn history(revision: i64, model: &str, sandbox: SandboxLevel) -> Value {
        json!({"conversationSettingsVersion":1,"conversationSettings":view(revision, model, sandbox)})
    }
    const EDIT: SandboxLevel = SandboxLevel::WorkspaceWrite;
    const FULL: SandboxLevel = SandboxLevel::DangerFullAccess;

    #[test]
    fn a_pick_shows_at_once_is_saved_for_everyone_and_keeps_others_changes() {
        let settings = CloudSettings::default();
        settings.seed(chose("launch", EDIT));
        assert_eq!(settings.current(), Some(chose("launch", EDIT)));
        settings.observe(read(&history(3, "one", EDIT), "s").unwrap());
        settings.pick(chose("two", EDIT));
        assert_eq!(settings.current(), Some(chose("two", EDIT)));
        let pick = settings.share(None).expect("the server keeps it");
        assert_eq!(pick.model.unwrap().model, "two");
        assert_eq!(pick.access, None, "only what changed");
        assert!(settings.share(None).is_none(), "one at a time");
        // Someone else changes access meanwhile; an older read arrives late.
        settings.observe(read(&history(4, "one", FULL), "s").unwrap());
        settings.observe(read(&history(2, "zero", EDIT), "s").unwrap());
        assert_eq!(settings.current(), Some(chose("two", FULL)));
        settings.shared(Ok(serde_json::from_value(view(5, "two", FULL)).unwrap()));
        assert_eq!(settings.current(), Some(chose("two", FULL)));
        assert!(settings.share(None).is_none(), "nothing left to save");
    }

    /// A draft kept over a restart brings back its own pick, not the access
    /// someone else changed meanwhile.
    #[test]
    fn a_restored_pick_keeps_what_others_changed_since() {
        let before = CloudSettings::default();
        before.observe(read(&history(1, "one", EDIT), "s").unwrap());
        assert_eq!(before.unsaved(), None);
        before.pick(chose("two", EDIT));
        let kept = serde_json::to_value(before.unsaved().unwrap()).unwrap();

        let after = CloudSettings::default();
        after.observe(read(&history(2, "one", FULL), "s").unwrap());
        after.restore(serde_json::from_value(kept).unwrap());
        assert_eq!(after.current(), Some(chose("two", FULL)));
        assert_eq!(after.share(None).unwrap().access, None);
    }

    /// Someone else picked another model while this app was closed. Theirs is
    /// the newer pick, whichever of the two is read first here.
    #[test]
    fn a_restored_pick_never_undoes_a_newer_one_of_the_same_setting() {
        let before = CloudSettings::default();
        before.observe(read(&history(1, "one", EDIT), "s").unwrap());
        before.pick(chose("two", FULL));
        let kept = serde_json::to_value(before.unsaved().unwrap()).unwrap();
        for read_first in [true, false] {
            let after = CloudSettings::default();
            after.seed(chose("one", EDIT));
            let now = || read(&history(2, "three", EDIT), "s").unwrap();
            if read_first {
                after.observe(now());
            }
            after.restore(serde_json::from_value(kept.clone()).unwrap());
            if !read_first {
                assert!(after.share(None).is_none(), "nobody asked the server yet");
                after.observe(now());
            }
            assert_eq!(after.current(), Some(chose("three", FULL)));
            let shared = after.share(None).unwrap();
            assert_eq!(shared.model, None);
            assert_eq!(shared.access, Some(FULL));
        }
    }

    /// A chat opened empty takes a pick before it has any settings.
    #[test]
    fn the_first_pick_of_an_empty_chat_is_saved_too() {
        let settings = CloudSettings::default();
        let history = json!({"conversationSettingsVersion":1,
            "conversationSettings":{"sessionId":"s","revision":0}});
        settings.observe(read(&history, "s").unwrap());
        assert_eq!(settings.current(), None);
        settings.pick(chose("one", EDIT));
        assert_eq!(settings.current(), Some(chose("one", EDIT)));
        assert_eq!(settings.share(None).unwrap().model.unwrap().model, "one");
    }

    #[test]
    fn a_pick_changed_back_while_it_is_saved_goes_back_there_too() {
        let settings = CloudSettings::default();
        settings.observe(read(&history(1, "one", EDIT), "s").unwrap());
        settings.pick(chose("two", EDIT));
        settings.share(None).unwrap();
        settings.pick(chose("one", EDIT));
        settings.shared(Ok(serde_json::from_value(view(2, "two", EDIT)).unwrap()));
        assert_eq!(settings.current(), Some(chose("one", EDIT)));
        assert_eq!(settings.share(None).unwrap().model.unwrap().model, "one");
    }

    #[test]
    fn an_unreached_server_is_tried_again_and_a_refusal_waits_for_the_message() {
        let settings = CloudSettings::default();
        settings.observe(read(&history(1, "one", EDIT), "s").unwrap());
        settings.pick(chose("two", EDIT));
        for (refused, again) in [(false, true), (true, false)] {
            settings.share(None).unwrap();
            settings.shared(Err(refused));
            assert_eq!(settings.current(), Some(chose("two", EDIT)), "kept");
            assert_eq!(settings.share(None).is_some(), again);
            settings.shared(Err(false));
        }
    }

    /// A server from before it kept picks: the next message carries them, and
    /// the record that follows messages settles them.
    #[test]
    fn an_older_server_learns_a_pick_from_the_next_message() {
        let recorded = |model: &str| {
            json!({"registeredConversations":[{"id":"s","deviceId":"d","archived":false,
                "createdAt":"2026-12-01T00:00:00Z","config":chose(model, EDIT)}]})
        };
        let settings = CloudSettings::default();
        settings.observe(read(&recorded("one"), "s").unwrap());
        settings.pick(chose("two", EDIT));
        assert!(settings.share(None).is_none());
        settings.observe(read(&recorded("one"), "s").unwrap());
        assert_eq!(settings.current(), Some(chose("two", EDIT)));
        settings.observe(read(&recorded("two"), "s").unwrap());
        settings.observe(read(&recorded("three"), "s").unwrap());
        assert_eq!(settings.current(), Some(chose("three", EDIT)));
    }

    /// A saved pick is not what the running turn uses: a message sent now
    /// waits for the next turn instead of joining with other settings.
    #[test]
    fn the_running_turn_keeps_the_settings_it_started_with() {
        let mut history = history(9, "two", EDIT);
        history["messages"] = json!([{"messageId":"m","sessionId":"s","state":"started",
            "attempt":1,"revision":1,"acceptedAt":1,"startedAt":2,
            "input":{"text":"go","runSelection":{"harness":"codex","model":"one","sandbox":EDIT}}}]);
        let settings = CloudSettings::default();
        settings.observe(read(&history, "s").unwrap());
        assert_eq!(settings.current(), Some(chose("two", EDIT)));
        assert_eq!(settings.running(), Some(chose("one", EDIT)));
    }
}
