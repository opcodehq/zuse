//! RegistryDoc unit tests. The merge cases mirror
//! `edge/src/registry-core.test.ts` — shared vectors; change both together.
//! The typed-API cases mirror `workspace.rs`'s tests so the drop-in claim is
//! tested, not asserted.

use super::*;
use zuse_protocol::{HarnessId, SandboxLevel, SessionStatus};

fn ts(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or(DateTime::UNIX_EPOCH)
}

fn hlc(ms: i64) -> String {
    encode_hlc(ms, 0, "dev-a")
}

fn hlc_by(ms: i64, device: &str) -> String {
    encode_hlc(ms, 0, device)
}

fn upsert(set: &[(&str, Value)], at: i64) -> RowOp {
    RowOp {
        kind: "chats".into(),
        id: "chat-1".into(),
        op: OpKind::Upsert,
        set: Some(
            set.iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        ),
        hlc: hlc(at),
        clocks: None,
    }
}

fn update(set: &[(&str, Value)], hlc: String) -> RowOp {
    RowOp {
        kind: "chats".into(),
        id: "chat-1".into(),
        op: OpKind::Update,
        set: Some(
            set.iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        ),
        hlc,
        clocks: None,
    }
}

fn delete(at: i64) -> RowOp {
    RowOp {
        kind: "chats".into(),
        id: "chat-1".into(),
        op: OpKind::Delete,
        set: None,
        hlc: hlc(at),
        clocks: None,
    }
}

fn applied(row: Option<&RegistryRow>, op: &RowOp) -> RegistryRow {
    let (next, changed) = apply_op(row, op);
    assert!(changed, "expected op to change the row");
    next.expect("row after change")
}

// ── merge semantics (mirror of registry-core.test.ts) ───────────────────────

#[test]
fn hlc_clock_is_monotonic_across_regressions() {
    let mut clock = HlcClock::default();
    let a = clock.next(1_000, "d");
    let b = clock.next(500, "d"); // wall clock went backwards
    let c = clock.next(1_000, "d"); // and stalled
    assert!(b > a);
    assert!(c > b);
}

#[test]
fn field_lww_newer_wins_older_and_ties_lose() {
    let row = applied(
        None,
        &upsert(
            &[("title", json!("hello")), ("archived", json!(false))],
            1000,
        ),
    );
    let (_, changed) = apply_op(Some(&row), &update(&[("title", json!("stale"))], hlc(500)));
    assert!(!changed);
    // Exact replay: strict-> compare makes re-pushes idempotent.
    let (_, changed) = apply_op(
        Some(&row),
        &upsert(
            &[("title", json!("hello")), ("archived", json!(false))],
            1000,
        ),
    );
    assert!(!changed);
    let renamed = applied(
        Some(&row),
        &update(&[("title", json!("renamed"))], hlc_by(2000, "dev-b")),
    );
    assert_eq!(renamed.fields["title"], json!("renamed"));
    assert_eq!(renamed.clocks["archived"], hlc(1000));
}

#[test]
fn delete_only_wins_when_causally_newer() {
    let row = applied(None, &upsert(&[("title", json!("hello"))], 1000));
    let (_, changed) = apply_op(Some(&row), &delete(500));
    assert!(!changed);
    let gone = applied(Some(&row), &delete(2000));
    assert!(gone.deleted);
    assert!(gone.fields.is_empty());
    // Updates never touch tombstones.
    let (_, changed) = apply_op(
        Some(&gone),
        &update(&[("title", json!("ghost"))], hlc(3000)),
    );
    assert!(!changed);
    // Older upsert can't revive; newer revives from ONLY its own fields.
    let (_, changed) = apply_op(Some(&gone), &upsert(&[("title", json!("old"))], 1500));
    assert!(!changed);
    let revived = applied(Some(&gone), &upsert(&[("title", json!("back"))], 4000));
    assert!(!revived.deleted);
    assert_eq!(revived.fields.len(), 1);
    assert_eq!(revived.fields["title"], json!("back"));
}

#[test]
fn wire_shapes_match_the_edge() {
    // The exact JSON the TS side produces/consumes (registry-core.ts).
    let op: RowOp = serde_json::from_value(json!({
        "kind": "chats", "id": "chat-1", "op": "upsert",
        "set": {"title": "hi", "gone": null},
        "hlc": "0000000001000-000000-dev-a",
        "clocks": {"title": "0000000002000-000000-dev-b"}
    }))
    .unwrap();
    assert_eq!(op.op, OpKind::Upsert);
    assert_eq!(op.clock_for("title"), "0000000002000-000000-dev-b");
    assert_eq!(op.clock_for("gone"), "0000000001000-000000-dev-a");
    let row: RegistryRow = serde_json::from_value(json!({
        "kind": "chats", "id": "chat-1", "seq": 7, "deleted": false,
        "fields": {"title": "hi"}, "clocks": {"title": "0000000001000-000000-dev-a"}
    }))
    .unwrap();
    assert_eq!(row.seq, 7);
    let back = serde_json::to_value(&row).unwrap();
    assert_eq!(back["delHlc"], Value::Null); // skipped, not "del_hlc"
    assert!(back.get("del_hlc").is_none());
    let del: RowOp = serde_json::from_value(json!({
        "kind": "chats", "id": "c", "op": "delete", "hlc": "0000000001000-000000-d"
    }))
    .unwrap();
    assert_eq!(del.op, OpKind::Delete);
}

