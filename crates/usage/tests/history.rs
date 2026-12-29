use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::{fs, path::Path};
use zuse_usage::{
    CostStatus, Request, SessionSort,
    aggregate::Selection,
    import::{Format, Importer, Source},
};
fn time(s: &str) -> DateTime<Utc> {
    s.parse().unwrap()
}
fn lines(path: &Path, rows: &[Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        rows.iter().map(|v| format!("{v}\n")).collect::<String>() + "{torn tail",
    )
    .unwrap();
}
fn claude(id: &str, at: &str, out: u64, cost: f64) -> Value {
    json!({"timestamp":at,"sessionId":"claude-alpha","cwd":"/projects/alpha","requestId":"request","costUSD":cost,"message":{"id":id,"model":"claude-model","usage":{"input_tokens":100,"output_tokens":out,"cache_read_input_tokens":30,"cache_creation_input_tokens":10}}})
}
#[test]
fn imports_real_exports_deduplicates_updates_and_projects_the_dashboard() {
    let temp = tempfile::tempdir().unwrap();
    let claude_dir = temp.path().join("claude");
    let codex_dir = temp.path().join("codex");
    lines(
        &claude_dir.join("a.jsonl"),
        &[
            claude("m1", "2026-10-23T01:00:00Z", 5, 0.5),
            claude("m1", "2026-10-23T01:00:00Z", 20, 0.6),
            claude("prior", "2026-10-17T12:00:00Z", 5, 0.1),
        ],
    );
    let usage = |input, cached, output, reasoning, total| json!({"input_tokens":input,"cached_input_tokens":cached,"output_tokens":output,"reasoning_output_tokens":reasoning,"total_tokens":total});
    let codex = vec![
        json!({"type":"session_meta","payload":{"cwd":"/projects/beta"}}),
        json!({"type":"turn_context","payload":{"model":"codex-model"}}),
        json!({"type":"event_msg","timestamp":"2026-10-23T10:00:00Z","payload":{"type":"token_count","info":{"total_token_usage":usage(100,20,20,5,125)}}}),
        json!({"type":"event_msg","timestamp":"2026-10-23T11:00:00Z","payload":{"type":"token_count","info":{"total_token_usage":usage(200,50,50,10,260)}}}),
    ];
    lines(&codex_dir.join("rollout.jsonl"), &codex);
    lines(&codex_dir.join("copy.jsonl"), &codex);
    let sources = vec![
        Source::new(
            "claude",
            "Claude Code",
            Format::Claude,
            vec![claude_dir.clone()],
        ),
        Source::new("codex", "Codex", Format::Codex, vec![codex_dir.clone()]),
    ];
    let mut importer = Importer::default();
    let data = importer.scan(&sources);
    assert_eq!(data.records.len(), 4);
    let selection = Selection {
        since: Some(time("2026-10-18T00:00:00Z")),
        until: Some(time("2026-10-24T00:00:00Z")),
        timezone: Some("UTC".into()),
        ..Default::default()
    };
    let report = data
        .overview(&selection, time("2026-10-24T00:00:00Z"))
        .unwrap();
    assert_eq!(report.summary.tokens.total(), 420);
    assert_eq!(report.summary.cost_status, CostStatus::Partial);
    assert_eq!(report.summary.cost_usd, Some(0.6));
    assert_eq!(report.session_count, 2);
    assert_eq!(report.by_source.len(), 2);
    assert_eq!(report.by_model.len(), 2);
    assert_eq!(report.by_project.len(), 2);
    assert_eq!(
        report.previous_summary.as_ref().unwrap().tokens.total(),
        145
    );
    let mut project = selection.clone();
    project.project_paths = Some(vec!["/projects/alpha".into()]);
    let one = data.overview(&project, Utc::now()).unwrap();
    assert_eq!(one.summary.tokens.total(), 160);
    assert_eq!(one.session_count, 1);
    project.project_paths = Some(vec!["/projects/alph".into()]);
    assert_eq!(
        data.overview(&project, Utc::now())
            .unwrap()
            .summary
            .record_count,
        0,
        "Similar project names must not match a path prefix"
    );
    project.project_paths = Some(vec![]);
    assert_eq!(
        data.overview(&project, Utc::now()).unwrap().session_count,
        0,
        "An unresolved project must not silently expand to global usage"
    );
    let mut request = Request {
        limit: Some(1),
        ..Default::default()
    };
    let page = data.sessions(&selection, &request).unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.rows[0].summary.tokens.total(), 260);
    assert_eq!(page.next_offset, Some(1));
    request.offset = 1;
    let next = data.sessions(&selection, &request).unwrap();
    assert_eq!(next.rows[0].key, "claude-alpha");
    assert_eq!(next.next_offset, None);
    request.offset = 0;
    request.provider_id = Some("claude".into());
    request.query = "ALPHA".into();
    request.sort = SessionSort::Cost;
    assert_eq!(data.sessions(&selection, &request).unwrap().total, 1);
    let mut local = selection.clone();
    local.timezone = Some("America/Los_Angeles".into());
    let local = data.overview(&local, Utc::now()).unwrap();
    assert_eq!(local.groups[0].key, "2026-10-22");
    let saved = serde_json::to_value(
        data.overview(&selection, time("2026-10-24T00:00:00Z"))
            .unwrap(),
    )
    .unwrap();
    let cached = importer.scan(&sources);
    assert_eq!(
        serde_json::to_value(
            cached
                .overview(&selection, time("2026-10-24T00:00:00Z"))
                .unwrap()
        )
        .unwrap(),
        saved
    );
    lines(
        &claude_dir.join("a.jsonl"),
        &[claude("m1", "2026-10-23T01:00:00Z", 30, 0.7)],
    );
    assert_eq!(
        importer
            .scan(&sources)
            .overview(&selection, Utc::now())
            .unwrap()
            .summary
            .tokens
            .total(),
        430
    );
    fs::remove_file(codex_dir.join("rollout.jsonl")).unwrap();
    fs::remove_file(codex_dir.join("copy.jsonl")).unwrap();
    assert_eq!(
        importer
            .scan(&sources)
            .overview(&selection, Utc::now())
            .unwrap()
            .summary
            .tokens
            .total(),
        170
    );
    let mut invalid = selection;
    invalid.until = Some(time("2020-01-01T00:00:00Z"));
    assert!(data.overview(&invalid, Utc::now()).is_err());
    invalid.until = None;
    invalid.timezone = Some("unknown-zone".into());
    assert!(data.overview(&invalid, Utc::now()).is_err());
}
#[test]
fn reads_legacy_and_wal_database_without_writing_and_keeps_unknown_prices_unknown() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("zuse.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE projects(id TEXT,path TEXT); CREATE TABLE sessions(id TEXT,provider_id TEXT,model TEXT,project_id TEXT); CREATE TABLE messages(id TEXT,session_id TEXT,content_json TEXT,created_at TEXT,kind TEXT); INSERT INTO projects VALUES('p','/project'); INSERT INTO sessions VALUES('s','zuse','native-model','p');").unwrap();
    db.execute(
        "INSERT INTO messages VALUES('m1','s',?1,'2026-10-23T12:00:00Z','usage')",
        [json!({"inputTokens":"20","outputTokens":10}).to_string()],
    )
    .unwrap();
    let before = fs::read(&path).unwrap();
    let sources = [Source::new(
        "zuse",
        "Zuse (Beta)",
        Format::Legacy,
        vec![path.clone()],
    )];
    let mut importer = Importer::default();
    let data = importer.scan(&sources);
    assert_eq!(data.records.len(), 1);
    assert_eq!(data.records[0].tokens.total(), 30);
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(
        data.overview(&Selection::default(), Utc::now())
            .unwrap()
            .summary
            .cost_status,
        CostStatus::Unknown
    );
    db.execute(
        "INSERT INTO messages VALUES('m2','s',?1,'2026-10-23T13:00:00Z','usage')",
        [json!({"inputTokens":40,"outputTokens":5}).to_string()],
    )
    .unwrap();
    assert_eq!(
        importer.scan(&sources).records.len(),
        2,
        "A WAL update must invalidate the read without a main-file timestamp change"
    );
}
#[test]
fn imports_other_supported_disk_formats_and_missing_sources_without_provider_calls() {
    let temp = tempfile::tempdir().unwrap();
    let opencode = temp.path().join("opencode");
    fs::create_dir_all(opencode.join("storage/message")).unwrap();
    let message = json!({"id":"oc-message","sessionID":"oc-session","providerID":"anthropic","modelID":"oc-model","time":{"created":1792756800000i64},"tokens":{"input":11,"output":12,"cache":{"read":13,"write":14},"reasoning":15},"cost":0.25});
    let mut older_export = message.clone();
    older_export["tokens"]["input"] = json!(999);
    fs::write(
        opencode.join("storage/message/message.json"),
        older_export.to_string(),
    )
    .unwrap();
    let db = rusqlite::Connection::open(opencode.join("opencode.db")).unwrap();
    db.execute_batch("CREATE TABLE message(id TEXT,session_id TEXT,data TEXT)")
        .unwrap();
    db.execute(
        "INSERT INTO message VALUES('oc-message','oc-session',?1)",
        [message.to_string()],
    )
    .unwrap();
    db.execute("INSERT INTO message VALUES('broken','broken','[]')", [])
        .unwrap();
    let amp = temp.path().join("amp");
    fs::create_dir(&amp).unwrap();
    fs::write(amp.join("thread.json"),json!({"id":"amp-session","usageLedger":{"events":[{"timestamp":"2026-10-23T12:00:00Z","model":"amp-model","toMessageId":1,"tokens":{"input":20,"output":10}}]},"messages":[{"role":"assistant","messageId":1,"usage":{"cacheReadInputTokens":4,"cacheCreationInputTokens":3}}]}).to_string()).unwrap();
    let pi = temp.path().join("pi");
    lines(
        &pi.join("session.jsonl"),
        &[
            json!({"type":"session","cwd":"/project/pi"}),
            json!({"timestamp":"2026-10-23T12:00:00Z","message":{"role":"assistant","model":"pi-model","usage":{"input":10,"output":5,"cacheRead":4,"cacheWrite":3,"cost":{"total":0.12}}}}),
        ],
    );
    let grok = temp.path().join("grok");
    lines(
        &grok.join("session/updates.jsonl"),
        &[
            json!({"timestamp":"2026-10-23T12:00:00Z","params":{"sessionId":"grok-session","update":{"sessionUpdate":"subagent_finished","tokens_used":30,"child_session_id":"child"}}}),
        ],
    );
    fs::write(
        grok.join("session/summary.json"),
        json!({"current_model_id":"grok-model","info":{"cwd":"/project/grok"}}).to_string(),
    )
    .unwrap();
    let sources = vec![
        Source::new("opencode", "OpenCode", Format::OpenCode, vec![opencode]),
        Source::new("amp", "Amp", Format::Amp, vec![amp]),
        Source::new("pi", "pi-agent", Format::Pi, vec![pi]),
        Source::new("grok", "Grok", Format::Grok, vec![grok]),
        Source::new(
            "claude",
            "Claude Code",
            Format::Claude,
            vec![temp.path().join("absent")],
        ),
    ];
    let data = Importer::default().scan(&sources);
    assert_eq!(
        data.records.len(),
        4,
        "Database and JSON copies of the same message must only count once"
    );
    let report = data.overview(&Selection::default(), Utc::now()).unwrap();
    assert_eq!(report.summary.tokens.total(), 65 + 37 + 22 + 30);
    assert_eq!(report.summary.cost_status, CostStatus::Partial);
    assert_eq!(report.summary.cost_usd, Some(0.37));
    assert_eq!(report.session_count, 4);
    assert!(
        !report
            .sources
            .iter()
            .find(|s| s.id == "claude")
            .unwrap()
            .detected
    );
    assert!(
        report
            .sources
            .iter()
            .find(|s| s.id == "grok")
            .unwrap()
            .warning
            .as_deref()
            .unwrap()
            .contains("subagent")
    );
}

