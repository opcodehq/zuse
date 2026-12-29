//! Source importers inspect usage metadata without launching a provider or writing its files.
use crate::{
    Data, FundingWindow, Record, ServiceTierWindow, SessionLink, SourceStatus, TokenCounts,
    turns::{OpenedPullRequest, Turn, TurnReader},
};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Claude,
    Codex,
    OpenCode,
    Amp,
    Pi,
    Grok,
    Antigravity,
    Native,
    Legacy,
}
#[derive(Debug, Clone)]
pub struct Source {
    pub id: String,
    pub label: String,
    pub format: Format,
    /// Roots are explicit so isolated profiles and tests never scan another user's history.
    pub roots: Vec<PathBuf>,
}
impl Source {
    pub fn new(id: &str, label: &str, format: Format, roots: Vec<PathBuf>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            format,
            roots,
        }
    }
}
#[derive(Clone)]
struct Parsed {
    modified: Option<SystemTime>,
    size: u64,
    #[cfg(unix)]
    identity: (u64, i64, i64),
    wal_modified: Option<SystemTime>,
    wal_size: Option<u64>,
    format: Format,
    records: Vec<Record>,
    session_links: Vec<SessionLink>,
    funding_windows: Vec<FundingWindow>,
    service_tier_windows: Vec<ServiceTierWindow>,
    turns: Vec<Turn>,
    pull_requests: Vec<OpenedPullRequest>,
    skipped: usize,
}
#[derive(Default)]
pub struct Importer {
    files: HashMap<PathBuf, Parsed>,
}
impl Importer {
    pub fn invalidate(&mut self) {
        self.files.clear();
    }
    pub fn scan(&mut self, sources: &[Source]) -> Data {
        let mut result = Data::default();
        let mut visited = std::collections::HashSet::new();
        for source in sources {
            let mut files = Vec::new();
            for root in &source.roots {
                collect(root, source.format, &mut files);
            }
            files.sort();
            files.dedup();
            let detected = source.roots.iter().any(|p| p.exists());
            let mut records = Vec::new();
            let mut skipped = 0;
            let mut failures = 0;
            for file in &files {
                visited.insert(file.clone());
                match self.read(file, source) {
                    Ok(parsed) => {
                        records.extend(parsed.records);
                        result.session_links.extend(parsed.session_links);
                        result.funding_windows.extend(parsed.funding_windows);
                        result
                            .service_tier_windows
                            .extend(parsed.service_tier_windows);
                        result.turns.extend(parsed.turns);
                        result.pull_requests.extend(parsed.pull_requests);
                        skipped += parsed.skipped;
                    }
                    Err(_) => failures += 1,
                }
            }
            // Claude exports can repeat the same message with a larger completed count.
            let mut identities: BTreeMap<String, Record> = BTreeMap::new();
            for record in records {
                match identities.get(&record.id) {
                    Some(previous)
                        if source.format != Format::Claude
                            || previous.tokens.total() >= record.tokens.total() => {}
                    _ => {
                        identities.insert(record.id.clone(), record);
                    }
                }
            }
            let records: Vec<_> = identities.into_values().collect();
            let warning = if failures > 0 || skipped > 0 {
                Some(format!(
                    "{failures} usage files could not be read; {skipped} usage rows lacked valid counts or timestamps."
                ))
            } else if source.format == Format::Grok {
                Some(
                    "Grok records finished subagent tokens only; main-agent usage is unavailable."
                        .into(),
                )
            } else if source.format == Format::Native {
                Some("Native journals record input/output totals; historical cache counts and prices may be unavailable.".into())
            } else if !detected {
                Some("No local usage source was found.".into())
            } else if records.is_empty() {
                Some("Detected, but no usage rows were found.".into())
            } else {
                None
            };
            result.sources.push(SourceStatus {
                id: source.id.clone(),
                label: source.label.clone(),
                detected,
                record_count: records.len(),
                paths: source
                    .roots
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
                warning,
            });
            result.records.extend(records);
        }
        self.files.retain(|path, _| visited.contains(path));
        result.apply_service_tier_windows();
        result.deduplicate();
        let mut merged: BTreeMap<String, SourceStatus> = BTreeMap::new();
        for status in result.sources.drain(..) {
            match merged.get_mut(&status.id) {
                None => {
                    merged.insert(status.id.clone(), status);
                }
                Some(previous) => {
                    if status.detected && !previous.detected {
                        previous.warning = status.warning.clone();
                    } else if status.detected && previous.detected && status.warning.is_some() {
                        previous.warning = Some(
                            [previous.warning.take(), status.warning]
                                .into_iter()
                                .flatten()
                                .collect::<Vec<_>>()
                                .join(" "),
                        );
                    }
                    previous.detected |= status.detected;
                    previous.paths.extend(status.paths);
                    previous.paths.sort();
                    previous.paths.dedup();
                }
            }
        }
        result.sources = merged
            .into_values()
            .map(|mut status| {
                status.record_count = result
                    .records
                    .iter()
                    .filter(|record| record.source_id == status.id)
                    .count();
                status
            })
            .collect();
        result
    }
    fn read(&mut self, path: &Path, source: &Source) -> Result<Parsed, Box<dyn std::error::Error>> {
        let metadata = fs::metadata(path)?;
        let modified = metadata.modified().ok();
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            (metadata.ino(), metadata.ctime(), metadata.ctime_nsec())
        };
        // SQLite may change through its WAL without changing the database's metadata.
        let database = matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("db" | "sqlite")
        );
        // Only cache per-conversation Antigravity DBs (which are numerous);
        // single-file SQLite sources (OpenCode, Legacy) reopen each scan so a
        // restored DB with identical size and mtime is never served stale.
        let cacheable_db = !database || source.format == Format::Antigravity;
        let (wal_modified, wal_size) = if database {
            let mut wal = path.as_os_str().to_owned();
            wal.push("-wal");
            match fs::metadata(Path::new(&wal)) {
                Ok(m) => (m.modified().ok(), Some(m.len())),
                Err(_) => (None, None),
            }
        } else {
            (None, None)
        };
        if cacheable_db && let Some(cached) = self.files.get(path) {
            #[cfg(unix)]
            let same_identity = cached.identity == identity;
            #[cfg(not(unix))]
            let same_identity = true;
            if cached.modified == modified
                && cached.size == metadata.len()
                && same_identity
                && cached.wal_modified == wal_modified
                && cached.wal_size == wal_size
                && cached.format == source.format
            {
                return Ok(cached.clone());
            }
        }
        let mut parsed = Parsed {
            modified,
            size: metadata.len(),
            #[cfg(unix)]
            identity,
            wal_modified,
            wal_size,
            format: source.format,
            records: Vec::new(),
            session_links: Vec::new(),
            funding_windows: Vec::new(),
            service_tier_windows: Vec::new(),
            turns: Vec::new(),
            pull_requests: Vec::new(),
            skipped: 0,
        };
        if database {
            read_database(path, source, &mut parsed)?;
        } else if matches!(source.format, Format::Amp | Format::OpenCode) {
            let value: Value = serde_json::from_reader(BufReader::new(fs::File::open(path)?))?;
            if source.format == Format::Amp {
                read_amp(&value, path, source, &mut parsed);
            } else if let Some(row) = open_code(&value, path, source) {
                parsed.records.push(row);
            }
        } else {
            let lines = BufReader::new(fs::File::open(path)?)
                .lines()
                .map_while(Result::ok)
                .filter_map(|line| serde_json::from_str::<Value>(&line).ok());
            match source.format {
                Format::Claude => read_claude(lines, path, source, &mut parsed),
                Format::Codex => read_codex(lines, path, source, &mut parsed),
                Format::Pi => read_pi(lines, path, source, &mut parsed),
                Format::Grok => read_grok(lines, path, source, &mut parsed),
                Format::Native => read_native(lines, path, source, &mut parsed),
                _ => {}
            }
        }
        self.files.insert(path.to_owned(), parsed.clone());
        Ok(parsed)
    }
}
fn collect(root: &Path, format: Format, files: &mut Vec<PathBuf>) {
    if root.is_file() {
        if accepted(root, format) {
            files.push(root.to_owned());
        }
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect(&entry.path(), format, files);
        } else if kind.is_file() && accepted(&entry.path(), format) {
            files.push(entry.path());
        }
    }
}
fn accepted(path: &Path, format: Format) -> bool {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    match format {
        Format::OpenCode => name.ends_with(".json") || name == "opencode.db",
        Format::Amp => name.ends_with(".json"),
        Format::Legacy => name.ends_with(".sqlite"),
        Format::Grok => name == "updates.jsonl",
        Format::Antigravity => name.ends_with(".db") && name != "conversation_summaries.db",
        _ => name.ends_with(".jsonl"),
    }
}
fn text(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}
fn number(v: &Value) -> u64 {
    if let Some(text) = v.as_str() {
        return text.parse::<u64>().unwrap_or(0);
    }
    v.as_u64()
        .or_else(|| {
            v.as_f64()
                .filter(|n| n.is_finite() && *n >= 0.)
                .map(|n| n as u64)
        })
        .unwrap_or(0)
}
fn timestamp(v: &Value) -> Option<DateTime<Utc>> {
    if let Some(s) = v.as_str() {
        return DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.with_timezone(&Utc));
    }
    let n = v.as_i64()?;
    DateTime::from_timestamp_millis(if n.abs() < 10_000_000_000 {
        n.checked_mul(1000)?
    } else {
        n
    })
}
fn record(source: &Source, path: &Path, time: DateTime<Utc>, tokens: TokenCounts) -> Record {
    Record {
        id: String::new(),
        source_id: source.id.clone(),
        source_label: source.label.clone(),
        provider_id: source.id.clone(),
        model: "unknown".into(),
        session_id: None,
        harness_session_id: None,
        project_path: None,
        workspace_path: None,
        started_at: time,
        ended_at: time,
        tokens,
        cost_usd: None,
        fast: false,
        service_tier_known: None,
        provenance: path.to_string_lossy().into_owned(),
        confidence: "exact".into(),
        possible_duplicate: false,
    }
}
fn is_fast_service_tier(tier: &str) -> bool {
    matches!(tier, "fast" | "priority" | "ultrafast")
}
fn file_session(path: &Path) -> Option<String> {
    path.file_stem().map(|s| s.to_string_lossy().into_owned())
}
fn read_claude(lines: impl Iterator<Item = Value>, path: &Path, source: &Source, out: &mut Parsed) {
    for v in lines {
        let usage = &v["message"]["usage"];
        if !usage.is_object() || v["isApiErrorMessage"] == true {
            continue;
        }
        let Some(time) = timestamp(&v["timestamp"]) else {
            out.skipped += 1;
            continue;
        };
        let tokens = TokenCounts {
            input_tokens: number(&usage["input_tokens"]),
            output_tokens: number(&usage["output_tokens"]),
            cache_read_tokens: number(&usage["cache_read_input_tokens"]),
            cache_creation_tokens: number(&usage["cache_creation_input_tokens"]),
            reasoning_tokens: 0,
        };
        if tokens.total() == 0 {
            continue;
        }
        let mut row = record(source, path, time, tokens);
        row.model = text(&v["message"]["model"]).unwrap_or(row.model);
        row.session_id = text(&v["sessionId"]).or_else(|| file_session(path));
        row.project_path = text(&v["cwd"]);
        row.workspace_path = row.project_path.clone();
        row.cost_usd = v["costUSD"].as_f64();
        row.fast = usage["speed"] == "fast";
        let identity = text(&v["message"]["id"])
            .map(|id| format!("{id}:{}", v["requestId"].as_str().unwrap_or_default()))
            .unwrap_or_else(|| {
                format!(
                    "{}:{time}:{}",
                    path.display(),
                    serde_json::to_string(&row.tokens).unwrap()
                )
            });
        row.identify(&identity);
        out.records.push(row);
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct CodexCount {
    input: u64,
    cached: u64,
    output: u64,
    reasoning: u64,
    total: u64,
}
impl CodexCount {
    fn parse(v: &Value) -> Option<Self> {
        v.is_object().then(|| Self {
            input: number(&v["input_tokens"]),
            cached: number(
                v.get("cached_input_tokens")
                    .unwrap_or(&v["cache_read_input_tokens"]),
            ),
            output: number(&v["output_tokens"]),
            reasoning: number(&v["reasoning_output_tokens"]),
            total: number(&v["total_tokens"]),
        })
    }
    fn subtract(self, b: Self) -> Self {
        Self {
            input: self.input.saturating_sub(b.input),
            cached: self.cached.saturating_sub(b.cached),
            output: self.output.saturating_sub(b.output),
            reasoning: self.reasoning.saturating_sub(b.reasoning),
            total: self.total.saturating_sub(b.total),
        }
    }
}
fn read_codex(lines: impl Iterator<Item = Value>, path: &Path, source: &Source, out: &mut Parsed) {
    let mut model = "gpt-5".to_owned();
    let mut cwd = None;
    let mut harness_session_id = None;
    let mut previous = CodexCount::default();
    let mut service_tier: Option<bool> = None;
    let session = source
        .roots
        .iter()
        .find_map(|root| path.strip_prefix(root).ok())
        .map(|p| p.with_extension("").to_string_lossy().into_owned())
        .or_else(|| file_session(path));
    for v in lines {
        let p = &v["payload"];
        if v["type"] == "session_meta" {
            harness_session_id = text(&p["id"]).or(harness_session_id);
        }
        if v["type"] == "session_meta" || v["type"] == "turn_context" {
            cwd = text(&p["cwd"]).or(cwd);
            if let Some(tier) = text(&p["service_tier"]) {
                service_tier = Some(is_fast_service_tier(&tier));
            }
        }
        let found = text(&p["info"]["model"])
            .or_else(|| text(&p["info"]["model_name"]))
            .or_else(|| text(&p["info"]["metadata"]["model"]))
            .or_else(|| text(&p["model"]))
            .or_else(|| text(&p["metadata"]["model"]));
        if let Some(found) = found {
            model = found;
        }
        if v["type"] != "event_msg" || p["type"] != "token_count" {
            continue;
        }
        let info = &p["info"];
        let totals = CodexCount::parse(&info["total_token_usage"]);
        if let Some(totals) = totals
            && previous.total > 0
            && totals == previous
        {
            continue;
        }
        let count = CodexCount::parse(&info["last_token_usage"])
            .or_else(|| totals.map(|n| n.subtract(previous)));
        if let Some(totals) = totals {
            previous = totals;
        }
        let Some(count) = count else {
            continue;
        };
        let cached = count.cached.min(count.input);
        let tokens = TokenCounts {
            input_tokens: count.input - cached,
            output_tokens: count.output,
            cache_read_tokens: cached,
            cache_creation_tokens: 0,
            reasoning_tokens: count.reasoning,
        };
        if tokens.total() == 0 {
            continue;
        }
        let Some(time) = timestamp(&v["timestamp"]) else {
            out.skipped += 1;
            continue;
        };
        let mut row = record(source, path, time, tokens);
        row.model = model.clone();
        row.fast = service_tier.unwrap_or(false);
        row.service_tier_known = Some(service_tier.is_some());
        if service_tier.is_none() {
            row.confidence = "estimated".into();
        }
        row.session_id = session.clone();
        row.harness_session_id = harness_session_id.clone();
        row.project_path = cwd.clone();
        row.workspace_path = cwd.clone();
        row.identify(&format!(
            "{time}:{model}:{}:{}",
            serde_json::to_string(&row.tokens).unwrap(),
            count.total
        ));
        out.records.push(row);
    }
}
fn open_code(v: &Value, path: &Path, source: &Source) -> Option<Record> {
    let t = &v["tokens"];
    if !t.is_object() || !v["modelID"].is_string() || !v["providerID"].is_string() {
        return None;
    }
    let tokens = TokenCounts {
        input_tokens: number(&t["input"]),
        output_tokens: number(&t["output"]),
        cache_read_tokens: number(&t["cache"]["read"]),
        cache_creation_tokens: number(&t["cache"]["write"]),
        reasoning_tokens: number(&t["reasoning"]),
    };
    if tokens.total() == 0 {
        return None;
    }
    let mut row = record(source, path, timestamp(&v["time"]["created"])?, tokens);
    row.provider_id = text(&v["providerID"])?;
    row.model = text(&v["modelID"])?;
    row.session_id = text(&v["sessionID"]);
    row.cost_usd = v["cost"].as_f64();
    row.project_path = text(&v["path"]["cwd"]).or_else(|| text(&v["cwd"]));
    row.workspace_path = row.project_path.clone();
    row.identify(v["id"].as_str().unwrap_or(&path.to_string_lossy()));
    Some(row)
}
fn read_amp(v: &Value, path: &Path, source: &Source, out: &mut Parsed) {
    for event in v["usageLedger"]["events"].as_array().into_iter().flatten() {
        let Some(time) = timestamp(&event["timestamp"]) else {
            out.skipped += 1;
            continue;
        };
        let assistant = v["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["role"] == "assistant" && m["messageId"] == event["toMessageId"]);
        let usage = assistant.map(|m| &m["usage"]);
        let get = |key| usage.map(|u| number(&u[key])).unwrap_or(0);
        let tokens = TokenCounts {
            input_tokens: number(&event["tokens"]["input"]),
            output_tokens: number(&event["tokens"]["output"]),
            cache_read_tokens: get("cacheReadInputTokens"),
            cache_creation_tokens: get("cacheCreationInputTokens"),
            reasoning_tokens: 0,
        };
        if tokens.total() == 0 {
            continue;
        }
        let mut row = record(source, path, time, tokens);
        row.model = text(&event["model"]).unwrap_or(row.model);
        row.session_id = text(&v["id"]);
        row.project_path = text(&v["cwd"]);
        row.workspace_path = row.project_path.clone();
        row.identify(&format!("{}:{time}:{}", v["id"], event["toMessageId"]));
        out.records.push(row);
    }
}
fn read_pi(lines: impl Iterator<Item = Value>, path: &Path, source: &Source, out: &mut Parsed) {
    let mut cwd = None;
    for v in lines {
        if v["type"] == "session" {
            cwd = text(&v["cwd"]).or(cwd);
        }
        let m = &v["message"];
        let u = &m["usage"];
        if m["role"] != "assistant" || !u["input"].is_number() || !u["output"].is_number() {
            continue;
        }
        let Some(time) = timestamp(&v["timestamp"]) else {
            out.skipped += 1;
            continue;
        };
        let tokens = TokenCounts {
            input_tokens: number(&u["input"]),
            output_tokens: number(&u["output"]),
            cache_read_tokens: number(&u["cacheRead"]),
            cache_creation_tokens: number(&u["cacheWrite"]),
            reasoning_tokens: 0,
        };
        let mut row = record(source, path, time, tokens);
        row.model = text(&m["model"]).unwrap_or(row.model);
        row.session_id = file_session(path);
        row.project_path = cwd.clone();
        row.workspace_path = cwd.clone();
        row.cost_usd = u["cost"]["total"].as_f64();
        row.identify(&format!(
            "{:?}:{time}:{}",
            row.session_id,
            serde_json::to_string(&row.tokens).unwrap()
        ));
        out.records.push(row);
    }
}
fn read_grok(lines: impl Iterator<Item = Value>, path: &Path, source: &Source, out: &mut Parsed) {
    let summary = path
        .parent()
        .map(|p| p.join("summary.json"))
        .and_then(|p| fs::File::open(p).ok())
        .and_then(|f| serde_json::from_reader::<_, Value>(f).ok())
        .unwrap_or(Value::Null);
    for v in lines {
        let p = &v["params"];
        let u = &p["update"];
        if u["sessionUpdate"] != "subagent_finished" {
            continue;
        }
        let tokens = number(&u["tokens_used"]);
        if tokens == 0 {
            continue;
        }
        let Some(time) = timestamp(&v["timestamp"]).or_else(|| timestamp(&summary["created_at"]))
        else {
            out.skipped += 1;
            continue;
        };
        let mut row = record(
            source,
            path,
            time,
            TokenCounts {
                input_tokens: tokens,
                ..Default::default()
            },
        );
        row.model = text(&summary["current_model_id"]).unwrap_or_else(|| "grok-build".into());
        row.session_id = text(&p["sessionId"]);
        row.project_path = text(&summary["info"]["cwd"]);
        row.workspace_path = row.project_path.clone();
        row.confidence = "estimated".into();
        row.identify(&format!(
            "{:?}:{time}:{}:{tokens}",
            row.session_id,
            u.get("child_session_id")
                .or_else(|| u.get("subagent_id"))
                .unwrap_or(&Value::Null)
        ));
        out.records.push(row);
    }
}
pub fn source_for_harness(harness: zuse_protocol::HarnessId) -> Option<&'static str> {
    use zuse_protocol::HarnessId::*;
    match harness {
        ClaudeCode => Some("claude"),
        Codex => Some("codex"),
        Opencode => Some("opencode"),
        Pi => Some("pi"),
        Grok => Some("grok"),
        Antigravity => Some("antigravity"),
        _ => None,
    }
}

fn read_native(lines: impl Iterator<Item = Value>, path: &Path, source: &Source, out: &mut Parsed) {
    let mut model = "unknown".to_owned();
    let mut cwd = None;
    let mut native = false;
    let mut codex_session = None;
    let mut funded_turn = None;
    let mut tier_turn: Option<(DateTime<Utc>, bool)> = None;
    let mut turns = TurnReader::new(file_session(path).unwrap_or_default());
    for v in lines {
        let e = &v["event"];
        if let Some(at) = timestamp(&v["at"]) {
            turns.read(at, e);
        }
        if e["type"] == "sessionStarted" {
            model = text(&e["model"]).unwrap_or(model);
            cwd = text(&e["cwd"]).or(cwd);
            native = e["harness"] == "zuse";
            codex_session = (e["harness"] == "codex")
                .then(|| text(&e["sessionId"]))
                .flatten();
            funded_turn = None;
            tier_turn = None;
            if let Some(chat_id) = file_session(path)
                && let Some(session_id) = text(&e["sessionId"])
                && let Ok(harness) = serde_json::from_value(e["harness"].clone())
                && let Some(source_id) = source_for_harness(harness)
            {
                out.session_links.push(SessionLink {
                    chat_id,
                    source_id: source_id.into(),
                    session_id,
                });
            }
        }
        if e["type"] == "requestUsage"
            && let Some(start) = timestamp(&v["at"])
        {
            if let Ok(funding) = serde_json::from_value(e["details"]["fundingSource"].clone()) {
                funded_turn = Some((start, funding));
            }
            if let Some(tier) = text(&e["details"]["serviceTier"]) {
                // Close any earlier open turn window at the start of the new turn.
                if let Some((prev_start, prev_fast)) = tier_turn.take()
                    && let Some(chat_id) = file_session(path)
                    && let Some(session_id) = codex_session.as_ref()
                {
                    out.service_tier_windows.push(ServiceTierWindow {
                        chat_id,
                        session_id: session_id.clone(),
                        start: prev_start,
                        end: start,
                        fast: prev_fast,
                    });
                }
                tier_turn = Some((start, is_fast_service_tier(&tier)));
            }
        }
        if e["type"] == "done"
            && let Some(end) = timestamp(&v["at"])
            && let Some(chat_id) = file_session(path)
            && let Some(session_id) = codex_session.as_ref()
        {
            if let Some((start, funding)) = funded_turn.take() {
                out.funding_windows.push(FundingWindow {
                    chat_id: chat_id.clone(),
                    session_id: session_id.clone(),
                    start,
                    end,
                    funding,
                });
            }
            if let Some((start, fast)) = tier_turn.take() {
                out.service_tier_windows.push(ServiceTierWindow {
                    chat_id,
                    session_id: session_id.clone(),
                    start,
                    end,
                    fast,
                });
            }
        }
        if e["type"] != "usage" || !native {
            continue;
        }
        let Some(time) = timestamp(&v["at"]) else {
            out.skipped += 1;
            continue;
        };
        let mut row = record(
            source,
            path,
            time,
            TokenCounts {
                input_tokens: number(&e["inputTokens"]),
                output_tokens: number(&e["outputTokens"]),
                ..Default::default()
            },
        );
        row.model = model.clone();
        row.session_id = file_session(path);
        row.project_path = cwd.clone();
        row.workspace_path = cwd.clone();
        row.confidence = "partial".into();
        row.identify(&format!("journal:{}:{}", path.display(), v["seq"]));
        out.records.push(row);
    }
    if let Some((start, fast)) = tier_turn.take()
        && let Some(chat_id) = file_session(path)
        && let Some(session_id) = codex_session
    {
        out.service_tier_windows.push(ServiceTierWindow {
            chat_id,
            session_id,
            start,
            end: DateTime::<Utc>::MAX_UTC,
            fast,
        });
    }
    turns.finish();
    out.turns = turns.turns;
    out.pull_requests = turns.pull_requests;
}
fn read_database(
    path: &Path,
    source: &Source,
    out: &mut Parsed,
) -> Result<(), Box<dyn std::error::Error>> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(std::time::Duration::from_millis(500))?;
    if source.format == Format::Antigravity {
        return read_antigravity_db(&db, path, source, out);
    }
    if source.format == Format::OpenCode {
        let mut statement = db.prepare("SELECT id, session_id, data FROM message")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for (id, session, data) in rows.flatten() {
            if let Ok(mut value) = serde_json::from_str::<Value>(&data) {
                if !value.is_object() {
                    continue;
                }
                value["id"] = id.into();
                if value["sessionID"].is_null() {
                    value["sessionID"] = session.into();
                }
                if let Some(record) = open_code(&value, path, source) {
                    out.records.push(record);
                }
            }
        }
    } else {
        let mut statement=db.prepare("SELECT m.id,m.session_id,m.content_json,m.created_at,s.provider_id,s.model,p.path FROM messages m LEFT JOIN sessions s ON s.id=m.session_id LEFT JOIN projects p ON p.id=s.project_id WHERE m.kind='usage' ORDER BY m.created_at")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let content: String = row.get(2)?;
            let Ok(v) = serde_json::from_str::<Value>(&content) else {
                continue;
            };
            let time = row
                .get::<_, String>(3)
                .ok()
                .and_then(|s| timestamp(&Value::String(s)))
                .or_else(|| {
                    row.get::<_, i64>(3)
                        .ok()
                        .and_then(|n| timestamp(&Value::from(n)))
                });
            let Some(time) = time else {
                out.skipped += 1;
                continue;
            };
            let tokens = TokenCounts {
                input_tokens: number(&v["inputTokens"]),
                output_tokens: number(&v["outputTokens"]),
                cache_read_tokens: number(&v["cacheReadTokens"]),
                cache_creation_tokens: number(&v["cacheCreationTokens"]),
                reasoning_tokens: number(&v["reasoningTokens"]),
            };
            let mut record = record(source, path, time, tokens);
            record.session_id = row.get(1)?;
            record.provider_id = row
                .get::<_, Option<String>>(4)?
                .unwrap_or_else(|| "zuse".into());
            record.model = text(&v["model"])
                .or(row.get::<_, Option<String>>(5)?)
                .unwrap_or(record.model);
            record.project_path = row.get(6)?;
            record.workspace_path = record.project_path.clone();
            record.cost_usd = v["costUsd"].as_f64();
            record.identify(&row.get::<_, String>(0)?);
            out.records.push(record);
        }
    }
    Ok(())
}