// ── doc lifecycle ───────────────────────────────────────────────────────────

fn device(id: &str, name: &str) -> Device {
    Device {
        id: id.into(),
        name: name.into(),
        platform: "linux".into(),
        last_seen_at: Some(ts(1_000)),
        created_at: Some(ts(500)),
        version: Some("0.1.0".into()),
        cursor_sdk_version: Some("1.0.31".into()),
        capabilities: Vec::new(),
    }
}

fn chat(id: &str, device_id: &str) -> Chat {
    Chat {
        id: id.into(),
        device_id: device_id.into(),
        title: Some("First chat".into()),
        archived: false,
        cwd: Some("/tmp/repo".into()),
        branch: Some("main".into()),
        checkout_id: None,
        source_context: None,
        config: Some(ChatConfig {
            plan: false,
            harness: HarnessId::Mock,
            model: Some("mock-1".into()),
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
        }),
        last_message_preview: None,
        last_message_at: None,
        created_at: ts(2_000),
        harness_session_id: None,
        harness_session_cwd: None,
        parent_chat_id: Some("parent-chat".into()),
        thread_id: None,
        space_id: None,
        last_seen_at: None,
        room_gen: None,
    }
}

fn space(id: &str, device_id: &str, path: &str) -> Space {
    Space {
        id: id.into(),
        device_id: device_id.into(),
        path: path.into(),
        name: None,
        git_detected: false,
        git_checked_at: None,
        checkout_id: None,
        repository_id: None,
        remote_repository: None,
        created_at: ts(1_500),
    }
}

fn session(chat_id: &str, device_id: &str, status: SessionStatus) -> Session {
    Session {
        last_completed_turn_automatic: false,
        last_completed_turn_at: None,
        last_urgent_at: None,
        last_completed_turn: None,
        running_subagents: 0,
        awaiting_input: None,
        background_tasks: Vec::new(),
        notice: None,
        prompt_suggestion: None,
        chat_id: chat_id.into(),
        device_id: device_id.into(),
        status,
        started_at: Some(ts(3_000)),
        updated_at: ts(3_500),
    }
}

/// Stand-in for the server: applies every pushable batch from `docs` to a row
/// table with the SAME merge fn, acks, and broadcasts merged rows to all.
fn server_round(
    server: &mut HashMap<(String, String), RegistryRow>,
    seq: &mut u64,
    docs: &mut [&mut RegistryDoc],
) {
    // Collect each doc's pushable batches first (server applies in order).
    let mut acks: Vec<(usize, String)> = Vec::new();
    let mut touched_all: Vec<RegistryRow> = Vec::new();
    let mut batches: Vec<(usize, PendingBatch)> = Vec::new();
    for (i, doc) in docs.iter_mut().enumerate() {
        for batch in doc.take_pushable() {
            batches.push((i, batch));
        }
    }
    for (i, batch) in batches {
        *seq += 1;
        let mut touched: Vec<RegistryRow> = Vec::new();
        for op in &batch.ops {
            let key = (op.kind.clone(), op.id.clone());
            let (next, changed) = apply_op(server.get(&key), op);
            if let Some(mut next) = next
                && changed
            {
                next.seq = *seq;
                server.insert(key, next.clone());
                touched.retain(|r| !(r.kind == next.kind && r.id == next.id));
                touched.push(next);
            }
        }
        acks.push((i, batch.batch));
        touched_all.extend(touched);
    }
    for doc in docs.iter_mut() {
        let _ = doc.apply_rows(*seq, touched_all.clone());
    }
    for (i, batch) in acks {
        docs[i].ack_batch(&batch, *seq);
    }
}

#[test]
fn own_push_ack_never_advances_the_cursor() {
    // Field incident: on the HTTPS transport, push ran before pull in one
    // cycle — the ack jumped the cursor to OUR batch's seq, and the pull
    // then fetched "since" that jumped cursor, permanently skipping every
    // batch other devices wrote in between (new sessions never appeared in
    // a laptop's sidebar while updates to known rows kept flowing).
    let mut ws = RegistryDoc::new("dev-a");
    ws.apply_state(10, true, 0, Vec::new());
    assert_eq!(ws.cursor(), 10);
    ws.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let batch = ws.take_pushable().pop().expect("pending batch");
    // The server assigns our batch seq 15 — batches 11..=14 belong to peers
    // and have not reached us yet.
    assert!(ws.ack_batch(&batch.batch, 15));
    assert_eq!(
        ws.cursor(),
        10,
        "the next pull must still fetch the peers' batches 11..=14"
    );
    assert_eq!(ws.pending_len(), 0, "the ack still retires the batch");
}

