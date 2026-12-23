//! The signed-in Zuse account: one per app.
//!
//! Only this computer's engine says who is signed in (its
//! `CLOUD_ACCOUNT_STATUS` watch, run by this computer's [`AppState`]). Every
//! other state reads the same account through a shared handle: another
//! computer's, a cloud computer's, a cloud conversation's, a side chat's. No
//! state keeps a copy of its own, so none of them can report "signed out"
//! while the user is signed in.
//!
//! An engine reattach, a reconnect or a server deploy never blanks it. The
//! account changes only when the engine reports a different status: another
//! user or organization, or a real sign-out.

use std::{cell::RefCell, collections::HashSet, rc::Rc};

use gpui::{App, Context};
use serde_json::Value;

use super::AppState;

thread_local! {
    /// The app's account. The UI runs on one thread, so one per app.
    static APP: SignedInAccount = SignedInAccount::default();
    /// Account and organization ids seen while the app runs, interned so
    /// [`AppState::cloud_user_id`] can lend them out. A handful per run.
    static IDS: RefCell<HashSet<&'static str>> = RefCell::default();
}

fn intern(id: &str) -> &'static str {
    IDS.with(|ids| {
        let mut ids = ids.borrow_mut();
        if let Some(known) = ids.get(id) {
            return *known;
        }
        let leaked: &'static str = Box::leak(id.to_owned().into_boxed_str());
        ids.insert(leaked);
        leaked
    })
}

/// A handle on the app's signed-in account. Every clone reads and writes the
/// same account.
#[derive(Clone, Default)]
pub(crate) struct SignedInAccount(Rc<RefCell<Slot>>);

#[derive(Default)]
struct Slot {
    /// The engine's last account status; `None` until it first reports.
    status: Option<Rc<Value>>,
    user: Option<&'static str>,
    organization: Option<&'static str>,
    last: Change,
}

/// What one account update changed, for every state's own side effects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Change {
    /// Counts updates: a state applies each one once.
    pub(crate) revision: u64,
    /// Another user or organization (or signed in or out).
    pub(crate) scope_changed: bool,
    /// The organization changed after an account was known: the window's
    /// workspace switches.
    pub(crate) switch_workspace: bool,
}

impl SignedInAccount {
    /// The app's account.
    pub(crate) fn app() -> Self {
        APP.with(Clone::clone)
    }

    pub(crate) fn status(&self) -> Option<Rc<Value>> {
        self.0.borrow().status.clone()
    }

    pub(crate) fn user_id(&self) -> Option<&'static str> {
        self.0.borrow().user
    }

    pub(crate) fn organization_id(&self) -> Option<&'static str> {
        self.0.borrow().organization
    }

    /// The latest update.
    pub(crate) fn last_change(&self) -> Change {
        self.0.borrow().last
    }

    /// Record the engine's account status. `None` when nothing changed.
    pub(crate) fn apply(&self, value: Value) -> Option<Change> {
        let mut slot = self.0.borrow_mut();
        if slot.status.as_deref() == Some(&value) {
            return None;
        }
        let scope_changed = slot
            .status
            .as_ref()
            .map(|old| (&old["user"]["id"], &old["orgId"]))
            != Some((&value["user"]["id"], &value["orgId"]));
        let switch_workspace = scope_changed
            && slot
                .status
                .as_ref()
                .is_some_and(|old| old["orgId"].is_string() || value["orgId"].is_string());
        slot.user = value["user"]["id"].as_str().map(intern);
        slot.organization = value["orgId"].as_str().map(intern);
        slot.status = Some(Rc::new(value));
        slot.last = Change {
            revision: slot.last.revision + 1,
            scope_changed,
            switch_workspace,
        };
        Some(slot.last)
    }
}

/// Set on every account update so every [`AppState`] hears it.
pub(super) struct Announcement;

impl gpui::Global for Announcement {}

/// Tell every state about the account's latest update. Called by the state
/// whose engine reported it.
pub(super) fn announce(cx: &mut App) {
    cx.set_global(Announcement);
}

/// Have every [`AppState`] the app creates follow the account. Call once
/// when the app starts, before any state exists.
pub(crate) fn init(cx: &mut App) {
    cx.observe_new::<AppState>(|state, _, cx| state.follow_cloud_account(cx))
        .detach();
}

