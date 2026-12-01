//! Native attention state: sidebar filtering, the alert gate and the
//! optimistic overlay, all against the shared protocol resolver.
use super::*;
use chrono::TimeDelta;
use zuse_protocol::{AttentionEntry, AttentionPolicy, AttentionTarget, SessionStatus};

fn chat(id: &str, thread: Option<&str>, parent: Option<&str>) -> Chat {
    serde_json::from_value(serde_json::json!({
        "id": id, "deviceId": "dev", "title": null, "archived": false, "cwd": null,
        "branch": null, "config": null, "lastMessagePreview": null, "lastMessageAt": null,
        "createdAt": "2026-07-19T12:00:00Z", "threadId": thread, "parentChatId": parent,
    }))
    .unwrap()
}

fn zapper() -> zuse_protocol::zappers::Zapper {
    serde_json::from_value(serde_json::json!({
        "id": "z", "revision": 1,
        "config": {"name": "Captain", "purpose": "", "homeDeviceId": "dev", "repositories": [],
            "coordinatorModel": {"harness": "mock", "model": null},
            "workerDeviceId": "dev", "maxConcurrentWorkers": 1, "maxFollowups": 1},
        "status": "active", "coordinatorChatId": "zapper-z-2", "previousCoordinatorChats": ["zapper-z-1"],
        "workers": [{"chatId": "zapper-worker-a", "deviceId": "dev", "spaceId": "s", "objective": "Ship", "followups": 0}],
        "decisions": [], "issues": [], "folders": [],
    }))
    .unwrap()
}

fn prefs(revision: u64, attention: Vec<AttentionEntry>) -> SidebarPreferencesState {
    SidebarPreferencesState {
        revision,
        synced: true,
        initialized: true,
        pinned_session_ids: vec!["root".into(), "other".into()],
        attention,
        ..Default::default()
    }
}

fn entry(target: AttentionTarget, policy: AttentionPolicy) -> AttentionEntry {
    AttentionEntry { target, policy }
}

fn rows(state: &AppState, now: DateTime<Utc>) -> Vec<String> {
    let mut ids: Vec<_> = state
        .sidebar_chats(now, None)
        .into_iter()
        .map(|(_, c)| c.id.clone())
        .collect();
    ids.sort();
    ids
}

#[test]
fn quiet_threads_leave_the_sidebar_until_their_deadline_and_keep_pins() {
    let now = Utc::now();
    let mut state = AppState::new();
    state.apply_chats(vec![
        chat("root", None, None),
        chat("tab", Some("root"), None),
        chat("other", None, None),
    ]);
    let snoozed = AttentionPolicy::Snoozed {
        change_id: "s".into(),
        until: now + TimeDelta::hours(1),
        since: None,
        seen_urgent: None,
    };
    state.apply_sidebar_preferences(prefs(
        1,
        vec![entry(AttentionTarget::thread("root"), snoozed)],
    ));
    assert_eq!(rows(&state, now), ["other"]);
    // Pins keep their membership and order while hidden.
    assert_eq!(
        state.sidebar_preferences.pinned_session_ids,
        ["root", "other"]
    );
    // Search/detail views still see it, labelled.
    assert_eq!(
        state
            .attention_label("tab", now)
            .as_deref()
            .map(|l| l.starts_with("Snoozed until")),
        Some(true)
    );
    // Time alone brings it back: nothing was written.
    let later = now + TimeDelta::hours(1);
    assert_eq!(rows(&state, later), ["other", "root"]);
    assert_eq!(state.attention_label("root", later), None);
}

fn meta() -> AttentionChangeMeta {
    AttentionChangeMeta {
        previous: zuse_protocol::AttentionRequest::Active,
        undo: false,
    }
}

fn settled(id: &str) -> AttentionPolicy {
    AttentionPolicy::Settled {
        change_id: id.into(),
    }
}