#[test]
fn persisted_history_survives_export_removal_and_profile_changes_do_not_share_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("exports");
    let file = root.join("one.jsonl");
    lines(&file, &[claude("message", "2026-10-23T01:00:00Z", 20, 0.6)]);
    let sources = [Source::new(
        "claude",
        "Claude Code",
        Format::Claude,
        vec![root],
    )];
    let mut importer = Importer::default();
    let path = temp.path().join("usage.sqlite");
    {
        let mut ledger = zuse_usage::ledger::Ledger::open(&path).unwrap();
        let data = ledger.merge(importer.scan(&sources)).unwrap();
        assert_eq!(data.records.len(), 1);
        assert_eq!(data.records[0].cost_usd, Some(0.6));
    }
    fs::remove_file(&file).unwrap();
    let mut reopened = zuse_usage::ledger::Ledger::open(&path).unwrap();
    let retained = reopened.merge(importer.scan(&sources)).unwrap();
    assert_eq!(retained.records.len(), 1);
    assert_eq!(retained.records[0].tokens.total(), 160);
    assert_eq!(retained.sources[0].record_count, 1);
    let mut unknown = retained.clone();
    unknown.records[0].cost_usd = None;
    assert_eq!(
        reopened.merge(unknown).unwrap().records[0].cost_usd,
        Some(0.6),
        "An unpriced refresh must not erase a saved known price"
    );
    let separate = zuse_usage::ledger::Ledger::open(&temp.path().join("another-profile.sqlite"))
        .unwrap()
        .merge(importer.scan(&sources))
        .unwrap();
    assert!(separate.records.is_empty());
}