impl AppState {
    /// Record this computer's engine's account status and tell every state.
    /// For readers of `CLOUD_ACCOUNT_STATUS` on this computer's engine other
    /// than the account watch itself (the cloud sidebar's).
    pub(super) fn receive_cloud_account(&mut self, value: Value, cx: &mut Context<Self>) -> bool {
        let changed = self.apply_cloud_account(value);
        if changed {
            announce(cx);
            self.account_reported(cx);
        }
        changed
    }

    /// Apply the account's updates to this state as they happen: its own
    /// account-scoped data, and a redraw of whatever shows the account.
    pub(crate) fn follow_cloud_account(&mut self, cx: &mut Context<Self>) {
        if self.account_observation.is_some() {
            return;
        }
        self.account_observation = Some(cx.observe_global::<Announcement>(|state, cx| {
            let change = state.account.last_change();
            state.apply_account_change(change);
            // Even without a change of its own, what it shows may name the
            // account.
            cx.notify();
        }));
        // Updates since this state was created, before it was following.
        let change = self.account.last_change();
        if self.apply_account_change(change) {
            cx.notify();
        }
    }

    /// This state's side of an account update: drop account-scoped data when
    /// the user or organization changes. Each update applies once.
    pub(super) fn apply_account_change(&mut self, change: Change) -> bool {
        if change.revision <= self.account_seen {
            return false;
        }
        self.account_seen = change.revision;
        if change.scope_changed {
            self.clear_cloud_sidebar();
            if change.switch_workspace && !self.single_chat_only {
                self.workspace_switch_requested = true;
            }
        }
        true
    }
}

/// What one account status value means for cloud work owned by `subject`
/// (within `organization`): a cloud chat's access and a cloud computer's
/// connection both read it here, so they agree on what a change is.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Check {
    /// The owner is signed in, in the owner's scope. `label` names the
    /// account (its email or name) for messages if the owner leaves.
    Owner {
        label: Option<String>,
    },
    /// The owner is signed in under another organization scope. `named`:
    /// the status names that other organization. A status with no
    /// organization while one is expected may be a passing state (the
    /// engine had no workspace auth yet, a selection being prepared); it
    /// is not a switch by itself.
    OtherScope {
        named: bool,
    },
    SignedOut,
    /// Another account is signed in.
    OtherAccount,
    /// The value names no account state (malformed, partial, or a status
    /// published while signing in or refreshing).
    Unknown,
}

impl Check {
    /// Whether this status ends a cloud computer's connection for good:
    /// only a real, well-formed account change, meaning another user, or
    /// the same user in another named organization. A sign-out, a partial
    /// or refreshing status and a missing organization keep it: the
    /// controller refuses the computer's requests while they must be
    /// refused (with its own typed stop), and the connection resumes when
    /// the owner's status returns (2026-12-21, a team Intern showed "Cloud
    /// access ended" mid-session).
    pub(crate) fn ends_connection(&self) -> bool {
        matches!(self, Self::OtherAccount | Self::OtherScope { named: true })
    }
}

pub(crate) fn check(status: &Value, subject: &str, organization: Option<&str>) -> Check {
    let user = &status["user"];
    if user.is_null() {
        // An absent `user` key is not a sign-out; an explicit null is (the
        // engine reports null only once no session is saved).
        return if status.get("user").is_some() {
            Check::SignedOut
        } else {
            Check::Unknown
        };
    }
    let Some(id) = user["id"].as_str().filter(|id| !id.is_empty()) else {
        return Check::Unknown;
    };
    if id != subject {
        return Check::OtherAccount;
    }
    let scope = status["orgId"].as_str().filter(|org| !org.is_empty());
    if scope != organization {
        return Check::OtherScope {
            named: scope.is_some(),
        };
    }
    let label = ["email", "name"]
        .iter()
        .find_map(|key| user[key].as_str().map(str::trim).filter(|s| !s.is_empty()))
        .map(str::to_owned);
    Check::Owner { label }
}

#[cfg(test)]
mod tests {
    use super::super::watch_retry_tests::{ScriptedRpc, pump, runtime};
    use super::super::*;
    use gpui::{AppContext as _, Entity, TestAppContext};
    use serde_json::json;
    use zuse_rpc::ServerFrame;