#[test]
fn optimistic_changes_show_at_once_and_stale_replies_never_undo_newer_intent() {
    use zuse_protocol::attention::changes::{Next, Outcome};
    let now = Utc::now();
    let mut state = AppState::new();
    state.apply_chats(vec![chat("root", None, None), chat("other", None, None)]);
    state.apply_sidebar_preferences(prefs(1, vec![]));
    let target = AttentionTarget::thread("root");
    let sent = state
        .begin_attention_change(&target, settled("first"), meta())
        .expect("sent at once");
    assert_eq!(sent.expected_change_id, None);
    assert_eq!(rows(&state, now), ["other"]);
    // A newer choice waits behind the unresolved one and is what shows.
    let snooze = AttentionPolicy::Snoozed {
        change_id: "second".into(),
        until: now + TimeDelta::hours(2),
        since: None,
        seen_urgent: None,
    };
    assert_eq!(
        state.begin_attention_change(&target, snooze.clone(), meta()),
        None
    );
    assert_eq!(state.attention_policy(&target), Some(&snooze));
    // The first reply confirms; the queued choice goes out against it.
    let reply = prefs(2, vec![entry(target.clone(), settled("first"))]);
    let Next::Resolved { send, .. } =
        state.resolve_attention_change("first", Outcome::Applied, Some(reply))
    else {
        panic!("decided")
    };
    let (next, _) = send.expect("queued choice sent");
    assert_eq!(next.expected_change_id.as_deref(), Some("first"));
    assert_eq!(
        state.attention_policy(&target),
        Some(&snooze),
        "still shown"
    );
    // A duplicate/stale reply for `first` changes nothing.
    assert_eq!(
        state.resolve_attention_change("first", Outcome::Rejected, None),
        Next::Idle
    );
    assert_eq!(state.attention_policy(&target), Some(&snooze));
    // A definitive failure rolls back to what the engine stored.
    state.resolve_attention_change("second", Outcome::Rejected, None);
    assert_eq!(state.attention_policy(&target), Some(&settled("first")));
}

#[test]
fn accepted_but_unacknowledged_change_then_newer_choice_reconciles_from_the_watch() {
    use zuse_protocol::attention::changes::{Next, Outcome};
    let now = Utc::now();
    let mut state = AppState::new();
    state.apply_chats(vec![chat("root", None, None)]);
    state.apply_sidebar_preferences(prefs(1, vec![]));
    let target = AttentionTarget::thread("root");
    state.begin_attention_change(&target, settled("a"), meta());
    // The connection dropped after sending: unknown, still shown, not retried.
    assert_eq!(
        state.resolve_attention_change("a", Outcome::Lost, None),
        Next::Idle
    );
    assert!(state.attention_quiet("root", now));
    let reopen = AttentionPolicy::Active {
        change_id: "b".into(),
    };
    assert_eq!(
        state.begin_attention_change(&target, reopen.clone(), meta()),
        None
    );
    assert!(!state.attention_quiet("root", now), "latest intent shows");
    // The reconnect snapshot proves `a` landed; `b` is handed to the shell
    // to send against it.
    state.apply_sidebar_preferences(prefs(2, vec![entry(target.clone(), settled("a"))]));
    let decided = state.take_attention_decisions();
    let [Next::Resolved { outcome, send, .. }] = decided.as_slice() else {
        panic!("{decided:?}")
    };
    assert_eq!(*outcome, Outcome::Applied);
    assert_eq!(
        send.as_ref().unwrap().0.expected_change_id.as_deref(),
        Some("a")
    );
    assert!(!state.attention_quiet("root", now));
    // Undo of `a` is refused while `b` is unresolved.
    assert!(state.begin_attention_undo(&target, reopen, "a").is_err());
}

#[test]
fn workers_alert_and_quiet_captains_silence_members() {
    let now = Utc::now();
    let mut state = AppState::new();
    state.apply_chats(vec![
        chat("zapper-z-1", None, None),
        chat("zapper-z-2", None, None),
        chat("zapper-worker-a", None, None),
        chat("plain", None, None),
        chat("side", None, Some("plain")),
    ]);
    state.apply_zappers(vec![zapper()]);
    state.apply_sidebar_preferences(prefs(1, vec![]));
    assert!(state.attention_alerts("zapper-z-2", now));
    // Workers alert as before; only explicit quiet policies silence them.
    assert!(state.attention_alerts("zapper-worker-a", now));
    assert!(
        !state.attention_alerts("side", now),
        "side chats never alert (native and browser alike)"
    );
    assert!(state.attention_alerts("plain", now));
    let captain = AttentionTarget::Zapper {
        home_device_id: "dev".into(),
        zapper_id: "z".into(),
    };
    assert_eq!(state.attention_target("zapper-z-1"), Some(captain.clone()));
    state.apply_sidebar_preferences(prefs(
        3,
        vec![entry(
            captain,
            AttentionPolicy::Settled {
                change_id: "c".into(),
            },
        )],
    ));
    for id in ["zapper-z-1", "zapper-z-2", "zapper-worker-a"] {
        assert!(!state.attention_alerts(id, now), "{id}");
    }
    assert_eq!(
        state.attention_label("zapper-worker-a", now).as_deref(),
        Some("Settled")
    );
}