fn pb_varint(buf: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        buf.push(b);
        if v == 0 {
            break;
        }
    }
}

fn pb_u64(buf: &mut Vec<u8>, field: u32, v: u64) {
    pb_varint(buf, ((field as u64) << 3) | 0);
    pb_varint(buf, v);
}

fn pb_bytes(buf: &mut Vec<u8>, field: u32, payload: &[u8]) {
    pb_varint(buf, ((field as u64) << 3) | 2);
    pb_varint(buf, payload.len() as u64);
    buf.extend_from_slice(payload);
}

fn pb_timestamp(secs: u64) -> Vec<u8> {
    let mut b = Vec::new();
    pb_u64(&mut b, 1, secs);
    b
}

#[test]
fn imports_antigravity_sqlite_protobufs_and_deduplicates_across_tables() {
    let temp = tempfile::tempdir().unwrap();
    let agy_dir = temp.path().join("antigravity");
    fs::create_dir_all(&agy_dir).unwrap();
    let db_path = agy_dir.join("conv-123.db");
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE gen_metadata(idx INTEGER PRIMARY KEY, data BLOB, size INTEGER);
         CREATE TABLE steps(idx INTEGER PRIMARY KEY, metadata BLOB);
         CREATE TABLE trajectory_metadata_blob(id TEXT PRIMARY KEY, data BLOB);",
    )
    .unwrap();

    // Shared usage entry (appears in both gen_metadata and steps -> must deduplicate via key field 11).
    let mut usage1 = Vec::new();
    pb_u64(&mut usage1, 1, 1026); // claude-opus-4-6-thinking
    pb_u64(&mut usage1, 2, 1200); // input
    pb_u64(&mut usage1, 3, 400); // output
    pb_u64(&mut usage1, 4, 200); // cache creation
    pb_u64(&mut usage1, 5, 5000); // cache read
    pb_u64(&mut usage1, 9, 100); // reasoning
    pb_bytes(&mut usage1, 11, b"req-shared-1");

    // Step-only retry usage entry with distinct key.
    let mut usage2 = Vec::new();
    pb_u64(&mut usage2, 1, 1037); // gemini-3-1-pro
    pb_u64(&mut usage2, 2, 300);
    pb_u64(&mut usage2, 3, 150);
    pb_bytes(&mut usage2, 11, b"req-step-2");

    // gen_metadata: field 1 -> inner { field 3 = model_id, field 4 = usage, field 9 = { field 4 = ts }, field 19 = model_name }
    let mut ts_wrap = Vec::new();
    pb_bytes(&mut ts_wrap, 4, &pb_timestamp(1_792_756_800));
    let mut gen_inner = Vec::new();
    pb_u64(&mut gen_inner, 3, 1026);
    pb_bytes(&mut gen_inner, 4, &usage1);
    pb_bytes(&mut gen_inner, 9, &ts_wrap);
    pb_bytes(&mut gen_inner, 19, b"MODEL_PLACEHOLDER_M26");
    let mut gen_root = Vec::new();
    pb_bytes(&mut gen_root, 1, &gen_inner);
    db.execute(
        "INSERT INTO gen_metadata(idx, data, size) VALUES(0, ?1, ?2)",
        rusqlite::params![&gen_root, gen_root.len() as i64],
    )
    .unwrap();

    // steps: field 8 = ts, field 9 = primary usage (same key as gen_metadata), field 28 = retry { field 2 = usage2 }, field 24 = { field 1 = 1026, field 12 = "claude-opus-4-6" }
    let mut step_model = Vec::new();
    pb_u64(&mut step_model, 1, 1026);
    pb_bytes(&mut step_model, 12, b"claude-opus-4-6");
    let mut retry = Vec::new();
    pb_bytes(&mut retry, 2, &usage2);
    let mut step_meta = Vec::new();
    pb_bytes(&mut step_meta, 8, &pb_timestamp(1_792_756_860));
    pb_bytes(&mut step_meta, 9, &usage1);
    pb_bytes(&mut step_meta, 24, &step_model);
    pb_bytes(&mut step_meta, 28, &retry);
    db.execute(
        "INSERT INTO steps(idx, metadata) VALUES(0, ?1)",
        rusqlite::params![&step_meta],
    )
    .unwrap();

    let sources = [Source::new(
        "antigravity",
        "Antigravity",
        Format::Antigravity,
        vec![agy_dir],
    )];
    let mut importer = Importer::default();
    let data = importer.scan(&sources);
    assert_eq!(
        data.records.len(),
        2,
        "Shared usage key across gen_metadata and steps must count once; retry counts separately"
    );
    let primary = data
        .records
        .iter()
        .find(|r| r.tokens.input_tokens == 1200)
        .expect("primary record");
    assert_eq!(primary.model, "claude-opus-4-6");
    assert_eq!(primary.session_id.as_deref(), Some("conv-123"));
    assert_eq!(primary.tokens.cache_read_tokens, 5000);
    assert_eq!(primary.tokens.cache_creation_tokens, 200);
    assert_eq!(primary.tokens.reasoning_tokens, 100);

    let secondary = data
        .records
        .iter()
        .find(|r| r.tokens.input_tokens == 300)
        .expect("retry record");
    assert_eq!(secondary.model, "gemini-3.1-pro");
}