    /// This computer's state on an engine that answers the account watch.
    struct ThisComputer {
        state: Entity<AppState>,
        rpc: ScriptedRpc,
        account_watches: Vec<u64>,
    }

    impl ThisComputer {
        fn attach(&mut self, cx: &mut TestAppContext) {
            let (rpc, client) = ScriptedRpc::new();
            self.rpc = rpc;
            self.account_watches.clear();
            let engine = EngineHandle::from_test_client(client);
            self.state
                .update(cx, |state, cx| state.attach_engine(engine, cx));
        }

        /// The engine reports this account status, as it does on sign-in,
        /// sign-out and a switch.
        fn report(
            &mut self,
            runtime: &tokio::runtime::Runtime,
            cx: &mut TestAppContext,
            status: serde_json::Value,
        ) {
            pump(runtime, cx);
            // The sidebar and plan read the same status: answer every reader.
            self.account_watches.extend(
                self.rpc
                    .requests()
                    .into_iter()
                    .filter(|frame| frame.method.as_deref() == Some(methods::CLOUD_ACCOUNT_STATUS))
                    .map(|frame| frame.id),
            );
            assert!(
                !self.account_watches.is_empty(),
                "the account watch is open"
            );
            for id in &self.account_watches {
                self.rpc.reply(ServerFrame {
                    id: *id,
                    item: Some(status.clone()),
                    ..Default::default()
                });
            }
            pump(runtime, cx);
        }
    }

    fn signed_in(user: &str, organization: Option<&str>) -> serde_json::Value {
        json!({"user":{"id":user,"email":format!("{user}@example.test")},"login":null,"error":null,"orgId":organization})
    }

    fn user(state: &Entity<AppState>, cx: &mut TestAppContext) -> Option<String> {
        state.read_with(cx, |state, _| state.cloud_user_id().map(str::to_owned))
    }

    fn organization(state: &Entity<AppState>, cx: &mut TestAppContext) -> Option<String> {
        state.read_with(cx, |state, _| {
            state.cloud_organization_id().map(str::to_owned)
        })
    }

    /// The app's states: this computer's, another computer's that has no
    /// engine right now, and a cloud conversation's (one chat only, on a
    /// cloud computer's engine).
    fn app(cx: &mut TestAppContext) -> (ThisComputer, Entity<AppState>, Entity<AppState>) {
        cx.update(super::init);
        let local = cx.new(|_| AppState::new());
        cx.update(|cx| crate::computers::claim_this_computer(&local, cx));
        let other_computer = cx.new(|_| AppState::new());
        let (_cloud_rpc, cloud_client) = ScriptedRpc::new();
        let conversation = cx.new(|_| AppState::new());
        conversation.update(cx, |state, cx| {
            state.attach_cloud_conversation(
                EngineHandle::from_test_client(cloud_client),
                "chat".into(),
                cx,
            )
        });
        let (rpc, _) = ScriptedRpc::new();
        let mut this = ThisComputer {
            state: local,
            rpc,
            account_watches: Vec::new(),
        };
        this.attach(cx);
        (this, other_computer, conversation)
    }

    /// The bug: the composer bound to a cloud conversation, or to another
    /// computer while it has no engine, refused to send with "Sign in to
    /// your Zuse account" although the user was signed in.
    #[gpui::test]
    fn every_state_reports_the_signed_in_account(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut this, other_computer, conversation) = app(cx);
        assert!(conversation.read_with(cx, |state, _| state.single_chat_only));
        assert!(other_computer.read_with(cx, |state, _| state.engine().is_none()));