#[test]
fn scope_switch_clears_attention() {
    let mut state = AppState::new();
    let target = AttentionTarget::CloudWorkspace {
        workspace_id: "w".into(),
    };
    state.apply_sidebar_preferences(prefs(
        1,
        vec![entry(
            target.clone(),
            AttentionPolicy::Settled {
                change_id: "s".into(),
            },
        )],
    ));
    state.begin_attention_change(&AttentionTarget::thread("x"), settled("p"), meta());
    assert!(state.attention_ready);
    state.clear_sidebar_preferences();
    assert!(!state.attention_ready);
    assert!(state.attention_entries().is_empty());
    // A reply from the old scope finds nothing to resolve.
    assert_eq!(
        state.resolve_attention_change(
            "p",
            zuse_protocol::attention::changes::Outcome::Applied,
            None
        ),
        zuse_protocol::attention::changes::Next::Idle
    );
}

#[test]
fn reopen_and_expiry_reseed_native_baselines_without_replaying_late_frames() {
    use zuse_protocol::notifications::{NotificationBaselines, NotificationSound};
    let t0 = Utc::now();
    let mut state = AppState::new();
    state.apply_chats(vec![chat("root", None, None)]);
    let target = AttentionTarget::thread("root");
    let session = |status, turn: Option<&str>, completed: Option<DateTime<Utc>>, updated| Session {
        last_completed_turn_automatic: false,
        last_completed_turn_at: completed,
        last_urgent_at: None,
        last_completed_turn: turn.map(str::to_owned),
        running_subagents: 0,
        awaiting_input: None,
        background_tasks: Vec::new(),
        notice: None,
        chat_id: "root".into(),
        device_id: "dev".into(),
        status,
        started_at: None,
        updated_at: updated,
    };
    let mut baselines = NotificationBaselines::default();
    let mut observe = |state: &AppState, row: &Session, now| {
        baselines.observe(
            "root",
            zuse_protocol::notifications::SessionNotificationState::new(row, now),
            state.attention_alert_gate("root", now),
            false,
            now,
        )
    };
    let snooze_until = t0 + TimeDelta::minutes(10);
    state.apply_sidebar_preferences(prefs(
        1,
        vec![entry(
            target.clone(),
            AttentionPolicy::Snoozed {
                change_id: "s".into(),
                until: snooze_until,
                since: None,
                seen_urgent: None,
            },
        )],
    ));
    let working = session(SessionStatus::Working, None, None, t0);
    assert_eq!(observe(&state, &working, t0), None);
    // The snooze expires (the wake timer redraws; nothing is written).
    let after = snooze_until + TimeDelta::seconds(1);
    let heartbeat = session(SessionStatus::Working, None, None, after);
    assert_eq!(observe(&state, &heartbeat, after), None);
    // The completion that happened while snoozed arrives late, in a frame a
    // newer heartbeat already stamped after the expiry.
    let late = session(
        SessionStatus::Working,
        Some("quiet-turn"),
        Some(snooze_until - TimeDelta::seconds(30)),
        after + TimeDelta::seconds(5),
    );
    assert_eq!(observe(&state, &late, after + TimeDelta::seconds(6)), None);
    // A turn completed after the return cues.
    let fresh_at = after + TimeDelta::seconds(20);
    let done = session(
        SessionStatus::Idle,
        Some("new-turn"),
        Some(fresh_at),
        fresh_at,
    );
    assert_eq!(
        observe(&state, &done, fresh_at),
        Some(NotificationSound::Done)
    );
    // Settle, then Reopen: the reopen frame reseeds, a late quiet completion
    // stays silent, a genuine later one cues.
    let settle_at = fresh_at + TimeDelta::seconds(10);
    state.apply_sidebar_preferences(prefs(2, vec![entry(target.clone(), settled("q"))]));
    assert_eq!(observe(&state, &done, settle_at), None);
    let reopen_at = settle_at + TimeDelta::minutes(5);
    state.apply_sidebar_preferences(prefs(
        3,
        vec![entry(
            target,
            AttentionPolicy::Active {
                change_id: "r".into(),
            },
        )],
    ));
    assert_eq!(observe(&state, &done, reopen_at), None);
    let quiet_turn = session(
        SessionStatus::Idle,
        Some("settled-turn"),
        Some(reopen_at - TimeDelta::seconds(1)),
        reopen_at + TimeDelta::seconds(2),
    );
    assert_eq!(
        observe(&state, &quiet_turn, reopen_at + TimeDelta::seconds(3)),
        None
    );
    let later = reopen_at + TimeDelta::seconds(30);
    let genuine = session(SessionStatus::Idle, Some("human-turn"), Some(later), later);
    assert_eq!(
        observe(&state, &genuine, later),
        Some(NotificationSound::Done)
    );
}