#[test]
fn broadcast_seq_gap_applies_rows_but_holds_the_cursor() {
    let mut ws = RegistryDoc::new("dev-a");
    ws.apply_state(10, true, 0, Vec::new());
    let row = |id: &str, seq: u64| RegistryRow {
        kind: "chats".into(),
        id: id.into(),
        seq,
        deleted: false,
        del_hlc: None,
        fields: [
            ("id".to_owned(), json!(id)),
            ("deviceId".to_owned(), json!("dev-b")),
            ("createdAt".to_owned(), json!(1_000)),
        ]
        .into_iter()
        .collect(),
        clocks: Default::default(),
    };
    // Contiguous broadcast advances.
    assert!(ws.apply_rows(11, vec![row("chat-a", 11)]));
    assert_eq!(ws.cursor(), 11);
    // A GAPPED broadcast (12..=14 were missed) applies its rows but must
    // not advance — the caller resyncs and the reconnect hello backfills.
    assert!(!ws.apply_rows(15, vec![row("chat-b", 15)]));
    assert_eq!(ws.cursor(), 11, "cursor holds across the gap");
    assert_eq!(ws.read_chats().unwrap().len(), 2, "fresh rows still apply");
    // Idempotent replay of an already-seen batch is not a gap.
    assert!(ws.apply_rows(11, vec![row("chat-a", 11)]));
}

#[test]
fn pre_epoch_snapshots_resync_in_full_once() {
    let mut ws = RegistryDoc::new("dev-a");
    ws.apply_state(42, true, 0, Vec::new());
    ws.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let bytes = ws.to_bytes().unwrap();

    // A current-epoch snapshot keeps its cursor.
    let restored = RegistryDoc::from_bytes(&bytes, "dev-a").unwrap();
    assert_eq!(restored.cursor(), 42);
    assert_eq!(restored.read_chats().unwrap().len(), 1);

    // A snapshot from BEFORE the cursor-integrity fixes (no epoch field)
    // may hide a jumped cursor: it zeroes on load so the next hello/pull is
    // a full state, healing any invisible-row window. Rows are kept.
    let mut v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    v.as_object_mut().unwrap().remove("resyncEpoch");
    let old = serde_json::to_vec(&v).unwrap();
    let healed = RegistryDoc::from_bytes(&old, "dev-a").unwrap();
    assert_eq!(
        healed.cursor(),
        0,
        "pre-epoch snapshot forces a full resync"
    );
    assert_eq!(
        healed.read_chats().unwrap().len(),
        1,
        "rows survive the reset"
    );
}

#[test]
fn future_harness_chat_rows_stay_visible_without_their_config() {
    // Field incident: a pre-v0.2.10 client received rows whose
    // config.harness said "opencode" — a variant it didn't have — and
    // dropped the WHOLE row ("skipping malformed registry row"), so new
    // sessions silently never appeared in that device's sidebar. Unknown
    // config values must cost the config, not the row.
    let mut ws = RegistryDoc::new("dev-a");
    ws.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let fields: std::collections::BTreeMap<String, serde_json::Value> = [
        ("id".to_owned(), json!("chat-2")),
        ("deviceId".to_owned(), json!("dev-b")),
        ("createdAt".to_owned(), json!(1_000)),
        (
            "config".to_owned(),
            json!({
                "harness": "harness-from-the-future",
                "model": "novel/model",
                "sandbox": "workspace-write",
            }),
        ),
    ]
    .into_iter()
    .collect();
    let _ = ws.apply_rows(
        7,
        vec![RegistryRow {
            kind: "chats".into(),
            id: "chat-2".into(),
            seq: 7,
            deleted: false,
            del_hlc: None,
            fields,
            clocks: Default::default(),
        }],
    );

    let chats = ws.read_chats().unwrap();
    assert_eq!(chats.len(), 2, "the future-harness row must not vanish");
    let newcomer = chats.iter().find(|c| c.id == "chat-2").expect("visible");
    assert_eq!(
        newcomer.config, None,
        "unknown config degrades, row survives"
    );
    // The well-formed sibling keeps its config untouched.
    assert!(chats.iter().any(|c| c.id == "chat-1" && c.config.is_some()));
}

#[test]
fn two_docs_converge_through_a_server() {
    let mut a = RegistryDoc::new("dev-a");
    let mut b = RegistryDoc::new("dev-b");
    a.upsert_device(&device("dev-a", "laptop")).unwrap();
    a.upsert_chat(&chat("chat-a", "dev-a")).unwrap();
    a.upsert_session(&session("chat-a", "dev-a", SessionStatus::Working))
        .unwrap();
    b.upsert_device(&device("dev-b", "vps")).unwrap();
    b.upsert_chat(&chat("chat-b", "dev-b")).unwrap();

    let mut server = HashMap::new();
    let mut seq = 0u64;
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);

    let sa = a.read_all().unwrap();
    let sb = b.read_all().unwrap();
    assert_eq!(sa, sb);
    assert_eq!(
        sa.devices.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
        vec!["dev-a", "dev-b"]
    );
    assert_eq!(
        sa.chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        vec!["chat-a", "chat-b"]
    );
    assert_eq!(sa.sessions.len(), 1);
    assert_eq!(a.pending_len(), 0);
    assert_eq!(b.pending_len(), 0);

    // Concurrent same-field rename settles identically on both.
    a.rename_chat("chat-a", "from a").unwrap();
    b.rename_chat("chat-a", "from b").unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    let title_a = a.chat("chat-a").unwrap().unwrap().title;
    let title_b = b.chat("chat-a").unwrap().unwrap().title;
    assert_eq!(title_a, title_b);
    assert!(matches!(
        title_a.as_deref(),
        Some("from a") | Some("from b")
    ));
}