        this.report(&runtime, cx, signed_in("alice", None));
        // A state opened after the account arrived reads it too.
        let later = cx.new(|_| AppState::new());
        for state in [&this.state, &other_computer, &conversation, &later] {
            assert_eq!(user(state, cx).as_deref(), Some("alice"));
            assert_eq!(organization(state, cx), None);
            assert_eq!(
                state.read_with(cx, |state, _| state.workspace_identity()),
                Some("personal:alice".to_owned())
            );
        }
        // Only this computer's state runs the account watch.
        assert!(other_computer.read_with(cx, |state, _| state.cloud_watch_engine().is_none()));
        assert!(conversation.read_with(cx, |state, _| state.cloud_watch_engine().is_none()));
    }

    /// A server deploy or engine restart reattaches this computer's engine.
    /// The account must survive the gap until the engine reports again.
    #[gpui::test]
    fn reattaching_the_engine_keeps_the_account(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut this, other_computer, conversation) = app(cx);
        this.report(&runtime, cx, signed_in("alice", Some("team")));

        this.attach(cx);
        pump(&runtime, cx);
        for state in [&this.state, &other_computer, &conversation] {
            assert_eq!(user(state, cx).as_deref(), Some("alice"));
            assert_eq!(organization(state, cx).as_deref(), Some("team"));
        }

        // The new engine reports the same account: nothing switches.
        this.report(&runtime, cx, signed_in("alice", Some("team")));
        for state in [&this.state, &other_computer, &conversation] {
            assert_eq!(user(state, cx).as_deref(), Some("alice"));
            assert!(!state.read_with(cx, |state, _| state.workspace_switch_requested));
        }
    }

    #[gpui::test]
    fn a_real_sign_out_clears_the_account_everywhere(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut this, other_computer, conversation) = app(cx);
        this.report(&runtime, cx, signed_in("alice", None));

        this.report(
            &runtime,
            cx,
            json!({"user":null,"login":null,"error":null,"orgId":null}),
        );
        for state in [&this.state, &other_computer, &conversation] {
            assert_eq!(user(state, cx), None);
            // A local workspace stays "local"; no account identity remains.
            assert!(
                state
                    .read_with(cx, |state, _| state.workspace_identity())
                    .is_none_or(|identity| identity == "local")
            );
            // Known to be signed out, not still loading.
            assert!(state.read_with(cx, |state, _| state.cloud_account().is_some()));
        }
    }

    #[gpui::test]
    fn switching_user_or_organization_changes_scope_everywhere(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut this, other_computer, conversation) = app(cx);
        this.report(&runtime, cx, signed_in("alice", None));
        let redraws = cx.new(|cx| {
            cx.observe(&other_computer, |count: &mut usize, _, _| *count += 1)
                .detach();
            0usize
        });

        // This computer's own sidebar starts reading the new scope at once,
        // so the states that only follow the account show the reset.
        let states = [other_computer.clone(), conversation.clone()];
        let mark_sidebar_loading = |cx: &mut TestAppContext| {
            for state in &states {
                state.update(cx, |state, cx| state.retry_cloud_sidebar(cx));
            }
        };
        let sidebar_cleared = |state: &Entity<AppState>, cx: &mut TestAppContext| {
            state.read_with(cx, |state, _| !state.cloud_sidebar_loading())
        };

        // Another organization: every state drops its account-scoped data
        // and the windows switch workspace.
        mark_sidebar_loading(cx);
        this.report(&runtime, cx, signed_in("alice", Some("team")));
        for state in [&other_computer, &conversation] {
            assert!(sidebar_cleared(state, cx));
            assert_eq!(organization(state, cx).as_deref(), Some("team"));
        }
        assert!(
            this.state
                .read_with(cx, |state, _| state.workspace_switch_requested)
        );
        assert!(other_computer.read_with(cx, |state, _| state.workspace_switch_requested));
        // A single cloud chat has no workspace of its own to switch.
        assert!(!conversation.read_with(cx, |state, _| state.workspace_switch_requested));
        assert!(
            redraws.read_with(cx, |count, _| *count) > 0,
            "what shows the account redraws"
        );

        // Another user.
        for state in [&this.state, &other_computer] {
            state.update(cx, |state, _| state.workspace_switch_requested = false);
        }
        mark_sidebar_loading(cx);
        this.report(&runtime, cx, signed_in("bob", Some("team")));
        for state in [&other_computer, &conversation] {
            assert!(sidebar_cleared(state, cx));
            assert_eq!(user(state, cx).as_deref(), Some("bob"));
        }

        // A status that keeps the user and organization (a sign-in error
        // shown, say) is not a scope change.
        mark_sidebar_loading(cx);
        let mut errored = signed_in("bob", Some("team"));
        errored["error"] = json!("Couldn't refresh");
        this.report(&runtime, cx, errored);
        for state in &states {
            assert!(!sidebar_cleared(state, cx));
        }
    }
}
