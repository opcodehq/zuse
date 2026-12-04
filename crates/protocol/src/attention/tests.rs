use super::*;
use serde_json::json;

fn ts(secs: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(secs, 0).unwrap()
}

pub(crate) fn chat(id: &str, thread: Option<&str>, parent: Option<&str>) -> Chat {
    serde_json::from_value(json!({
        "id": id, "deviceId": "d", "title": null, "archived": false, "cwd": null,
        "branch": null, "config": null, "lastMessagePreview": null,
        "lastMessageAt": null, "createdAt": "2026-01-01T00:00:00Z",
        "threadId": thread, "parentChatId": parent,
    }))
    .expect("chat fixture")
}

pub(crate) fn zapper(id: &str, coordinator: &str, previous: &[&str], workers: &[&str]) -> Zapper {
    serde_json::from_value(json!({
        "id": id, "revision": 1,
        "config": {
            "name": "Captain", "purpose": "", "homeDeviceId": "home", "repositories": [],
            "coordinatorModel": {"harness": "mock", "model": null},
            "workerDeviceId": "home", "maxConcurrentWorkers": 1, "maxFollowups": 1,
        },
        "status": "active", "coordinatorChatId": coordinator,
        "previousCoordinatorChats": previous,
        "workers": workers.iter().map(|w| json!({
            "chatId": w, "deviceId": "home", "spaceId": "s", "objective": "o", "followups": 0,
        })).collect::<Vec<_>>(),
        "decisions": [], "issues": [], "folders": [],
    }))
    .expect("zapper fixture")
}

fn entry(target: AttentionTarget, policy: AttentionPolicy) -> AttentionEntry {
    AttentionEntry { target, policy }
}

fn settled(id: &str) -> AttentionPolicy {
    AttentionPolicy::Settled {
        change_id: id.into(),
    }
}

#[test]
fn expiry_is_derived_from_time_and_never_rewrites_policy() {
    let now = ts(1_000);
    let snoozed = AttentionPolicy::Snoozed {
        change_id: "c".into(),
        until: now,
        since: None,
    };
    assert_eq!(
        snoozed.state(now - chrono::Duration::seconds(1)),
        AttentionState::Snoozed { until: now }
    );
    assert_eq!(snoozed.state(now), AttentionState::Active);
    assert!(settled("s").quiet(ts(i32::MAX as i64)));
    assert!(validate_policy(&snoozed, now).is_err());
    assert!(validate_policy(&snoozed, now - chrono::Duration::hours(1)).is_ok());
    // No arbitrary maximum: a deadline years away is a valid snooze.
    let far = AttentionPolicy::Snoozed {
        change_id: "c".into(),
        until: now + chrono::Duration::days(5 * 366),
        since: None,
    };
    assert!(validate_policy(&far, now).is_ok());
    assert!(far.quiet(now + chrono::Duration::days(4 * 366)));
    assert!(validate_policy(&settled("bad id!"), now).is_err());
}

#[test]
fn wire_is_one_strict_atomic_value() {
    let policy = AttentionPolicy::Snoozed {
        change_id: "c1".into(),
        until: ts(5_000),
        since: None,
    };
    let wire = serde_json::to_value(&policy).unwrap();
    assert_eq!(
        wire,
        json!({"mode":"snoozed","changeId":"c1","until":"1970-01-01T01:23:20Z"})
    );
    assert_eq!(
        serde_json::from_value::<AttentionPolicy>(wire).unwrap(),
        policy
    );
    for bad in [
        json!({"mode":"active","changeId":"c","until":"2027-01-01T00:00:00Z"}),
        json!({"mode":"settled","changeId":"c","until":"2027-01-01T00:00:00Z"}),
        json!({"mode":"snoozed","changeId":"c"}),
        json!({"mode":"settled"}),
        json!({"mode":"paused","changeId":"c"}),
    ] {
        assert!(
            serde_json::from_value::<AttentionPolicy>(bad.clone()).is_err(),
            "{bad}"
        );
    }
    let target = json!({"kind":"thread","threadId":"t"});
    assert!(
        serde_json::from_value::<AttentionTarget>(json!({"kind":"thread","threadId":"t","x":1}))
            .is_err()
    );
    // The precondition must be stated, even when it is null.
    let change = json!({"target": target, "policy": {"mode":"settled","changeId":"c"}});
    assert!(serde_json::from_value::<AttentionChange>(change.clone()).is_err());
    let mut with_null = change.clone();
    with_null["expectedChangeId"] = json!(null);
    assert_eq!(
        serde_json::from_value::<AttentionChange>(with_null)
            .unwrap()
            .expected_change_id,
        None
    );
    let mut extra = change;
    extra["expectedChangeId"] = json!("a");
    extra["force"] = json!(true);
    assert!(serde_json::from_value::<AttentionChange>(extra).is_err());
}