/// Activity lists regular roots, never Zapper captains, workers, tabs
/// or child conversations; quiet entries stay listed (they go to their
/// shelves) and a woken snooze reads Active.
#[test]
fn activity_entries_list_regular_roots_including_quiet_threads() {
    let now = Utc::now();
    let mut state = AppState::new();
    state.apply_chats(vec![
        chat("root", None, None),
        chat("tab", Some("root"), None),
        chat("side", None, Some("root")),
        chat("other", None, None),
        chat("zapper-z-1", None, None),
        chat("zapper-z-2", None, None),
        chat("zapper-worker-a", None, None),
        chat("adopted-current", None, None),
        chat("adopted-previous", None, None),
        chat("adopted-worker", None, None),
        chat("bound-captain", None, None),
        chat("bound-worker", None, None),
    ]);
    let mut adopted = zapper();
    adopted.id = "adopted".into();
    adopted.coordinator_chat_id = "adopted-current".into();
    adopted.previous_coordinator_chats = vec!["adopted-previous".into()];
    adopted.workers[0].chat_id = "adopted-worker".into();
    state.apply_zappers(vec![zapper(), adopted]);
    let snoozed = AttentionPolicy::Snoozed {
        change_id: "s".into(),
        until: now + TimeDelta::hours(1),
        since: Some(now - TimeDelta::minutes(5)),
        seen_urgent: None,
    };
    state.apply_sidebar_preferences(prefs(
        1,
        vec![entry(AttentionTarget::thread("other"), snoozed)],
    ));
    state.sidebar_preferences.zapper_bindings = vec![
        zuse_protocol::attention::ZapperBinding {
            chat_id: "bound-captain".into(),
            home_device_id: "offline".into(),
            zapper_id: "remote".into(),
            role: zuse_protocol::attention::ZapperRole::Captain,
        },
        zuse_protocol::attention::ZapperBinding {
            chat_id: "bound-worker".into(),
            home_device_id: "offline".into(),
            zapper_id: "remote".into(),
            role: zuse_protocol::attention::ZapperRole::Worker,
        },
    ];
    let mut ids: Vec<_> = state
        .activity_entries(now, None)
        .into_iter()
        .map(|(_, c)| c.id.clone())
        .collect();
    ids.sort();
    assert_eq!(ids, ["other", "root"]);
    let view = state.attention_view();
    assert!(matches!(
        view.own_state("other", now),
        zuse_protocol::AttentionState::Snoozed { .. }
    ));
    // A failure after the snooze wakes it, derived from the session row.
    state.apply_sessions(vec![Session {
        last_completed_turn_automatic: false,
        last_completed_turn_at: None,
        last_urgent_at: Some(now - TimeDelta::minutes(1)),
        last_completed_turn: None,
        running_subagents: 0,
        awaiting_input: None,
        background_tasks: Vec::new(),
        notice: None,
        chat_id: "other".into(),
        device_id: "dev".into(),
        status: SessionStatus::Errored,
        started_at: None,
        updated_at: now,
    }]);
    assert_eq!(
        state.attention_view().own_state("other", now),
        zuse_protocol::AttentionState::Active
    );
    assert!(state.attention_alerts("other", now));
}

