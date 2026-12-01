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
        seen_urgent: None,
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
        seen_urgent: None,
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
        seen_urgent: None,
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
                seen_urgent: None,
            },
        ),
        entry(
            AttentionTarget::thread("c"),
            AttentionPolicy::Snoozed {
                change_id: "c".into(),
                until: ts(500),
                since: None,
                seen_urgent: None,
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
                seen_urgent: None,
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
            seen_urgent: None,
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
            seen_urgent: None,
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
        seen_urgent: None,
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
    assert_eq!(
        gate.since,
        Some(ts(200) - chrono::TimeDelta::milliseconds(1))
    );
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
                seen_urgent: None,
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

fn host_session(chat_id: &str, host: &str, urgent_at: Option<DateTime<Utc>>) -> Session {
    Session {
        device_id: host.into(),
        ..session(chat_id, urgent_at)
    }
}

fn seen(
    hosts: &[(&str, Option<DateTime<Utc>>)],
) -> Option<BTreeMap<String, Option<DateTime<Utc>>>> {
    Some(hosts.iter().map(|(h, at)| ((*h).to_owned(), *at)).collect())
}

fn snooze_seen(
    until: DateTime<Utc>,
    since: Option<DateTime<Utc>>,
    seen_urgent: Option<BTreeMap<String, Option<DateTime<Utc>>>>,
) -> AttentionPolicy {
    AttentionPolicy::Snoozed {
        change_id: "s".into(),
        until,
        since,
        seen_urgent,
    }
}

fn leak<T>(list: Vec<T>) -> &'static [T] {
    Box::leak(list.into_boxed_slice())
}

/// The choosing client's clock never orders a host's urgent events: each
/// host's marker is compared with the chooser's watermark for that host.
#[test]
fn snooze_wakes_by_per_host_watermarks_whatever_the_client_clock() {
    let chats = leak(vec![
        chat("root", None, None),
        chat("tab", Some("root"), None),
    ]);
    let view = |policy: AttentionPolicy, sessions: Vec<Session>| AttentionView {
        chats,
        zappers: &[],
        entries: leak(vec![entry(AttentionTarget::thread("root"), policy)]),
        bindings: &[],
        sessions: leak(sessions),
    };
    let now = ts(50);
    let until = ts(10_000);
    // Client clock 60 s ahead of the host: chosen at host time 100, stamped
    // 160. A question at host time 110 is new and wakes the snooze.
    let ahead = snooze_seen(until, Some(ts(160)), seen(&[("h", Some(ts(90)))]));
    let asked = vec![host_session("tab", "h", Some(ts(110)))];
    assert!(!view(ahead.clone(), asked.clone()).quiet("root", now));
    // (Comparing the client stamp, as before, kept it parked.)
    let clock_only = snooze_seen(until, Some(ts(160)), None);
    assert!(view(clock_only, asked).quiet("root", now));
    // Client clock behind: a question pending at host time 100 that the
    // chooser had seen (stamped 40) stays parked.
    let behind = snooze_seen(until, Some(ts(40)), seen(&[("h", Some(ts(100)))]));
    let pending = vec![host_session("tab", "h", Some(ts(100)))];
    assert!(view(behind.clone(), pending.clone()).quiet("root", now));
    let clock_only = snooze_seen(until, Some(ts(40)), None);
    assert!(!view(clock_only, pending).quiet("root", now));
    // The same marker at a finer precision is the same event.
    let fine = ts(100) + chrono::TimeDelta::nanoseconds(400_000);
    assert!(view(behind.clone(), vec![host_session("tab", "h", Some(fine))]).quiet("root", now));
    // A host the chooser saw without any marker: any marker there is new.
    let unmarked = snooze_seen(until, Some(ts(9_000)), seen(&[("h", None)]));
    assert!(!view(unmarked, vec![host_session("tab", "h", Some(ts(5)))]).quiet("root", now));
    // A host the chooser had seen nothing from (newly attached, its clock far
    // behind the chooser's) is unseen: its question wakes the snooze, whatever
    // a client-clock stamp on the policy says.
    let unfamiliar = snooze_seen(until, Some(ts(9_000)), seen(&[("h", Some(ts(90)))]));
    assert!(!view(unfamiliar, vec![host_session("tab", "x", Some(ts(3)))]).quiet("root", now));
    // An empty record (the chooser saw no host) is still the new contract.
    let nothing_seen = snooze_seen(until, Some(ts(9_000)), seen(&[]));
    assert!(!view(nothing_seen, vec![host_session("tab", "x", Some(ts(3)))]).quiet("root", now));
    // Neither ordering input: the snooze ends only at its deadline.
    assert!(
        view(
            snooze_seen(until, None, None),
            vec![host_session("tab", "h", Some(ts(110)))]
        )
        .quiet("root", now)
    );
}

/// A captain's members can live on several hosts (and a cloud host); each
/// member is ordered against its own host's watermark.
#[test]
fn captain_wake_orders_each_member_by_its_own_host() {
    let chats = leak(vec![
        chat("zapper-z-1", None, None),
        chat("zapper-worker-a", None, None),
        chat("zapper-worker-b", None, None),
    ]);
    let zappers = leak(vec![zapper(
        "z",
        "zapper-z-1",
        &[],
        &["zapper-worker-a", "zapper-worker-b"],
    )]);
    let captain = AttentionTarget::zapper(&zappers[0]);
    // Home's clock reads ~1000, the worker host's ~10 when the choice is made.
    let policy = snooze_seen(
        ts(100_000),
        Some(ts(1_000)),
        seen(&[("home", Some(ts(990))), ("w", Some(ts(8)))]),
    );
    let view = |sessions: Vec<Session>| AttentionView {
        chats,
        zappers,
        entries: leak(vec![entry(captain.clone(), policy.clone())]),
        bindings: &[],
        sessions: leak(sessions),
    };
    let now = ts(2_000);
    let parked = view(vec![
        host_session("zapper-z-1", "home", Some(ts(990))),
        host_session("zapper-worker-a", "w", Some(ts(8))),
    ]);
    assert!(parked.quiet("zapper-worker-b", now));
    // A new worker question on the slow host wakes the captain.
    let woke = view(vec![
        host_session("zapper-z-1", "home", Some(ts(990))),
        host_session("zapper-worker-b", "w", Some(ts(12))),
    ]);
    assert!(!woke.quiet("zapper-z-1", now));
    assert_eq!(woke.woken(&captain, &policy), Some(ts(12)));
}

#[test]
fn choices_capture_per_host_watermarks_once() {
    let fine = ts(100) + chrono::TimeDelta::nanoseconds(400_000);
    let sessions = vec![
        host_session("a", "h", Some(ts(50))),
        host_session("b", "h", Some(fine)),
        host_session("c", "quiet-host", None),
        host_session("d", "bad host!", Some(ts(70))),
    ];
    let policy = AttentionRequest::Snoozed(ts(500)).into_policy("s".into(), &sessions);
    // The exact deadline, the observed markers, and no client-clock stamp.
    assert_eq!(
        policy,
        snooze_seen(
            ts(500),
            None,
            seen(&[("h", Some(ts(100))), ("quiet-host", None)])
        )
    );
    assert!(validate_policy(&policy, ts(10)).is_ok());
    // It round-trips exactly, so a retry is the identical value.
    let wire = serde_json::to_value(&policy).unwrap();
    assert_eq!(
        wire["seenUrgent"],
        json!({"h": "1970-01-01T00:01:40Z", "quiet-host": null})
    );
    assert_eq!(
        serde_json::from_value::<AttentionPolicy>(wire).unwrap(),
        policy
    );
    assert_eq!(
        AttentionRequest::Settled.into_policy("t".into(), &sessions),
        settled("t")
    );
    // Only the shape of other hosts' markers is validated.
    let bad = snooze_seen(ts(500), None, seen(&[("bad host!", None)]));
    assert!(validate_policy(&bad, ts(10)).is_err());
    let many: Vec<Session> = (0..MAX_SEEN_URGENT_HOSTS + 5)
        .map(|i| host_session("x", &format!("h{i}"), (i > 4).then(|| ts(i as i64))))
        .collect();
    let capped = seen_urgent(&many);
    assert_eq!(capped.len(), MAX_SEEN_URGENT_HOSTS);
    assert!(
        capped.values().all(Option::is_some),
        "unmarked hosts drop first"
    );
    let too_many = snooze_seen(
        ts(500),
        None,
        Some(
            (0..=MAX_SEEN_URGENT_HOSTS)
                .map(|i| (format!("h{i}"), None))
                .collect(),
        ),
    );
    assert!(validate_policy(&too_many, ts(10)).is_err());
}

/// A wake before the deadline stays the cutoff when the gate is first
/// observed after the deadline; the latest boundary wins across policies.
#[test]
fn alert_gate_keeps_an_early_wake_after_the_deadline_passes() {
    use crate::notifications::{
        NotificationBaselines, NotificationSound, SessionNotificationState,
    };
    let chats = leak(vec![chat("root", None, None)]);
    let woke_at = ts(100);
    let snooze = snooze_seen(ts(200), Some(ts(10)), seen(&[("d", None)]));
    let entries = leak(vec![entry(AttentionTarget::thread("root"), snooze)]);
    let view = |sessions: Vec<Session>| AttentionView {
        chats,
        zappers: &[],
        entries,
        bindings: &[],
        sessions: leak(sessions),
    };
    let row = |status: &str,
               urgent: Option<i64>,
               turn: Option<&str>,
               completed: Option<i64>,
               updated: i64| {
        let mut s: Session = serde_json::from_value(json!({
            "chatId": "root", "deviceId": "d", "status": status,
            "startedAt": null, "updatedAt": ts(updated),
        }))
        .unwrap();
        s.last_urgent_at = urgent.map(ts);
        s.last_completed_turn = turn.map(str::to_owned);
        s.last_completed_turn_at = completed.map(ts);
        s
    };
    let before = woke_at - chrono::TimeDelta::milliseconds(1);
    // Woken at 100, deadline 200: the boundary is the wake, before and after expiry.
    let woken = view(vec![row("idle", Some(100), None, None, 150)]);
    assert_eq!(woken.alert_gate("root", ts(150)).since, Some(before));
    assert_eq!(woken.alert_gate("root", ts(210)).since, Some(before));
    // An urgent event after the deadline is not a wake: the deadline bounds.
    let late = view(vec![row("idle", Some(250), None, None, 250)]);
    assert_eq!(late.alert_gate("root", ts(260)).since, Some(ts(200)));
    // First observation after expiry: the completion at 150 (after the wake,
    // before the deadline) still cues.
    let mut b = NotificationBaselines::default();
    let quiet_row = row("working", None, None, None, 50);
    let parked = view(vec![quiet_row.clone()]);
    b.observe(
        "root",
        SessionNotificationState::new(&quiet_row, ts(50)),
        parked.alert_gate("root", ts(50)),
        false,
        ts(50),
    );
    let done = row("idle", Some(100), Some("t"), Some(150), 205);
    assert_eq!(
        b.observe(
            "root",
            SessionNotificationState::new(&done, ts(210)),
            view(vec![done.clone()]).alert_gate("root", ts(210)),
            false,
            ts(210)
        ),
        Some(NotificationSound::Done)
    );
}

/// Several consulted policies: each contributes its own earlier boundary,
/// and the latest of them is the cutoff (the chat was silent until then).
#[test]
fn inherited_policies_combine_to_the_latest_boundary() {
    let chats = leak(vec![
        chat("zapper-z-1", None, None),
        chat("zapper-worker-a", None, None),
    ]);
    let zappers = leak(vec![zapper("z", "zapper-z-1", &[], &["zapper-worker-a"])]);
    let captain = AttentionTarget::zapper(&zappers[0]);
    let worker = AttentionTarget::thread("zapper-worker-a");
    let view = |captain_policy: AttentionPolicy| AttentionView {
        chats,
        zappers,
        entries: leak(vec![
            // The worker's own snooze woke at 100 (deadline 200).
            entry(
                worker.clone(),
                snooze_seen(ts(200), None, seen(&[("d", None)])),
            ),
            entry(captain.clone(), captain_policy),
        ]),
        bindings: &[],
        sessions: leak(vec![session("zapper-worker-a", Some(ts(100)))]),
    };
    // The captain's snooze had seen that question and expired at 150.
    let gate = view(snooze_seen(ts(150), None, seen(&[("d", Some(ts(100)))])))
        .alert_gate("zapper-worker-a", ts(300));
    assert!(gate.allowed);
    assert_eq!(gate.since, Some(ts(150)));
    // Had the captain expired at 50, the worker's wake is the latest.
    let gate = view(snooze_seen(ts(50), None, seen(&[("d", Some(ts(100)))])))
        .alert_gate("zapper-worker-a", ts(300));
    assert_eq!(
        gate.since,
        Some(ts(100) - chrono::TimeDelta::milliseconds(1))
    );
}

/// A second question after a wake (the gate stays open, only its wake time
/// moves) still requests input.
#[test]
fn repeated_urgent_events_under_an_open_gate_keep_cueing() {
    use crate::notifications::{
        NotificationBaselines, NotificationSound, SessionNotificationState,
    };
    let chats = leak(vec![chat("root", None, None)]);
    let entries = leak(vec![entry(
        AttentionTarget::thread("root"),
        snooze_seen(ts(10_000), Some(ts(10)), seen(&[("d", Some(ts(5)))])),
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
    assert_eq!(see(row("working", 5, 50), 50), None);
    // The first new question wakes the snooze and cues.
    assert_eq!(
        see(row("awaitingInput", 100, 100), 101),
        Some(NotificationSound::Request)
    );
    assert_eq!(see(row("working", 100, 110), 111), None);
    // The second one moves the gate's wake time only: it cues too.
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