#[test]
fn registry_ids_round_trip_and_reject_noncanonical_forms() {
    let target = AttentionTarget::Zapper {
        home_device_id: "home".into(),
        zapper_id: "z1".into(),
    };
    let id = target.registry_id();
    assert_eq!(AttentionTarget::from_registry_id(&id), Some(target));
    assert_eq!(
        AttentionTarget::from_registry_id(r#"attention:{"threadId":"t","kind":"thread"}"#),
        None
    );
    assert_eq!(
        AttentionTarget::from_registry_id(r#"attention:{"kind":"thread","threadId":""}"#),
        None
    );
    assert_eq!(AttentionTarget::from_registry_id("sidebarPins"), None);
}

#[test]
fn tabs_resolve_to_the_root_and_cycles_are_bounded() {
    let chats = vec![
        chat("root", None, None),
        chat("self", Some("self"), None),
        chat("tab", Some("root"), None),
        chat("worker", None, Some("tab")),
        chat("a", Some("b"), None),
        chat("b", Some("a"), None),
    ];
    assert_eq!(thread_root("tab", &chats), Some("root"));
    assert_eq!(thread_root("self", &chats), Some("self"));
    // Parent ancestry is a different relation from tabs.
    assert_eq!(thread_root("worker", &chats), Some("worker"));
    assert_eq!(thread_root("a", &chats), None);
    assert_eq!(thread_root("missing", &chats), None);
    let entries = [entry(AttentionTarget::thread("root"), settled("s"))];
    let view = AttentionView {
        chats: &chats,
        zappers: &[],
        entries: &entries,
        bindings: &[],
        sessions: &[],
    };
    assert!(view.quiet("tab", ts(0)));
    assert!(
        view.quiet("worker", ts(0)),
        "children inherit the parent's quiet state"
    );
    assert!(!view.quiet("a", ts(0)), "a broken graph terminates");
    assert_eq!(view.target("tab"), Some(AttentionTarget::thread("root")));
    assert_eq!(view.target("a"), None);
}

#[test]
fn captain_target_is_stable_across_fresh_conversations_and_covers_members() {
    let chats = vec![
        chat("zapper-z-2", None, None),
        chat("zapper-z-1", None, None),
        chat("captain-tab", Some("zapper-z-1"), None),
        chat("zapper-worker-a", None, None),
        chat("worker-tab", Some("zapper-worker-a"), None),
        chat("plain", None, None),
    ];
    let zappers = [zapper(
        "z",
        "zapper-z-2",
        &["zapper-z-1"],
        &["zapper-worker-a"],
    )];
    let captain = AttentionTarget::Zapper {
        home_device_id: "home".into(),
        zapper_id: "z".into(),
    };
    let entries = [entry(captain.clone(), settled("s"))];
    let view = AttentionView {
        chats: &chats,
        zappers: &zappers,
        entries: &entries,
        bindings: &[],
        sessions: &[],
    };
    for id in ["zapper-z-2", "zapper-z-1", "captain-tab"] {
        assert_eq!(view.target(id), Some(captain.clone()), "{id}");
    }
    assert_eq!(
        view.target("worker-tab"),
        Some(AttentionTarget::thread("zapper-worker-a"))
    );
    for id in ["zapper-z-2", "captain-tab", "zapper-worker-a", "worker-tab"] {
        assert_eq!(view.quiet_source(id, ts(0)), Some(captain.clone()), "{id}");
    }
    assert!(!view.quiet("plain", ts(0)));
    // A per-worker choice in Expanded stays distinct from its captain.
    let entries = [entry(
        AttentionTarget::thread("zapper-worker-a"),
        settled("w"),
    )];
    let view = AttentionView {
        entries: &entries,
        ..view
    };
    assert!(view.quiet("worker-tab", ts(0)));
    assert!(!view.quiet("zapper-z-2", ts(0)));
}

#[test]
fn workers_keep_rows_and_alerts_and_children_stay_silent() {
    let chats = vec![
        chat("zapper-z-1", None, None),
        chat("zapper-worker-a", None, None),
        chat("plain", None, None),
        chat("side", None, Some("plain")),
        chat(
            &format!("{}x", crate::voice::ORCHESTRATOR_CHAT_PREFIX),
            None,
            None,
        ),
    ];
    let zappers = [zapper("z", "zapper-z-1", &[], &["zapper-worker-a"])];
    let view = AttentionView {
        chats: &chats,
        zappers: &zappers,
        entries: &[],
        bindings: &[],
        sessions: &[],
    };
    let now = ts(0);
    // Workers keep their rows and alerts; only explicit quiet policies hide them.
    assert!(view.sidebar_row("zapper-worker-a", now));
    assert!(view.alerts("zapper-worker-a", now));
    {
        assert!(view.alerts("zapper-z-1", now));
        assert!(view.alerts("plain", now));
        assert!(
            !view.alerts("side", now),
            "children never alert in either mode"
        );
        assert!(
            !view.alerts(&chats[4].id, now),
            "voice orchestrators never alert"
        );
        assert!(!view.alerts("missing", now));
    }
}

#[test]
fn next_deadline_ignores_settled_and_expired_entries() {
    let now = ts(100);
    let entries = [
        entry(AttentionTarget::thread("a"), settled("s")),
        entry(
            AttentionTarget::thread("b"),
            AttentionPolicy::Snoozed {
                change_id: "b".into(),
                until: ts(50),
                since: None,
            },
        ),
        entry(
            AttentionTarget::thread("c"),
            AttentionPolicy::Snoozed {
                change_id: "c".into(),
                until: ts(500),
                since: None,
            },
        ),
        entry(
            AttentionTarget::CloudWorkspace {
                workspace_id: "w".into(),
            },
            AttentionPolicy::Snoozed {
                change_id: "w".into(),
                until: ts(300),
                since: None,
            },
        ),
    ];
    assert_eq!(next_deadline(&entries, now), Some(ts(300)));
    assert!(cloud_workspace_quiet(&entries, "w", now));
    assert!(!cloud_workspace_quiet(&entries, "w", ts(300)));
    assert!(!cloud_workspace_quiet(&entries, "other", now));
}

#[test]
fn stored_captain_target_matches_only_its_own_coordinator_ids() {
    let target = AttentionTarget::Zapper {
        home_device_id: "d".into(),
        zapper_id: "z-1".into(),
    };
    let entries = [entry(target.clone(), settled("s"))];
    assert_eq!(
        stored_captain_target(&chat("zapper-z-1-3", None, None), &entries),
        Some(&target)
    );
    for id in [
        "zapper-z-1",
        "zapper-z-1-3x",
        "zapper-z-13",
        "zapper-worker-z-1-3",
        "plain",
    ] {
        assert_eq!(
            stored_captain_target(&chat(id, None, None), &entries),
            None,
            "{id}"
        );
    }
    let mut elsewhere = chat("zapper-z-1-3", None, None);
    elsewhere.device_id = "other".into();
    assert_eq!(stored_captain_target(&elsewhere, &entries), None);
}

#[test]
fn archived_conversations_never_alert_in_either_mode() {
    let mut archived = chat("old", None, None);
    archived.archived = true;
    let mut archived_root = chat("archived-root", None, None);
    archived_root.archived = true;
    let chats = vec![
        archived,
        archived_root,
        chat("archived-tab", Some("archived-root"), None),
        chat("live", None, None),
    ];
    {
        let view = AttentionView {
            chats: &chats,
            zappers: &[],
            entries: &[],
            bindings: &[],
            sessions: &[],
        };
        assert!(!view.alerts("old", ts(0)));
        assert!(!view.alerts("archived-tab", ts(0)));
        assert!(view.alerts("live", ts(0)));
    }
}

/// The captain's home is offline (no catalog): its coordinator conversation
/// and remote workers still resolve to the stored/bound captain, stay quiet
/// and silent, and are never repurposed as thread targets.
#[test]
fn remote_captain_and_workers_resolve_without_the_home_catalog() {
    let captain = AttentionTarget::Zapper {
        home_device_id: "d".into(),
        zapper_id: "z".into(),
    };
    let chats = vec![
        chat("zapper-z-4", None, None),
        chat("zot-z-1", None, None),
        chat("zapper-worker-c1", None, None),
        chat("adopted", None, None),
        chat("adopted-tab", Some("adopted"), None),
        chat("zapper-q-1", None, None),
    ];
    let entries = [entry(captain.clone(), settled("s"))];
    let view = AttentionView {
        chats: &chats,
        zappers: &[],
        entries: &entries,
        bindings: &[],
        sessions: &[],
    };
    // Coordinator conversations (current and legacy ids) match the stored
    // policy by id and home device.
    for id in ["zapper-z-4", "zot-z-1"] {
        assert_eq!(view.target(id), Some(captain.clone()), "{id}");
        assert_eq!(view.quiet_source(id, ts(0)), Some(captain.clone()), "{id}");
        assert!(!view.alerts(id, ts(0)), "{id}");
        assert!(!view.sidebar_row(id, ts(0)), "{id}");
        assert_eq!(view.own_state(id, ts(0)), AttentionState::Settled);
    }
    // Without a binding a worker is not guessed into the captain.
    assert!(!view.quiet("adopted", ts(0)));
    // A coordinator of an unknown captain is never a thread target.
    assert_eq!(view.target("zapper-q-1"), None);

    let bindings = [
        ZapperBinding {
            chat_id: "zapper-worker-c1".into(),
            home_device_id: "d".into(),
            zapper_id: "z".into(),
            role: ZapperRole::Worker,
        },
        ZapperBinding {
            chat_id: "adopted".into(),
            home_device_id: "d".into(),
            zapper_id: "z".into(),
            role: ZapperRole::Worker,
        },
        ZapperBinding {
            chat_id: "zapper-q-1".into(),
            home_device_id: "d".into(),
            zapper_id: "q".into(),
            role: ZapperRole::Captain,
        },
    ];
    let bound = AttentionView {
        bindings: &bindings,
        ..view
    };
    for id in ["zapper-worker-c1", "adopted", "adopted-tab"] {
        assert_eq!(bound.quiet_source(id, ts(0)), Some(captain.clone()), "{id}");
        assert!(!bound.alerts(id, ts(0)), "{id}");
        assert!(bound.is_worker(id), "{id}");
    }
    // An adopted worker's own Snooze/Settle still targets its thread.
    assert_eq!(
        bound.target("adopted-tab"),
        Some(AttentionTarget::thread("adopted"))
    );
    assert_eq!(
        bound.target("zapper-q-1"),
        Some(AttentionTarget::Zapper {
            home_device_id: "d".into(),
            zapper_id: "q".into()
        })
    );
    // Without a quiet captain, bound workers keep their rows and alerts.
    let active = AttentionView {
        entries: &[],
        ..bound
    };
    assert!(active.sidebar_row("adopted-tab", ts(0)));
    assert!(active.alerts("adopted", ts(0)));
}

#[test]
fn home_bindings_cover_coordinators_workers_and_issue_threads() {
    let mut z = zapper("z", "zapper-z-2", &["zapper-z-1"], &["zapper-worker-a"]);
    z.issues = serde_json::from_value(json!([{
        "id": "i1", "number": 1,
        "details": {"title": "t", "description": "", "dueDate": null},
        "createdAt": 0, "updatedAt": 0,
        "threads": ["zapper-worker-old", "zapper-worker-a"],
        "pullRequests": [], "activity": [],
    }]))
    .expect("issue fixture");
    let elsewhere = zapper("y", "zapper-y-1", &[], &[]);
    let mut elsewhere = elsewhere;
    elsewhere.config.home_device_id = "other".into();
    let bindings = home_bindings(&[z, elsewhere], "home");
    let roles: Vec<_> = bindings
        .iter()
        .map(|b| (b.chat_id.as_str(), b.role))
        .collect();
    assert!(roles.contains(&("zapper-z-2", ZapperRole::Captain)));
    assert!(roles.contains(&("zapper-z-1", ZapperRole::Captain)));
    assert!(roles.contains(&("zapper-worker-a", ZapperRole::Worker)));
    assert!(roles.contains(&("zapper-worker-old", ZapperRole::Worker)));
    assert!(!roles.iter().any(|(id, _)| id.starts_with("zapper-y")));
    assert_eq!(
        bindings
            .iter()
            .filter(|b| b.chat_id == "zapper-worker-a")
            .count(),
        1
    );
    assert!(
        bindings
            .iter()
            .all(|b| b.zapper_id == "z" && b.home_device_id == "home")
    );
}

#[test]
fn timer_delay_is_clamped_and_never_negative() {
    let now = ts(1_000);
    assert_eq!(
        timer_delay(now - chrono::Duration::hours(1), now),
        std::time::Duration::ZERO
    );
    assert_eq!(
        timer_delay(now + chrono::Duration::seconds(5), now),
        std::time::Duration::from_secs(5)
    );
    // 30 days and years ahead: one bounded re-arm, no overflow.
    assert_eq!(
        timer_delay(now + chrono::Duration::days(30), now),
        MAX_TIMER_DELAY
    );
    assert_eq!(timer_delay(DateTime::<Utc>::MAX_UTC, now), MAX_TIMER_DELAY);
    assert!(
        std::time::Instant::now()
            .checked_add(MAX_TIMER_DELAY)
            .is_some()
    );
}

#[test]
fn alert_gate_generation_tracks_every_policy_that_can_silence_a_chat() {
    let chats = vec![
        chat("zapper-z-1", None, None),
        chat("zapper-worker-a", None, None),
        chat("plain", None, None),
    ];
    let zappers = [zapper("z", "zapper-z-1", &[], &["zapper-worker-a"])];
    let captain = AttentionTarget::zapper(&zappers[0]);
    let view = |entries: &'static [AttentionEntry]| AttentionView {
        chats: Box::leak(chats.clone().into_boxed_slice()),
        zappers: Box::leak(zappers.clone().to_vec().into_boxed_slice()),
        entries,
        bindings: &[],
        sessions: &[],
    };
    let leak =
        |e: Vec<AttentionEntry>| -> &'static [AttentionEntry] { Box::leak(e.into_boxed_slice()) };
    let now = ts(100);
    let none = view(&[]);
    let snoozed = view(leak(vec![entry(
        captain.clone(),
        AttentionPolicy::Snoozed {
            change_id: "s".into(),
            until: ts(200),
            since: None,
        },
    )]));
    let reopened = view(leak(vec![entry(
        captain.clone(),
        AttentionPolicy::Active {
            change_id: "r".into(),
        },
    )]));
    // A worker's gate follows its captain's policy.
    let quiet = snoozed.alert_gate("zapper-worker-a", now);
    assert!(!quiet.allowed);
    let open = reopened.alert_gate("zapper-worker-a", now);
    assert!(open.allowed && open.generation != none.alert_gate("zapper-worker-a", now).generation);
    // Expiry changes the generation without any write.
    let expired = snoozed.alert_gate("zapper-worker-a", ts(300));
    assert!(expired.allowed && expired.generation != quiet.generation);
    // Unrelated policies leave other chats' gates alone.
    assert_eq!(
        snoozed.alert_gate("plain", now),
        none.alert_gate("plain", now)
    );
}

#[test]
fn an_old_expired_worker_snooze_never_backdates_the_cutoff_when_its_captain_reopens() {
    use crate::notifications::{NotificationBaselines, NotificationSound};
    let chats = vec![
        chat("zapper-z-1", None, None),
        chat("zapper-worker-a", None, None),
    ];
    let zappers = [zapper("z", "zapper-z-1", &[], &["zapper-worker-a"])];
    let captain = AttentionTarget::zapper(&zappers[0]);
    let worker = AttentionTarget::thread("zapper-worker-a");
    // The worker's own snooze ended at 100; its captain is settled.
    let old_snooze = entry(
        worker,
        AttentionPolicy::Snoozed {
            change_id: "w".into(),
            until: ts(100),
            since: None,
        },
    );
    let settled_entries = vec![old_snooze.clone(), entry(captain.clone(), settled("c"))];
    let reopened_entries = vec![
        old_snooze,
        entry(
            captain,
            AttentionPolicy::Active {
                change_id: "r".into(),
            },
        ),
    ];
    let view = |entries| AttentionView {
        chats: &chats,
        zappers: &zappers,
        entries,
        bindings: &[],
        sessions: &[],
    };
    let session = |turn: Option<&str>, completed: Option<i64>, updated: i64| {
        let mut s: crate::Session = serde_json::from_value(json!({
            "chatId": "zapper-worker-a", "deviceId": "home", "status": "idle",
            "startedAt": null, "updatedAt": ts(updated),
        }))
        .unwrap();
        s.last_completed_turn = turn.map(str::to_owned);
        s.last_completed_turn_at = completed.map(ts);
        s
    };
    let observe = |b: &mut NotificationBaselines, entries, row: &crate::Session, now: i64| {
        b.observe(
            "zapper-worker-a",
            crate::notifications::SessionNotificationState::new(row, ts(now)),
            view(entries).alert_gate("zapper-worker-a", ts(now)),
            false,
            ts(now),
        )
    };
    let mut b = NotificationBaselines::default();
    assert_eq!(
        observe(&mut b, &settled_entries, &session(None, None, 50), 50),
        None
    );
    // The captain reopens at 300; the gate carries the worker's old deadline.
    let gate = view(&reopened_entries).alert_gate("zapper-worker-a", ts(300));
    assert!(gate.allowed && gate.since == Some(ts(100)));
    assert_eq!(
        observe(&mut b, &reopened_entries, &session(None, None, 290), 300),
        None
    );
    // A completion from 200 (captain still settled, after the old deadline)
    // arrives late: silent.
    assert_eq!(
        observe(
            &mut b,
            &reopened_entries,
            &session(Some("quiet"), Some(200), 305),
            306
        ),
        None
    );
    // A genuine completion after the reopen cues.
    assert_eq!(
        observe(
            &mut b,
            &reopened_entries,
            &session(Some("new"), Some(320), 320),
            321
        ),
        Some(NotificationSound::Done)
    );
    // The same delayed frame with no observation at the reopen: still silent
    // (policies changed, so the cutoff is the observation, not 100).
    let mut b = NotificationBaselines::default();
    observe(&mut b, &settled_entries, &session(None, None, 50), 50);
    assert_eq!(
        observe(
            &mut b,
            &reopened_entries,
            &session(Some("quiet"), Some(200), 305),
            306
        ),
        None
    );
}

fn session(chat_id: &str, urgent_at: Option<DateTime<Utc>>) -> Session {
    serde_json::from_value(json!({
        "chatId": chat_id, "deviceId": "d", "status": "awaitingInput",
        "startedAt": null, "updatedAt": "2026-01-01T00:00:00Z",
    }))
    .map(|s: Session| Session {
        last_urgent_at: urgent_at,
        ..s
    })
    .expect("session fixture")
}

/// A question, approval or failure that began after the snooze wakes it
/// early (derived, nothing written); one already pending when snoozed, a
/// routine completion, or another thread's question does not.
#[test]
fn new_urgent_events_wake_a_snooze_but_existing_questions_stay_parked() {
    let chats = vec![
        chat("root", None, None),
        chat("tab", Some("root"), None),
        chat("other", None, None),
        chat("zapper-z-1", None, None),
        chat("zapper-worker-a", None, None),
    ];
    let zappers = [zapper("z", "zapper-z-1", &[], &["zapper-worker-a"])];
    let snooze = |since| AttentionPolicy::Snoozed {
        change_id: "s".into(),
        until: ts(10_000),
        since,
    };
    let captain = AttentionTarget::Zapper {
        home_device_id: "home".into(),
        zapper_id: "z".into(),
    };
    let entries = vec![
        entry(AttentionTarget::thread("root"), snooze(Some(ts(100)))),
        entry(captain.clone(), snooze(Some(ts(100)))),
    ];
    let now = ts(500);
    let view = |sessions: &'static [Session]| AttentionView {
        chats: Box::leak(chats.clone().into_boxed_slice()),
        zappers: Box::leak(zappers.clone().to_vec().into_boxed_slice()),
        entries: Box::leak(entries.clone().into_boxed_slice()),
        bindings: &[],
        sessions,
    };
    let leak = |list: Vec<Session>| -> &'static [Session] { Box::leak(list.into_boxed_slice()) };
    // Pending before the snooze: still parked.
    let parked = view(leak(vec![session("tab", Some(ts(50)))]));
    assert!(parked.quiet("root", now));
    assert!(!parked.sidebar_row("tab", now));
    // Another thread's question doesn't wake this one.
    assert!(view(leak(vec![session("other", Some(ts(200)))])).quiet("root", now));
    // A new question on any tab wakes the thread (and alerts).
    let woke = view(leak(vec![session("tab", Some(ts(200)))]));
    assert!(!woke.quiet("root", now));
    assert_eq!(woke.own_state("tab", now), AttentionState::Active);
    assert!(woke.alerts("root", now));
    let gate = woke.alert_gate("root", now);
    // Inclusive cutoff at the waking event: a completion at 200 is suppressed,
    // the waking event at 200 still cues (happened_before uses strict `<`).
    assert_eq!(gate.since, Some(ts(200)));
    // The waking event, not the snooze choice, decides; policies are unchanged.
    assert_eq!(gate.policies, parked.alert_gate("root", now).policies);
    assert_ne!(gate.generation, parked.alert_gate("root", now).generation);
    // A worker's new question wakes its snoozed captain.
    let worker = view(leak(vec![session("zapper-worker-a", Some(ts(300)))]));
    assert!(!worker.quiet("zapper-z-1", now));
    // A snooze from an older client (no start time) only ends at its deadline.
    let legacy = AttentionView {
        entries: Box::leak(
            vec![entry(AttentionTarget::thread("root"), snooze(None))].into_boxed_slice(),
        ),
        ..woke
    };
    assert!(legacy.quiet("root", now));
    // A start after the deadline is refused; serde keeps old policies readable.
    assert!(
        validate_policy(
            &AttentionPolicy::Snoozed {
                change_id: "x".into(),
                until: ts(1),
                since: Some(ts(2)),
            },
            ts(0)
        )
        .is_err()
    );
    let old: AttentionPolicy = serde_json::from_value(
        json!({"mode":"snoozed","changeId":"o","until":"2026-01-01T00:00:00Z"}),
    )
    .unwrap();
    assert!(matches!(old, AttentionPolicy::Snoozed { since: None, .. }));
}