// ── Antigravity conversation SQLite protobuf importer ───────────────────────

enum ProtoVal<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

type ProtoFields<'a> = HashMap<u32, Vec<ProtoVal<'a>>>;

fn decode_proto<'a>(bytes: &'a [u8], wanted: &[u32]) -> Result<ProtoFields<'a>, &'static str> {
    let mut out: ProtoFields<'a> = HashMap::new();
    let mut offset = 0usize;
    let read_varint = |offset: &mut usize| -> Result<u64, &'static str> {
        let mut value = 0u64;
        for shift in (0..70).step_by(7) {
            let byte = *bytes.get(*offset).ok_or("truncated varint")?;
            *offset += 1;
            if shift == 63 && byte > 1 {
                return Err("varint overflow");
            }
            value |= ((byte & 0x7f) as u64) << shift;
            if byte < 0x80 {
                return Ok(value);
            }
        }
        Err("varint too long")
    };
    while offset < bytes.length_checked() {
        let tag = read_varint(&mut offset)?;
        let field = (tag >> 3) as u32;
        let wire = (tag & 7) as u8;
        if field == 0 {
            return Err("invalid protobuf field 0");
        }
        let val = match wire {
            0 => ProtoVal::Varint(read_varint(&mut offset)?),
            1 => {
                if bytes.len() - offset < 8 {
                    return Err("truncated fixed64");
                }
                offset += 8;
                continue;
            }
            5 => {
                if bytes.len() - offset < 4 {
                    return Err("truncated fixed32");
                }
                offset += 4;
                continue;
            }
            2 => {
                let len = read_varint(&mut offset)? as usize;
                if bytes.len() - offset < len {
                    return Err("truncated length-delimited field");
                }
                let slice = &bytes[offset..offset + len];
                offset += len;
                if !wanted.contains(&field) {
                    continue;
                }
                ProtoVal::Bytes(slice)
            }
            _ => return Err("unsupported protobuf wire type"),
        };
        if wanted.contains(&field) {
            out.entry(field).or_default().push(val);
        }
    }
    Ok(out)
}