#[test]
fn persistence_round_trips_rows_pending_and_cursor() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    // Half-sync: authoritative row + one unacked rename.
    let mut server = HashMap::new();
    let mut seq = 0u64;
    server_round(&mut server, &mut seq, &mut [&mut doc]);
    doc.rename_chat("chat-1", "unacked").unwrap();
    assert_eq!(doc.pending_len(), 1);

    let bytes = doc.to_bytes().unwrap();
    let restored = RegistryDoc::from_bytes(&bytes, "dev-a").unwrap();
    assert_eq!(restored.cursor(), doc.cursor());
    assert_eq!(restored.pending_len(), 1);
    assert_eq!(restored.read_all().unwrap(), doc.read_all().unwrap());
    assert_eq!(
        restored.chat("chat-1").unwrap().unwrap().title.as_deref(),
        Some("unacked")
    );
}

#[test]
fn reconnect_replay_is_idempotent() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0u64;
    // Push once, but the ack is "lost": simulate by applying to the server
    // without acking the doc.
    let batches = doc.take_pushable();
    for batch in &batches {
        seq += 1;
        for op in &batch.ops {
            let key = (op.kind.clone(), op.id.clone());
            let (next, changed) = apply_op(server.get(&key), op);
            if let Some(mut next) = next
                && changed
            {
                next.seq = seq;
                server.insert(key, next);
            }
        }
    }
    // Reconnect: batches become pushable again and re-apply as no-ops.
    doc.mark_disconnected();
    let replay = doc.take_pushable();
    assert_eq!(replay.len(), batches.len());
    for batch in &replay {
        for op in &batch.ops {
            let key = (op.kind.clone(), op.id.clone());
            let (_, changed) = apply_op(server.get(&key), op);
            assert!(!changed, "replayed op must be a no-op");
        }
    }
}

fn pin_sessions(doc: &mut RegistryDoc, ids: &[&str]) {
    for id in ids {
        if doc.chat(id).unwrap().is_none() {
            doc.upsert_chat(&chat(id, "desktop")).unwrap();
        }
        doc.change_sidebar_pin(&zuse_protocol::SidebarPinChange::Pin {
            session_id: (*id).into(),
            after: None,
            before: None,
        })
        .unwrap();
    }
}

#[test]
fn migration_seeds_pending_upserts_that_lose_to_live_writes() {
    // Build a legacy loro workspace doc, materialize, seed.
    let legacy = crate::workspace::WorkspaceDoc::new();
    legacy.upsert_device(&device("dev-a", "laptop")).unwrap();
    legacy
        .upsert_space(&space("sp-1", "dev-a", "/tmp/one"))
        .unwrap();
    let mut legacy_chat = chat("chat-1", "dev-a");
    legacy_chat.space_id = Some("sp-1".into());
    legacy_chat.title = Some("migrated title".into());
    legacy_chat.last_message_at = Some(ts(400_000));
    legacy.upsert_chat(&legacy_chat).unwrap();
    legacy
        .upsert_session(&session("chat-1", "dev-a", SessionStatus::Idle))
        .unwrap();

    let mut doc = RegistryDoc::new("dev-a");
    let seeded = doc
        .seed_from_workspace(&legacy.read_all().unwrap())
        .unwrap();
    assert_eq!(seeded, 4);
    // Instant: the overlay serves the full state before any server contact.
    let state = doc.read_all().unwrap();
    assert_eq!(state, legacy.read_all().unwrap());

    // Two devices seeding the same converged doc = identical result.
    let mut other = RegistryDoc::new("dev-b");
    other
        .seed_from_workspace(&legacy.read_all().unwrap())
        .unwrap();
    let mut server = HashMap::new();
    let mut seq = 0u64;
    server_round(&mut server, &mut seq, &mut [&mut doc, &mut other]);
    assert_eq!(doc.read_all().unwrap(), other.read_all().unwrap());
    assert_eq!(doc.read_all().unwrap(), legacy.read_all().unwrap());

    // A live rename (now-clock) beats the migrated title everywhere.
    other.rename_chat("chat-1", "live rename").unwrap();
    server_round(&mut server, &mut seq, &mut [&mut doc, &mut other]);
    assert_eq!(
        doc.chat("chat-1").unwrap().unwrap().title.as_deref(),
        Some("live rename")
    );
}