/// Undo of a new choice restores what was shown: a snooze an unseen urgent
/// event already woke is Active (restoring it would hide the thread again),
/// while a snooze still in effect restores with its exact deadline.
#[test]
fn undo_captures_the_effective_state_of_a_woken_snooze() {
    let now = Utc::now();
    let urgent = |at: DateTime<Utc>| -> Session {
        serde_json::from_value(serde_json::json!({
            "chatId": "root", "deviceId": "dev", "status": "awaitingInput",
            "updatedAt": at, "lastUrgentAt": at,
        }))
        .unwrap()
    };
    let seen = now - TimeDelta::minutes(10);
    let until = now + TimeDelta::hours(2);
    let snoozed = AttentionPolicy::Snoozed {
        change_id: "s".into(),
        until,
        since: None,
        seen_urgent: Some([("dev".to_owned(), Some(seen))].into()),
    };
    let target = AttentionTarget::thread("root");
    let mut state = AppState::new();
    state.apply_chats(vec![chat("root", None, None)]);
    state.apply_sidebar_preferences(prefs(1, vec![entry(target.clone(), snoozed)]));
    state.apply_sessions(vec![urgent(seen)]);
    assert_eq!(
        state.attention_undo_request(&target, now),
        zuse_protocol::AttentionRequest::Snoozed(until),
        "still in effect"
    );
    state.apply_sessions(vec![urgent(now - TimeDelta::minutes(1))]);
    assert_eq!(
        state.attention_undo_request(&target, now),
        zuse_protocol::AttentionRequest::Active,
        "woken by an unseen question"
    );
    assert_eq!(
        state.attention_undo_request(&target, until + TimeDelta::seconds(1)),
        zuse_protocol::AttentionRequest::Active,
        "expired"
    );
}