#[test]
fn codex_deduplicates_identical_token_counts_and_tracks_service_tier_fast() {
    let temp = tempfile::tempdir().unwrap();
    let codex_dir = temp.path().join("codex");
    let usage = |input, cached, output, reasoning, total| {
        json!({
            "input_tokens": input,
            "cached_input_tokens": cached,
            "output_tokens": output,
            "reasoning_output_tokens": reasoning,
            "total_tokens": total
        })
    };
    lines(
        &codex_dir.join("rollout.jsonl"),
        &[
            json!({"type":"session_meta","payload":{"cwd":"/projects/codex","service_tier":"priority"}}),
            json!({"type":"turn_context","payload":{"model":"gpt-6.1-sol","service_tier":"priority"}}),
            json!({"type":"event_msg","timestamp":"2026-10-23T10:00:00Z","payload":{"type":"token_count","info":{"total_token_usage":usage(100,20,30,5,130),"last_token_usage":usage(100,20,30,5,130)}}}),
            // Identical total_token_usage emitted twice with non-zero last_token_usage -> must be skipped
            json!({"type":"event_msg","timestamp":"2026-10-23T10:00:01Z","payload":{"type":"token_count","info":{"total_token_usage":usage(100,20,30,5,130),"last_token_usage":usage(100,20,30,5,130)}}}),
            json!({"type":"event_msg","timestamp":"2026-10-23T10:05:00Z","payload":{"type":"token_count","info":{"total_token_usage":usage(250,50,80,10,330),"last_token_usage":usage(150,30,50,5,200)}}}),
        ],
    );
    let sources = [Source::new(
        "codex",
        "Codex",
        Format::Codex,
        vec![codex_dir],
    )];
    let data = Importer::default().scan(&sources);
    assert_eq!(data.records.len(), 2);
    assert!(
        data.records
            .iter()
            .all(|r| r.fast && r.service_tier_known == Some(true))
    );
    let total_input: u64 = data
        .records
        .iter()
        .map(|r| r.tokens.input_tokens + r.tokens.cache_read_tokens)
        .sum();
    assert_eq!(total_input, 250);
}