/// The public schema must agree with Serde: `expectedChangeId` is present
/// (omission is refused) and may be null (the first change to a target) or
/// a string.
#[test]
fn change_schema_requires_a_nullable_expected_change_id() {
    let schema = change_schema();
    let required: Vec<&str> = schema["required"]
        .as_array()
        .expect("required list")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(required.contains(&"expectedChangeId"), "{schema}");
    assert_eq!(
        schema["properties"]["expectedChangeId"],
        json!({"type": ["string", "null"]}),
        "{schema}"
    );
    // Serde accepts exactly what the schema states.
    let base = json!({"target": {"kind":"thread","threadId":"t"}, "policy": {"mode":"settled","changeId":"c"}});
    for (value, ok) in [
        (Some(json!(null)), true),
        (Some(json!("a")), true),
        (Some(json!(1)), false),
        (None, false),
    ] {
        let mut change = base.clone();
        if let Some(value) = value {
            change["expectedChangeId"] = value;
        }
        assert_eq!(
            serde_json::from_value::<AttentionChange>(change.clone()).is_ok(),
            ok,
            "{change}"
        );
    }
}

fn leak<T>(list: Vec<T>) -> &'static [T] {
    Box::leak(list.into_boxed_slice())
}

/// A second question after a wake (the gate stays open, only its cutoff
/// moves) still requests input.
#[test]
fn repeated_urgent_events_under_an_open_gate_keep_cueing() {
    use crate::notifications::{
        NotificationBaselines, NotificationSound, SessionNotificationState,
    };
    let chats = leak(vec![chat("root", None, None)]);
    let entries = leak(vec![entry(
        AttentionTarget::thread("root"),
        AttentionPolicy::Snoozed {
            change_id: "s".into(),
            until: ts(10_000),
            since: Some(ts(10)),
        },
    )]);
    let row = |status: &str, urgent: i64, updated: i64| {
        let mut s: Session = serde_json::from_value(json!({
            "chatId": "root", "deviceId": "d", "status": status,
            "startedAt": null, "updatedAt": ts(updated),
        }))
        .unwrap();
        s.last_urgent_at = Some(ts(urgent));
        s
    };
    let mut b = NotificationBaselines::default();
    let mut see = |s: Session, now: i64| {
        let view = AttentionView {
            chats,
            zappers: &[],
            entries,
            bindings: &[],
            sessions: leak(vec![s.clone()]),
        };
        b.observe(
            "root",
            SessionNotificationState::new(&s, ts(now)),
            view.alert_gate("root", ts(now)),
            false,
            ts(now),
        )
    };
    // A question pending before the snooze choice (10) stays parked.
    assert_eq!(see(row("working", 5, 50), 50), None);
    // The first new question wakes the snooze and cues.
    assert_eq!(
        see(row("awaitingInput", 100, 100), 101),
        Some(NotificationSound::Request)
    );
    assert_eq!(see(row("working", 100, 110), 111), None);
    // The second one moves the cutoff only: it cues too.
    assert_eq!(
        see(row("awaitingInput", 120, 120), 121),
        Some(NotificationSound::Request)
    );
    assert_eq!(see(row("working", 120, 130), 131), None);
    assert_eq!(
        see(row("errored", 140, 140), 141),
        Some(NotificationSound::Attention)
    );
}