fn section_change(doc: &mut RegistryDoc, change: zuse_protocol::SidebarSectionChange) {
    doc.change_sidebar_pin(&zuse_protocol::SidebarPinChange::Section { change })
        .unwrap();
}

#[test]
fn sidebar_sections_sync_metadata_membership_and_delete_without_deleting_sessions() {
    use zuse_protocol::SidebarSectionChange::*;
    let mut a = RegistryDoc::new("a");
    let mut b = RegistryDoc::new("b");
    let mut server = HashMap::new();
    let mut seq = 0;
    pin_sessions(&mut a, &["session"]);
    section_change(
        &mut a,
        Create {
            id: "focus".into(),
            name: "Focus".into(),
        },
    );
    section_change(
        &mut a,
        Assign {
            session_id: "session".into(),
            section_id: Some("focus".into()),
            after: None,
            before: None,
        },
    );
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    let prefs = b.sidebar_preferences().unwrap();
    assert!(prefs.pinned_session_ids.is_empty());
    assert_eq!(prefs.sections[0].session_ids, ["session"]);
    section_change(
        &mut b,
        Rename {
            id: "focus".into(),
            name: "Today".into(),
        },
    );
    section_change(
        &mut a,
        Collapse {
            id: "focus".into(),
            collapsed: true,
        },
    );
    server_round(&mut server, &mut seq, &mut [&mut b, &mut a]);
    let prefs = a.sidebar_preferences().unwrap();
    assert_eq!(prefs, b.sidebar_preferences().unwrap());
    assert_eq!(prefs.sections[0].name, "Today");
    assert!(prefs.sections[0].collapsed);
    let mut archived = a.chat("session").unwrap().unwrap();
    archived.archived = true;
    a.upsert_chat(&archived).unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert_eq!(
        b.sidebar_preferences().unwrap().sections[0].session_ids,
        ["session"]
    );
    section_change(&mut b, Delete { id: "focus".into() });
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert!(a.sidebar_preferences().unwrap().sections.is_empty());
    assert!(a.chat("session").unwrap().is_some());
}

#[test]
fn thread_groups_sync_orthogonal_to_pins_and_dissolve_cleanly() {
    use zuse_protocol::{SidebarPinChange, ThreadGroupChange::*};
    let mut a = RegistryDoc::new("a");
    let mut b = RegistryDoc::new("b");
    let mut server = HashMap::new();
    let mut seq = 0;
    pin_sessions(&mut a, &["s1"]);
    a.change_sidebar_pin(&SidebarPinChange::Group {
        change: Create {
            id: "grp-1".into(),
            name: "Launch".into(),
            icon: Some("rocket".into()),
            color: Some("blue".into()),
            session_ids: vec!["s1".into(), "cloud:ws-1".into()],
        },
    })
    .unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    let prefs = b.sidebar_preferences().unwrap();
    assert_eq!(prefs.pinned_session_ids, ["s1"]);
    assert_eq!(prefs.thread_groups.len(), 1);
    assert_eq!(prefs.thread_groups[0].name, "Launch");
    assert_eq!(prefs.thread_groups[0].icon.as_deref(), Some("rocket"));
    assert_eq!(prefs.thread_groups[0].color.as_deref(), Some("blue"));
    assert_eq!(prefs.thread_groups[0].session_ids, ["s1", "cloud:ws-1"]);

    b.change_sidebar_pin(&SidebarPinChange::Group {
        change: Assign {
            session_id: "s2".into(),
            group_id: Some("grp-1".into()),
            after: None,
            before: Some("cloud:ws-1".into()),
        },
    })
    .unwrap();
    a.change_sidebar_pin(&SidebarPinChange::Group {
        change: Update {
            id: "grp-1".into(),
            name: "Launch v2".into(),
            icon: Some("sparkles".into()),
            color: Some("purple".into()),
        },
    })
    .unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    let prefs = a.sidebar_preferences().unwrap();
    assert_eq!(prefs, b.sidebar_preferences().unwrap());
    assert_eq!(prefs.thread_groups[0].name, "Launch v2");
    assert_eq!(prefs.thread_groups[0].icon.as_deref(), Some("sparkles"));
    assert_eq!(prefs.thread_groups[0].color.as_deref(), Some("purple"));
    assert_eq!(
        prefs.thread_groups[0].session_ids,
        ["s1", "s2", "cloud:ws-1"]
    );

    b.change_sidebar_pin(&SidebarPinChange::Group {
        change: Dissolve { id: "grp-1".into() },
    })
    .unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    let prefs = a.sidebar_preferences().unwrap();
    assert!(prefs.thread_groups.is_empty());
    assert_eq!(prefs.pinned_session_ids, ["s1"]);
}