#[test]
fn codex_unknown_service_tier_uses_zuse_window_or_stays_unpriced_for_priority_models() {
    let temp = tempfile::tempdir().unwrap();
    let codex_dir = temp.path().join("codex");
    let zuse_dir = temp.path().join("journals");
    let usage = |input, cached, output| {
        json!({
            "input_tokens": input,
            "cached_input_tokens": cached,
            "output_tokens": output,
            "reasoning_output_tokens": 0,
            "total_tokens": input + output
        })
    };
    lines(
        &codex_dir.join("rollout-abc.jsonl"),
        &[
            json!({"type":"session_meta","payload":{"id":"codex-sess-1","cwd":"/projects/app"}}),
            json!({"type":"turn_context","payload":{"model":"gpt-6.1-sol"}}),
            json!({"type":"event_msg","timestamp":"2026-10-23T10:00:30Z","payload":{"type":"token_count","info":{"total_token_usage":usage(100_000,0,0)}}}),
            json!({"type":"event_msg","timestamp":"2026-10-23T11:00:30Z","payload":{"type":"token_count","info":{"total_token_usage":usage(200_000,0,0)}}}),
        ],
    );
    lines(
        &zuse_dir.join("chat-1.jsonl"),
        &[
            json!({"at":"2026-10-23T10:00:00Z","event":{"type":"sessionStarted","harness":"codex","sessionId":"codex-sess-1","cwd":"/projects/app"}}),
            json!({"at":"2026-10-23T10:00:05Z","event":{"type":"requestUsage","details":{"serviceTier":"fast"}}}),
            json!({"at":"2026-10-23T10:01:00Z","event":{"type":"done","status":"completed"}}),
        ],
    );
    let sources = [
        Source::new("zuse", "Zuse (Beta)", Format::Native, vec![zuse_dir]),
        Source::new("codex", "Codex", Format::Codex, vec![codex_dir]),
    ];
    let mut data = Importer::default().scan(&sources);
    zuse_usage::pricing::Catalogue::bundled().apply(&mut data, Default::default());
    let codex_rows: Vec<_> = data
        .records
        .iter()
        .filter(|r| r.source_id == "codex")
        .collect();
    assert_eq!(codex_rows.len(), 2);
    // First turn falls inside the Zuse serviceTier="fast" window -> fast=true, priced at $4/M ($0.40 for 100k).
    assert!(codex_rows[0].fast);
    assert_eq!(codex_rows[0].service_tier_known, Some(true));
    assert!((codex_rows[0].cost_usd.unwrap() - 0.4).abs() < 1e-6);
    // Second turn has no rollout tier and no Zuse window -> unknown tier stays unpriced.
    assert!(!codex_rows[1].fast);
    assert_eq!(codex_rows[1].service_tier_known, Some(false));
    assert_eq!(codex_rows[1].cost_usd, None);
}