/// A snooze expiry (or an early wake) seeds the baseline at its cutoff: a
/// completion before the cutoff stays quiet, one after it cues.
#[test]
fn expiry_keeps_normal_completion_cutoffs() {
    use crate::notifications::{
        NotificationBaselines, NotificationSound as Sound, SessionNotificationState,
    };
    let chats = [chat("root", None, None)];
    let entries = [entry(
        AttentionTarget::thread("root"),
        AttentionPolicy::Snoozed {
            change_id: "s".into(),
            until: ts(100),
            since: Some(ts(10)),
        },
    )];
    let observe = |b: &mut NotificationBaselines, completed: Option<i64>, now| {
        let mut s = session("root", None);
        s.status = crate::SessionStatus::Idle;
        s.updated_at = ts(now);
        s.last_completed_turn = completed.map(|v| format!("turn-{v}"));
        s.last_completed_turn_at = completed.map(ts);
        let sessions = [s.clone()];
        let v = AttentionView {
            chats: &chats,
            zappers: &[],
            entries: &entries,
            bindings: &[],
            sessions: &sessions,
        };
        b.observe(
            "root",
            SessionNotificationState::new(&s, ts(now)),
            v.alert_gate("root", ts(now)),
            false,
            ts(now),
        )
    };
    // Snooze expires at 100: a completion before expiry stays quiet, one after cues.
    let mut b = NotificationBaselines::default();
    assert_eq!(observe(&mut b, None, 50), None);
    assert_eq!(observe(&mut b, Some(99), 105), None);
    assert_eq!(observe(&mut b, Some(110), 111), Some(Sound::Done));
    let mut b = NotificationBaselines::default();
    observe(&mut b, None, 50);
    assert_eq!(observe(&mut b, Some(104), 105), Some(Sound::Done));
}