trait SliceLen {
    fn length_checked(&self) -> usize;
}
impl SliceLen for [u8] {
    fn length_checked(&self) -> usize {
        self.len()
    }
}

fn proto_u64(fields: &ProtoFields<'_>, key: u32) -> u64 {
    match fields.get(&key).and_then(|v| v.first()) {
        Some(ProtoVal::Varint(n)) => *n,
        _ => 0,
    }
}

fn proto_bytes<'a>(fields: &ProtoFields<'a>, key: u32) -> Option<&'a [u8]> {
    match fields.get(&key).and_then(|v| v.first()) {
        Some(ProtoVal::Bytes(b)) => Some(b),
        _ => None,
    }
}

fn proto_text(fields: &ProtoFields<'_>, key: u32) -> String {
    proto_bytes(fields, key)
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

fn proto_timestamp_ms(bytes: &[u8]) -> Option<i64> {
    let ts = decode_proto(bytes, &[1, 2]).ok()?;
    let secs = proto_u64(&ts, 1) as i64;
    let nanos = proto_u64(&ts, 2) as i64;
    (secs > 0).then(|| secs.saturating_mul(1000).saturating_add(nanos / 1_000_000))
}

fn antigravity_model_id_name(id: u64) -> Option<&'static str> {
    Some(match id {
        246 => "gemini-2.5-pro",
        312 => "gemini-2.5-flash",
        313 | 329 => "gemini-2.5-flash-thinking",
        330 => "gemini-2.5-flash-lite",
        281 | 282 => "claude-sonnet-4",
        290 | 291 => "claude-opus-4",
        333 | 334 => "claude-sonnet-4-5",
        340 | 341 => "claude-haiku-4-5",
        342 => "gpt-oss-120b-medium",
        1026 => "claude-opus-4-6",
        1035 => "claude-sonnet-4-6",
        1016 | 1036 | 1037 => "gemini-3.1-pro",
        1018 | 1084 | 1047 => "gemini-3-flash-preview",
        1020 => "gemini-3.5-flash-medium",
        1021 => "gemini-3.1-flash-image",
        1050 => "gemini-3.1-flash-lite",
        1071 => "gemini-3.6-flash-high",
        1072 => "gemini-3.6-flash-medium",
        1073 => "gemini-3.6-flash-low",
        1132 | 1133 => "gemini-3.5-flash-high",
        1187 => "gemini-3.5-flash-extra-low",
        1196 | 1266 => "gemini-3.6-flash",
        1298 => "gemini-3.7-flash-high",
        1299 => "gemini-3.7-flash-medium",
        1300 => "gemini-3.7-flash-low",
        1301 => "gemini-3.7-flash-tiered",
        1318 => "gemini-3.8-flash-high",
        1319 => "gemini-3.8-flash-medium",
        1320 => "gemini-3.8-flash-low",
        1322 => "gemini-3.8-flash-tiered",
        1402 => "claude-opus-5-5",
        1417..=1419 => "gemini-4-argon",
        1427 | 1437 => "gemini-4-carbon",
        1525..=1527 => "gemini-4-hydrogen",
        1532 | 1533 => "gemini-4-neon",
        1537 => "gemini-pro-orchestrator-neon",
        1667 => "gemini-pro-orchestrator",
        1669 => "gemini-4-hydrogen-orchestrator",
        1681 => "gemini-pro-orchestrator-argon",
        _ => return None,
    })
}