#[test]
fn sidebar_sections_migration_is_replay_safe_and_preserves_newer_remote_intent() {
    use zuse_protocol::SidebarSectionChange::*;
    let mut a = RegistryDoc::new("a");
    let mut b = RegistryDoc::new("b");
    let mut server = HashMap::new();
    let mut seq = 0;
    a.upsert_chat(&chat("session", "a")).unwrap();
    let import = Import {
        sections: vec![zuse_protocol::SidebarSection {
            id: "focus".into(),
            name: "Focus".into(),
            collapsed: true,
            session_ids: vec!["session".into()],
        }],
    };
    section_change(&mut a, import.clone());
    // Offline outbox survives restart before it reaches the other device.
    let mut a = RegistryDoc::from_bytes(&a.to_bytes().unwrap(), "a").unwrap();
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    assert!(b.sidebar_preferences().unwrap().sections[0].collapsed);
    section_change(
        &mut b,
        Assign {
            session_id: "session".into(),
            section_id: None,
            after: None,
            before: None,
        },
    );
    section_change(
        &mut b,
        Rename {
            id: "focus".into(),
            name: "Renamed".into(),
        },
    );
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    section_change(&mut a, import.clone());
    assert_eq!(a.sidebar_preferences().unwrap().sections[0].name, "Renamed");
    assert!(
        a.sidebar_preferences().unwrap().sections[0]
            .session_ids
            .is_empty()
    );
    section_change(&mut b, Delete { id: "focus".into() });
    server_round(&mut server, &mut seq, &mut [&mut a, &mut b]);
    section_change(&mut a, import);
    assert!(a.sidebar_preferences().unwrap().sections.is_empty());
    assert!(a.chat("session").unwrap().is_some());
}

#[test]
fn sidebar_sections_honor_pin_toggles_from_older_clients() {
    use zuse_protocol::SidebarSectionChange::*;
    let mut doc = RegistryDoc::new("a");
    pin_sessions(&mut doc, &["session"]);
    section_change(
        &mut doc,
        Create {
            id: "focus".into(),
            name: "Focus".into(),
        },
    );
    section_change(
        &mut doc,
        Assign {
            session_id: "session".into(),
            section_id: Some("focus".into()),
            after: None,
            before: None,
        },
    );
    assert!(
        doc.sidebar_preferences()
            .unwrap()
            .pinned_session_ids
            .is_empty()
    );
    // An older client still only writes the existing per-pin fields.
    doc.write(
        KIND_SIDEBAR_PINS,
        "session",
        OpKind::Upsert,
        fields([("pinned", json!(true))]),
    );
    let prefs = doc.sidebar_preferences().unwrap();
    assert_eq!(prefs.pinned_session_ids, ["session"]);
    assert!(prefs.sections[0].session_ids.is_empty());
    doc.write(
        KIND_SIDEBAR_PINS,
        "session",
        OpKind::Upsert,
        fields([("pinned", json!(false))]),
    );
    let prefs = doc.sidebar_preferences().unwrap();
    assert!(prefs.pinned_session_ids.is_empty());
    assert!(prefs.sections[0].session_ids.is_empty());
    section_change(
        &mut doc,
        Assign {
            session_id: "session".into(),
            section_id: Some("focus".into()),
            after: None,
            before: None,
        },
    );
    assert_eq!(
        doc.sidebar_preferences().unwrap().sections[0].session_ids,
        ["session"]
    );
}

// ── bounded pending: local-only folding and tail coalescing ─────────────────

/// Deterministic xorshift — random op shapes without a rand dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn hlc(&mut self) -> String {
        let device = if self.next(2) == 0 { "dev-a" } else { "dev-b" };
        encode_hlc(1 + self.next(12) as i64, 0, device)
    }

    /// An op on `chats/chat-1` with a random kind, field subset (nulls
    /// included), revival clock and per-field clock overrides.
    fn op(&mut self) -> RowOp {
        let kind = match self.next(5) {
            0 => OpKind::Delete,
            1 | 2 => OpKind::Update,
            _ => OpKind::Upsert,
        };
        let mut set = BTreeMap::new();
        let mut clocks = BTreeMap::new();
        for field in ["a", "b", "c"] {
            if self.next(3) == 0 {
                continue;
            }
            let value = match self.next(4) {
                0 => Value::Null,
                v => json!(v),
            };
            set.insert(field.to_string(), value);
            if self.next(3) == 0 {
                clocks.insert(field.to_string(), self.hlc());
            }
        }
        RowOp {
            kind: "chats".into(),
            id: "chat-1".into(),
            op: kind,
            set: (kind != OpKind::Delete).then_some(set),
            hlc: self.hlc(),
            clocks: (kind != OpKind::Delete && !clocks.is_empty()).then_some(clocks),
        }
    }
}

/// Overlay-style sequential replay (tombstones kept, so they compare too).
fn replay(base: Option<RegistryRow>, ops: &[&RowOp]) -> Option<RegistryRow> {
    let mut row = base;
    for op in ops {
        if let Some(next) = apply_op(row.as_ref(), op).0 {
            row = Some(next);
        }
    }
    row
}