/// Activity matches Standard for coordinators: one whose Zapper is gone
/// (no binding, lists loaded, past the creation grace) is a regular root in
/// both, while a live captain and a just-created coordinator stay out of both.
#[test]
fn activity_lists_orphaned_coordinators_once_standard_releases_them() {
    let now = Utc::now();
    let mut state = AppState::new();
    let mut fresh = chat("zapper-new-1", None, None);
    fresh.created_at = now - TimeDelta::minutes(1);
    state.apply_chats(vec![
        chat("root", None, None),
        chat("zapper-z-2", None, None),
        chat("zapper-gone-1", None, None),
        fresh,
    ]);
    state.apply_zappers(vec![zapper()]);
    let activity = |state: &AppState| {
        let mut ids: Vec<_> = state
            .activity_entries(now, None)
            .into_iter()
            .map(|(_, c)| c.id.clone())
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(rows(&state, now), ["root", "zapper-gone-1"]);
    assert_eq!(activity(&state), rows(&state, now));
    // While its Zapper owns it again, it leaves both.
    let mut owner = zapper();
    owner
        .previous_coordinator_chats
        .push("zapper-gone-1".into());
    state.apply_zappers(vec![owner]);
    assert_eq!(activity(&state), ["root"]);
    assert_eq!(rows(&state, now), ["root"]);
}

/// Each choice records the urgent markers in view when it is made (the
/// shell builds it with `into_policy(id, &state.sessions)`), and the queue
/// then carries it unchanged: a queued snooze sent after an earlier change
/// resolves, a lost one re-sent, and an Undo that restores a snooze (with
/// its exact deadline) records the markers in view at Undo time, once.
#[test]
fn marked_snoozes_freeze_their_markers_through_the_queue_and_undo_recaptures_once() {
    use zuse_protocol::attention::changes::{Next, Outcome};
    let now = Utc::now();
    let urgent_session = |at: DateTime<Utc>| Session {
        last_completed_turn_automatic: false,
        last_completed_turn_at: None,
        last_urgent_at: Some(at),
        last_completed_turn: None,
        running_subagents: 0,
        awaiting_input: None,
        background_tasks: Vec::new(),
        notice: None,
        chat_id: "root".into(),
        device_id: "dev".into(),
        status: SessionStatus::AwaitingInput,
        started_at: None,
        updated_at: at,
    };
    let marker = |policy: &AttentionPolicy| match policy {
        AttentionPolicy::Snoozed { seen_urgent, .. } => seen_urgent.clone(),
        _ => None,
    };
    let t = |minutes: i64| {
        DateTime::from_timestamp_millis((now - TimeDelta::minutes(minutes)).timestamp_millis())
            .unwrap()
    };
    let mut state = AppState::new();
    state.apply_chats(vec![chat("root", None, None)]);
    state.apply_sidebar_preferences(prefs(1, vec![]));
    let target = AttentionTarget::thread("root");
    state.apply_sessions(vec![urgent_session(t(30))]);
    state.begin_attention_change(&target, settled("a"), meta());
    assert_eq!(
        state.resolve_attention_change("a", Outcome::Lost, None),
        Next::Idle
    );
    // Chosen while `a` is unresolved, after a question at t(20) was seen.
    state.apply_sessions(vec![urgent_session(t(20))]);
    let until = now + TimeDelta::hours(3);
    let snooze =
        zuse_protocol::AttentionRequest::Snoozed(until).into_policy("b".into(), &state.sessions);
    assert_eq!(
        marker(&snooze),
        Some([("dev".to_owned(), Some(t(20)))].into())
    );
    assert_eq!(
        state.begin_attention_change(&target, snooze.clone(), meta()),
        None
    );
    // A newer question arrives before the queued choice goes out: it is not
    // folded into the choice (and it wakes the snooze once shown).
    state.apply_sessions(vec![urgent_session(t(10))]);
    state.apply_sidebar_preferences(prefs(2, vec![entry(target.clone(), settled("a"))]));
    let decided = state.take_attention_decisions();
    let [
        Next::Resolved {
            send: Some((sent, _)),
            ..
        },
    ] = decided.as_slice()
    else {
        panic!("{decided:?}")
    };
    assert_eq!(sent.policy, snooze, "sent exactly as chosen");
    assert_eq!(sent.expected_change_id.as_deref(), Some("a"));
    assert!(
        !state.attention_quiet("root", now),
        "the unseen question wakes it"
    );
    // Its reply is lost; a snapshot that lacks it re-sends it unchanged.
    state.resolve_attention_change("b", Outcome::Lost, None);
    state.apply_sidebar_preferences(prefs(3, vec![entry(target.clone(), settled("a"))]));
    let decided = state.take_attention_decisions();
    let [Next::Resend(again)] = decided.as_slice() else {
        panic!("{decided:?}")
    };
    assert_eq!(again, sent);
    state.resolve_attention_change(
        "b",
        Outcome::Applied,
        Some(prefs(4, vec![entry(target.clone(), snooze.clone())])),
    );
    // Reopen lands; Undo restores the snooze shown before it: the exact
    // deadline, conditional on the Reopen it replaces, with the markers in
    // view now (t(5)), not those the replaced snooze had seen.
    let reopen = AttentionPolicy::Active {
        change_id: "r".into(),
    };
    state.apply_sidebar_preferences(prefs(5, vec![entry(target.clone(), reopen)]));
    state.apply_sessions(vec![urgent_session(t(5))]);
    let previous = snooze.request();
    let restored = previous.into_policy("u".into(), &state.sessions);
    let undo = state
        .begin_attention_undo(&target, restored.clone(), "r")
        .unwrap();
    assert_eq!(undo.expected_change_id.as_deref(), Some("r"));
    let AttentionPolicy::Snoozed {
        until: restored_until,
        since,
        ..
    } = &undo.policy
    else {
        panic!("{undo:?}")
    };
    assert_eq!((*restored_until, *since), (until, None));
    assert_eq!(
        marker(&undo.policy),
        Some([("dev".to_owned(), Some(t(5)))].into())
    );
    // Frozen from here on: later markers never change the resend.
    state.apply_sessions(vec![urgent_session(t(1))]);
    state.resolve_attention_change("u", Outcome::Lost, None);
    state.apply_sidebar_preferences(prefs(
        6,
        vec![entry(
            target.clone(),
            AttentionPolicy::Active {
                change_id: "r".into(),
            },
        )],
    ));
    let decided = state.take_attention_decisions();
    let [Next::Resend(again)] = decided.as_slice() else {
        panic!("{decided:?}")
    };
    assert_eq!(again, &undo);
}