fn normalize_antigravity_model_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    // Convert trailing parenthetical e.g. "Gemini 3.7 Flash (High)" -> "gemini-3.7-flash-high".
    let normalized = if let Some(open) = lower.rfind('(')
        && lower.ends_with(')')
    {
        let head = lower[..open].trim();
        let inner = lower[open + 1..lower.len() - 1].trim();
        if inner.is_empty() {
            head.to_owned()
        } else {
            format!("{head}-{inner}")
        }
    } else {
        lower
    };
    let collapsed = normalized.split_whitespace().collect::<Vec<_>>().join("-");
    if let Some(rest) = collapsed.strip_prefix("claude-") {
        // "claude-4.5-sonnet" -> "claude-sonnet-4-5"
        let parts: Vec<&str> = rest.split('-').collect();
        if parts.len() >= 2
            && parts[0].chars().next().is_some_and(|c| c.is_ascii_digit())
            && matches!(parts[1], "sonnet" | "opus" | "haiku")
        {
            let mut reordered = vec!["claude", parts[1], parts[0]];
            reordered.extend_from_slice(&parts[2..]);
            return reordered.join("-").replace('.', "-");
        }
        return collapsed.replace('.', "-");
    }
    collapsed
}

fn is_concrete_antigravity_model(model: &str) -> bool {
    let concrete_prefix = model.starts_with("gemini-")
        && model
            .strip_prefix("gemini-")
            .is_some_and(|r| r.chars().next().is_some_and(|c| c.is_ascii_digit()))
        || ["claude-sonnet-", "claude-opus-", "claude-haiku-"]
            .iter()
            .any(|p| {
                model
                    .strip_prefix(p)
                    .is_some_and(|r| r.chars().next().is_some_and(|c| c.is_ascii_digit()))
            })
        || model.starts_with("gpt-");
    concrete_prefix
        && !matches!(
            model,
            "gemini-3-flash-agent"
                | "gemini-3-flash-agent-a"
                | "gemini-3-flash-agent-b"
                | "gemini-3-flash-a"
                | "gemini-3-flash-b"
        )
}