#[test]
fn coalesced_ops_are_exact_on_every_row_state() {
    let mut rng = Rng(0x5eed_cafe_f00d);
    let mut merged = 0;
    for _ in 0..50_000 {
        // Bases: missing, live, tombstoned and revived rows with mixed clocks.
        let history: Vec<RowOp> = (0..rng.next(4)).map(|_| rng.op()).collect();
        let base = replay(None, &history.iter().collect::<Vec<_>>());
        let (a, b) = (rng.op(), rng.op());
        let Some(c) = coalesce_ops(&a, &b) else {
            continue;
        };
        merged += 1;
        assert_eq!(
            replay(base.clone(), &[&c]),
            replay(base.clone(), &[&a, &b]),
            "a={a:?}\nb={b:?}\nc={c:?}\nbase={base:?}"
        );
    }
    assert!(merged > 10_000, "only {merged} pairs coalesced");
}

#[test]
fn in_flight_batches_are_never_coalesced_and_still_ack() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let sent = doc.take_pushable();
    assert_eq!(sent.len(), 1);
    for i in 0..10 {
        doc.rename_chat("chat-1", &format!("title {i}")).unwrap();
    }
    // The in-flight upsert keeps its id and ops; the ten renames are one op.
    assert_eq!(doc.pending_len(), 2);
    assert_eq!(doc.pending[0].batch, sent[0].batch);
    assert_eq!(doc.pending[0].ops, sent[0].ops);
    assert_eq!(doc.pending[1].ops.len(), 1);
    // The room broadcasts merged rows before the ack.
    assert!(doc.apply_rows(1, vec![applied(None, &sent[0].ops[0])]));
    assert!(doc.ack_batch(&sent[0].batch, 1));
    assert_eq!(doc.pending_len(), 1);
    assert_eq!(
        doc.chat("chat-1").unwrap().unwrap().title.as_deref(),
        Some("title 9")
    );
    let renames = doc.take_pushable();
    assert!(doc.ack_batch(&renames[0].batch, 2));
    assert_eq!(doc.pending_len(), 0);
}

#[test]
fn a_late_ack_for_a_coalesced_away_batch_cannot_drop_newer_writes() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    // Pushed over HTTPS, then the socket drops before the ack lands.
    let raced = doc.take_pushable().pop().unwrap();
    doc.mark_disconnected();
    doc.rename_chat("chat-1", "after the drop").unwrap();
    // The upsert folded forward into a batch under a FRESH id…
    assert_eq!(doc.pending_len(), 1);
    assert_ne!(doc.pending[0].batch, raced.batch);
    // …so the stale ack retires nothing and the rename still pushes.
    assert!(!doc.ack_batch(&raced.batch, 1));
    assert_eq!(doc.pending_ops_len(), 1);
    assert_eq!(
        doc.chat("chat-1").unwrap().unwrap().title.as_deref(),
        Some("after the drop")
    );
}

#[test]
fn attaching_an_edge_after_local_only_writes_reseeds_them() {
    // Synced once, then edited with no edge (e.g. a dev profile run
    // without a token), then attached again.
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let mut server = HashMap::new();
    let mut seq = 0;
    server_round(&mut server, &mut seq, &mut [&mut doc]);
    let mut doc = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
    doc.set_local_only(true);
    doc.rename_chat("chat-1", "offline edit").unwrap();
    doc.upsert_chat(&chat("chat-2", "dev-a")).unwrap();
    assert_eq!(doc.pending_len(), 0);

    // The flag survives a restart; leaving local-only queues a re-seed.
    let mut doc = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
    doc.set_local_only(false);
    assert!(doc.pending_len() > 0);
    // A full state carrying the server's OLDER chat-1 must not erase the
    // offline rename: the re-seed overlays it and wins LWW on push.
    let rows: Vec<RegistryRow> = server.values().cloned().collect();
    doc.apply_state(seq, true, 0, rows);
    let title = |d: &RegistryDoc| d.chat("chat-1").unwrap().unwrap().title;
    assert_eq!(title(&doc).as_deref(), Some("offline edit"));
    server_round(&mut server, &mut seq, &mut [&mut doc]);
    assert_eq!(doc.pending_len(), 0);
    assert_eq!(title(&doc).as_deref(), Some("offline edit"));
    assert_eq!(doc.read_chats().unwrap().len(), 2);
    let key = ("chats".to_string(), "chat-1".to_string());
    assert_eq!(server[&key].fields["title"], json!("offline edit"));

    // Re-seeding is one-shot: the next attach queues nothing.
    let mut doc = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
    doc.set_local_only(false);
    assert_eq!(doc.pending_len(), 0);
}

#[test]
fn config_compare_set_rejects_permission_and_owner_changes() {
    let mut doc = RegistryDoc::new("dev-a");
    let mut row = chat("chat-1", "dev-a");
    doc.upsert_chat(&row).unwrap();
    let expected = row.config.clone();
    let mut desired = expected.clone().unwrap();
    desired.model = Some("model-2".into());
    row.config.as_mut().unwrap().sandbox = SandboxLevel::DangerFullAccess;
    doc.set_chat_config("chat-1", row.config.as_ref().unwrap())
        .unwrap();
    assert!(
        !doc.compare_set_chat_config("chat-1", "dev-a", &expected, &desired)
            .unwrap()
    );
    assert_eq!(doc.chat("chat-1").unwrap().unwrap().config, row.config);
    assert!(
        !doc.compare_set_chat_config("chat-1", "dev-b", &row.config, &desired)
            .unwrap()
    );
    desired.sandbox = SandboxLevel::DangerFullAccess;
    assert!(
        doc.compare_set_chat_config("chat-1", "dev-a", &row.config, &desired)
            .unwrap()
    );
    assert_eq!(doc.chat("chat-1").unwrap().unwrap().config, Some(desired));
}