#[test]
fn ledger_reconciles_stale_codex_ids_while_preserving_pruned_rollouts() {
    let temp = tempfile::tempdir().unwrap();
    let codex_dir = temp.path().join("codex");
    let ledger_path = temp.path().join("usage.sqlite");
    let live_file = codex_dir.join("live.jsonl");
    let pruned_file = codex_dir.join("pruned.jsonl");
    let usage = |input| {
        json!({
            "input_tokens": input,
            "cached_input_tokens": 0,
            "output_tokens": 10,
            "reasoning_output_tokens": 0,
            "total_tokens": input + 10
        })
    };
    lines(
        &live_file,
        &[
            json!({"type":"session_meta","payload":{"id":"s-live","cwd":"/projects/a","service_tier":"default"}}),
            json!({"type":"turn_context","payload":{"model":"gpt-6.1-sol"}}),
            json!({"type":"event_msg","timestamp":"2026-10-23T10:00:00Z","payload":{"type":"token_count","info":{"total_token_usage":usage(100)}}}),
        ],
    );
    lines(
        &pruned_file,
        &[
            json!({"type":"session_meta","payload":{"id":"s-pruned","cwd":"/projects/a","service_tier":"default"}}),
            json!({"type":"turn_context","payload":{"model":"gpt-6.1-sol"}}),
            json!({"type":"event_msg","timestamp":"2026-10-23T09:00:00Z","payload":{"type":"token_count","info":{"total_token_usage":usage(200)}}}),
        ],
    );
    let sources = [Source::new(
        "codex",
        "Codex",
        Format::Codex,
        vec![codex_dir],
    )];
    let mut ledger = zuse_usage::ledger::Ledger::open(&ledger_path).unwrap();
    let first = ledger.merge(Importer::default().scan(&sources)).unwrap();
    assert_eq!(first.records.len(), 2);

    // Inject a legacy duplicate Codex record with the same live provenance file, then delete pruned_file.
    let mut legacy = first.records[0].clone();
    legacy.id = "codex:legacy-dup".into();
    legacy.provenance = live_file.display().to_string();
    let mut injected = zuse_usage::Data::default();
    injected.records.push(legacy);
    let _ = ledger.merge(injected).unwrap();
    std::fs::remove_file(&pruned_file).unwrap();

    // Rescanning reconciles away codex:legacy-dup for live_file while preserving s-pruned.
    let second = ledger.merge(Importer::default().scan(&sources)).unwrap();
    let ids: Vec<&str> = second.records.iter().map(|r| r.id.as_str()).collect();
    assert!(!ids.contains(&"codex:legacy-dup"));
    assert_eq!(second.records.len(), 2);
}