struct AntigravityUsageEntry {
    model_id: u64,
    tokens: TokenCounts,
    keys: Vec<String>,
}

struct AntigravityMetadata {
    model: String,
    model_id: u64,
    timestamp_ms: Option<i64>,
    usages: Vec<AntigravityUsageEntry>,
}

fn decode_antigravity_usage(bytes: &[u8]) -> Option<AntigravityUsageEntry> {
    let u = decode_proto(bytes, &[1, 2, 3, 4, 5, 7, 9, 10, 11, 12]).ok()?;
    let output = proto_u64(&u, 3).max(proto_u64(&u, 9).saturating_add(proto_u64(&u, 10)));
    let tokens = TokenCounts {
        input_tokens: proto_u64(&u, 2),
        cache_read_tokens: proto_u64(&u, 5),
        cache_creation_tokens: proto_u64(&u, 4),
        output_tokens: output,
        reasoning_tokens: output.min(proto_u64(&u, 9)),
    };
    if tokens.total() == 0 {
        return None;
    }
    let keys = [11u32, 12, 7]
        .into_iter()
        .filter_map(|field| {
            let id = proto_text(&u, field);
            (!id.is_empty()).then(|| format!("antigravity:{field}:{id}"))
        })
        .collect();
    Some(AntigravityUsageEntry {
        model_id: proto_u64(&u, 1),
        tokens,
        keys,
    })
}