#[test]
fn session_prompt_suggestion_round_trips_through_registry() {
    let mut doc = RegistryDoc::new("dev-a");
    doc.upsert_chat(&chat("chat-1", "dev-a")).unwrap();
    let mut row = session("chat-1", "dev-a", SessionStatus::Idle);
    row.last_completed_turn = Some("turn-1".into());
    row.prompt_suggestion = Some(zuse_protocol::PromptSuggestion {
        turn_id: "turn-1".into(),
        text: "Run the test suite".into(),
    });
    doc.upsert_session(&row).unwrap();
    let read = doc.read_sessions().unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].prompt_suggestion, row.prompt_suggestion);

    row.prompt_suggestion = None;
    doc.upsert_session(&row).unwrap();
    let cleared = doc.read_sessions().unwrap();
    assert_eq!(cleared[0].prompt_suggestion, None);
}
// ── attention ───────────────────────────────────────────────────────────────

/// A device on a version from before the Intern rename (v0.28.6) and a device
/// after it share one registry: each reads the other's binding and attention
/// rows, and a newer device's writes land on the very rows older ones keep.
#[test]
fn intern_attention_rows_are_shared_with_devices_from_before_the_rename() {
    use zuse_protocol::{AttentionPolicy, AttentionTarget, InternBinding, InternRole};
    // Exactly what v0.28.6 wrote.
    const OLD_TARGET: &str =
        r#"attention:{"kind":"zapper","homeDeviceId":"mac","zapperId":"release"}"#;
    let mut old = RegistryDoc::new("mac");
    let mut new = RegistryDoc::new("phone");
    let mut server = HashMap::new();
    let mut seq = 0;
    for id in ["zapper-release-0", "zapper-worker-fix-1"] {
        old.upsert_chat(&chat(id, "mac")).unwrap();
    }
    old.write(
        KIND_PREFERENCES,
        "zapperBinding:zapper-release-0",
        OpKind::Upsert,
        fields([(
            "binding",
            json!({"chatId":"zapper-release-0","homeDeviceId":"mac","zapperId":"release","role":"captain"}),
        )]),
    );
    old.write(
        KIND_PREFERENCES,
        OLD_TARGET,
        OpKind::Upsert,
        fields([("policy", json!({"mode":"active","changeId":"c1"}))]),
    );
    server_round(&mut server, &mut seq, &mut [&mut old, &mut new]);

    let captain = AttentionTarget::Intern {
        home_device_id: "mac".into(),
        intern_id: "release".into(),
    };
    assert_eq!(captain.registry_id(), OLD_TARGET);
    assert_eq!(
        new.intern_bindings(),
        [InternBinding {
            chat_id: "zapper-release-0".into(),
            home_device_id: "mac".into(),
            intern_id: "release".into(),
            role: InternRole::Captain,
        }]
    );
    assert_eq!(new.attention_preferences()[0].target, captain);
    assert_eq!(
        new.chat_attention_target("zapper-release-0", &[]),
        Some(captain.clone())
    );

    // The newer device's writes use the same row ids and field names.
    new.sync_intern_bindings(&[InternBinding {
        chat_id: "zapper-worker-fix-1".into(),
        home_device_id: "mac".into(),
        intern_id: "release".into(),
        role: InternRole::Worker,
    }]);
    new.change_attention(
        &zuse_protocol::AttentionChange {
            target: captain.clone(),
            policy: AttentionPolicy::Active {
                change_id: "c2".into(),
            },
            expected_change_id: Some("c1".into()),
        },
        ts(3_000),
    )
    .unwrap();
    server_round(&mut server, &mut seq, &mut [&mut old, &mut new]);
    let rows = old.overlay_rows(KIND_PREFERENCES);
    let worker = rows
        .iter()
        .find(|r| r.id == "zapperBinding:zapper-worker-fix-1")
        .expect("binding row under its pre-rename id");
    assert_eq!(worker.fields["binding"]["zapperId"], "release");
    assert!(worker.fields["binding"].get("internId").is_none());
    let policy = rows.iter().find(|r| r.id == OLD_TARGET).unwrap();
    assert_eq!(policy.fields["policy"]["changeId"], "c2");
    assert_eq!(rows.len(), 3, "no second row under a new name");

    // Deleting the captain drops the rows older devices wrote.
    assert!(new.delete_attention(&captain));
    assert!(new.intern_bindings().is_empty());
    assert!(new.attention_preferences().is_empty());
}