#[test]
fn antigravity_db_extracts_workspace_path_counts_malformed_and_keeps_same_ts_retries() {
    let temp = tempfile::tempdir().unwrap();
    let conv_dir = temp.path().join("conversations");
    std::fs::create_dir_all(&conv_dir).unwrap();
    let db_path = conv_dir.join("ag-sess-1.db");

    // trajectory_metadata_blob: field 1 -> WorkspaceMetadata { field 1: "file:///projects/my%20repo" }
    let mut ws_msg = Vec::new();
    pb_bytes(&mut ws_msg, 1, b"file:///projects/my%20repo");
    let mut traj_blob = Vec::new();
    pb_bytes(&mut traj_blob, 1, &ws_msg);

    // Valid gen_metadata with model, usage, identical created_at timestamp, and distinct request_id.
    let make_meta = |req_id: &str| {
        let mut usage_msg = Vec::new();
        pb_u64(&mut usage_msg, 1, 1037);
        pb_u64(&mut usage_msg, 2, 1000);
        pb_u64(&mut usage_msg, 3, 500);
        pb_bytes(&mut usage_msg, 11, req_id.as_bytes());
        let mut ts_wrap = Vec::new();
        pb_bytes(&mut ts_wrap, 4, &pb_timestamp(1_760_000_000));
        let mut gen_inner = Vec::new();
        pb_u64(&mut gen_inner, 3, 1037);
        pb_bytes(&mut gen_inner, 4, &usage_msg);
        pb_bytes(&mut gen_inner, 9, &ts_wrap);
        pb_bytes(&mut gen_inner, 19, b"gemini-4-hydrogen");
        let mut gen_root = Vec::new();
        pb_bytes(&mut gen_root, 1, &gen_inner);
        gen_root
    };

    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute_batch(
        "CREATE TABLE trajectory_metadata_blob (id TEXT PRIMARY KEY, data BLOB);
         CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB, size INTEGER);
         CREATE TABLE steps (idx INTEGER PRIMARY KEY, metadata BLOB);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO trajectory_metadata_blob (id, data) VALUES ('main', ?1)",
        [&traj_blob],
    )
    .unwrap();
    let m1 = make_meta("req-1");
    conn.execute(
        "INSERT INTO gen_metadata (idx, data, size) VALUES (0, ?1, ?2)",
        rusqlite::params![&m1, m1.len() as i64],
    )
    .unwrap();
    let m2 = make_meta("req-2");
    conn.execute(
        "INSERT INTO gen_metadata (idx, data, size) VALUES (1, ?1, ?2)",
        rusqlite::params![&m2, m2.len() as i64],
    )
    .unwrap();
    // Malformed protobuf (truncated length-delimited payload) must increment skipped.
    let bad: &[u8] = &[0x0a, 0xff, 0xff];
    conn.execute(
        "INSERT INTO gen_metadata (idx, data, size) VALUES (2, ?1, ?2)",
        rusqlite::params![bad, bad.len() as i64],
    )
    .unwrap();
    drop(conn);

    let sources = [Source::new(
        "antigravity",
        "Antigravity",
        Format::Antigravity,
        vec![conv_dir],
    )];
    let data = Importer::default().scan(&sources);
    assert_eq!(data.records.len(), 2);
    assert!(data.records.iter().all(|r| {
        r.workspace_path.as_deref() == Some("/projects/my repo")
            && r.project_path.as_deref() == Some("/projects/my repo")
            && !r.possible_duplicate
    }));
    assert!(
        data.sources
            .iter()
            .filter_map(|s| s.warning.as_deref())
            .any(|w| w.contains("1 usage rows")),
        "expected skipped warning, got {:?}",
        data.sources
    );
}