fn decode_antigravity_metadata(
    bytes: &[u8],
    is_step: bool,
) -> Result<AntigravityMetadata, &'static str> {
    let data = if is_step {
        decode_proto(bytes, &[1, 8, 9, 24, 28])?
    } else {
        let root = decode_proto(bytes, &[1])?;
        let inner = proto_bytes(&root, 1).ok_or("missing gen_metadata inner message")?;
        decode_proto(inner, &[3, 4, 9, 17, 19, 21])?
    };
    let step_model = if is_step {
        proto_bytes(&data, 24).and_then(|b| decode_proto(b, &[1, 8, 12]).ok())
    } else {
        None
    };
    let primary_usage =
        proto_bytes(&data, if is_step { 9 } else { 4 }).and_then(decode_antigravity_usage);
    let primary_model_id = primary_usage.as_ref().map(|u| u.model_id).unwrap_or(0);
    let mut usages = Vec::new();
    if let Some(u) = primary_usage {
        usages.push(u);
    }
    if let Some(retries) = data.get(if is_step { &28 } else { &17 }) {
        for retry in retries {
            if let ProtoVal::Bytes(retry_bytes) = retry
                && let Ok(retry_fields) = decode_proto(retry_bytes, &[2])
                && let Some(retry_usage_bytes) = proto_bytes(&retry_fields, 2)
                && let Some(u) = decode_antigravity_usage(retry_usage_bytes)
            {
                usages.push(u);
            }
        }
    }
    let raw_names = if is_step {
        step_model
            .as_ref()
            .map(|m| [proto_text(m, 12), proto_text(m, 8)])
            .unwrap_or_default()
    } else {
        [proto_text(&data, 19), proto_text(&data, 21)]
    };
    let normalized_names: Vec<String> = raw_names
        .iter()
        .map(|n| normalize_antigravity_model_name(n))
        .collect();
    let model = normalized_names
        .iter()
        .find(|n| is_concrete_antigravity_model(n))
        .or_else(|| {
            normalized_names
                .iter()
                .find(|n| !n.is_empty() && !n.starts_with("model_") && !n.starts_with("model-"))
        })
        .cloned()
        .unwrap_or_default();
    let model_id = if is_step {
        step_model.as_ref().map(|m| proto_u64(m, 1)).unwrap_or(0)
    } else {
        proto_u64(&data, 3)
    };
    let model_id = if model_id != 0 {
        model_id
    } else {
        primary_model_id
    };
    let timestamp_ms = if is_step {
        proto_bytes(&data, 8)
            .and_then(proto_timestamp_ms)
            .or_else(|| proto_bytes(&data, 1).and_then(proto_timestamp_ms))
    } else {
        proto_bytes(&data, 9)
            .and_then(|wrapper| decode_proto(wrapper, &[4]).ok())
            .and_then(|w| proto_bytes(&w, 4).and_then(proto_timestamp_ms))
    };
    Ok(AntigravityMetadata {
        model,
        model_id,
        timestamp_ms,
        usages,
    })
}

fn file_uri_to_path(uri: &str) -> Option<String> {
    let raw = uri
        .strip_prefix("file://localhost")
        .or_else(|| uri.strip_prefix("file://"))?;
    let mut decoded = Vec::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            decoded.push(byte);
            i += 3;
            continue;
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    let path = String::from_utf8(decoded).ok()?;
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    // Strip leading slash on Windows drive URIs like `/C:/repo`.
    let normalized = if trimmed.len() >= 3
        && trimmed.as_bytes()[0] == b'/'
        && trimmed.as_bytes()[1].is_ascii_alphabetic()
        && trimmed.as_bytes()[2] == b':'
    {
        &trimmed[1..]
    } else {
        trimmed
    };
    Some(normalized.to_owned())
}

fn decode_antigravity_trajectory_meta(
    bytes: &[u8],
) -> (Option<i64>, Option<String>, Option<String>) {
    let Ok(fields) = decode_proto(bytes, &[1, 2, 7]) else {
        return (None, None, None);
    };
    let trajectory_ms = proto_bytes(&fields, 2).and_then(proto_timestamp_ms);
    let mut workspace_path = None;
    let mut project_path = None;
    if let Some(ws_bytes) = proto_bytes(&fields, 1)
        && let Ok(ws) = decode_proto(ws_bytes, &[1, 2])
    {
        workspace_path = file_uri_to_path(&proto_text(&ws, 1));
        project_path = file_uri_to_path(&proto_text(&ws, 2));
    }
    if workspace_path.is_none()
        && let Some(vals) = fields.get(&7)
    {
        for val in vals {
            if let ProtoVal::Bytes(b) = val
                && let Ok(s) = std::str::from_utf8(b)
                && let Some(path) = file_uri_to_path(s)
                && !path.ends_with("/skills")
            {
                workspace_path = Some(path);
                break;
            }
        }
    }
    if project_path.is_none() {
        project_path = workspace_path.clone();
    }
    if workspace_path.is_none() {
        workspace_path = project_path.clone();
    }
    (trajectory_ms, project_path, workspace_path)
}

fn read_antigravity_db(
    db: &Connection,
    path: &Path,
    source: &Source,
    out: &mut Parsed,
) -> Result<(), Box<dyn std::error::Error>> {
    let tx = db.unchecked_transaction()?;
    let tables: std::collections::HashSet<String> = {
        let mut table_stmt = tx.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?;
        let rows = table_stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .filter_map(Result::ok)
            .collect();
        rows
    };
    if !tables.contains("gen_metadata") && !tables.contains("steps") {
        return Ok(());
    }
    let session_id = file_session(path).unwrap_or_default();
    let fallback_ms = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let (trajectory_ms, project_path, workspace_path) =
        if tables.contains("trajectory_metadata_blob") {
            tx.query_row(
                "SELECT data FROM trajectory_metadata_blob WHERE id = 'main' LIMIT 1",
                [],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .ok()
            .map(|bytes| decode_antigravity_trajectory_meta(&bytes))
            .unwrap_or((None, None, None))
        } else {
            (None, None, None)
        };

    let mut generations: Vec<(i64, AntigravityMetadata)> = Vec::new();
    if tables.contains("gen_metadata") {
        let mut stmt = tx.prepare("SELECT idx, data FROM gen_metadata ORDER BY idx")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let idx: i64 = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            match decode_antigravity_metadata(&blob, false) {
                Ok(meta) => generations.push((idx, meta)),
                Err(_) => out.skipped += 1,
            }
        }
    }
    let mut steps: Vec<(i64, AntigravityMetadata)> = Vec::new();
    if tables.contains("steps") {
        let mut stmt =
            tx.prepare("SELECT idx, metadata FROM steps WHERE metadata IS NOT NULL ORDER BY idx")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let idx: i64 = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            match decode_antigravity_metadata(&blob, true) {
                Ok(meta) => steps.push((idx, meta)),
                Err(_) => out.skipped += 1,
            }
        }
    }
    drop(tx);

    // Learn model_id -> concrete name within this DB when names are present.
    let mut learned_models: HashMap<u64, String> = HashMap::new();
    for (_, meta) in generations.iter().chain(steps.iter()) {
        if meta.model_id != 0 && is_concrete_antigravity_model(&meta.model) {
            learned_models
                .entry(meta.model_id)
                .or_insert_with(|| meta.model.clone());
        }
    }
    let gen_by_idx: HashMap<i64, &AntigravityMetadata> =
        generations.iter().map(|(idx, meta)| (*idx, meta)).collect();

    struct Candidate {
        record: Record,
        model_quality: u8,
        timestamp_quality: u8,
        keys: Vec<String>,
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    for (src_kind, entries) in [("step", &steps), ("generation", &generations)] {
        for (entry_idx, (idx, meta)) in entries.iter().enumerate() {
            for (usage_idx, usage) in meta.usages.iter().enumerate() {
                let model_id = if usage.model_id != 0 {
                    usage.model_id
                } else {
                    meta.model_id
                };
                let enclosing_gen = (src_kind == "step")
                    .then(|| gen_by_idx.get(idx).copied())
                    .flatten();
                let matches = |m: &AntigravityMetadata| model_id == 0 || m.model_id == model_id;
                let model = if matches(meta) && !meta.model.is_empty() {
                    meta.model.clone()
                } else if let Some(g) = enclosing_gen
                    && matches(g)
                    && !g.model.is_empty()
                {
                    g.model.clone()
                } else if let Some(learned) = learned_models.get(&model_id) {
                    learned.clone()
                } else if let Some(known) = antigravity_model_id_name(model_id) {
                    known.to_owned()
                } else {
                    "unknown".to_owned()
                };
                let ts_ms = meta.timestamp_ms.or(trajectory_ms).unwrap_or(fallback_ms);
                let Some(time) = DateTime::from_timestamp_millis(ts_ms) else {
                    out.skipped += 1;
                    continue;
                };
                let mut row = record(source, path, time, usage.tokens.clone());
                row.model = model.clone();
                row.session_id = Some(session_id.clone());
                row.harness_session_id = Some(session_id.clone());
                row.project_path = project_path.clone();
                row.workspace_path = workspace_path.clone();
                let dedupe_key = usage.keys.first().cloned().unwrap_or_else(|| {
                    format!("antigravity:{session_id}:{src_kind}:{entry_idx}:{usage_idx}")
                });
                row.identify(&dedupe_key);
                let model_quality = if is_concrete_antigravity_model(&model) {
                    4
                } else if !model.is_empty() && model != "unknown" {
                    1
                } else {
                    0
                };
                let timestamp_quality = if meta.timestamp_ms.is_some() {
                    2
                } else if trajectory_ms.is_some() {
                    1
                } else {
                    0
                };
                candidates.push(Candidate {
                    record: row,
                    model_quality,
                    timestamp_quality,
                    keys: usage.keys.clone(),
                });
            }
        }
    }

    // Deduplicate across steps & gen_metadata sharing any usage key (11/12/7),
    // keeping the entry with the highest model/timestamp quality.
    let mut kept: Vec<Candidate> = Vec::new();
    let mut key_to_idx: HashMap<String, usize> = HashMap::new();
    for cand in candidates {
        let existing_idx = cand.keys.iter().find_map(|k| key_to_idx.get(k).copied());
        match existing_idx {
            Some(i) => {
                let better = (cand.model_quality, cand.timestamp_quality)
                    > (kept[i].model_quality, kept[i].timestamp_quality);
                let new_keys = cand.keys.clone();
                if better {
                    kept[i] = cand;
                }
                for k in new_keys {
                    key_to_idx.entry(k).or_insert(i);
                }
            }
            None => {
                let i = kept.len();
                for k in &cand.keys {
                    key_to_idx.insert(k.clone(), i);
                }
                kept.push(cand);
            }
        }
    }
    out.records.extend(kept.into_iter().map(|c| c.record));
    Ok(())
}
