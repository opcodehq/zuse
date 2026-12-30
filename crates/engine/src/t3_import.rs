//! Import projects and threads from T3 Code's local database.
//!
//! Its files are only read: the import works on a private copy that is
//! deleted afterwards. Ids are derived from T3 Code's own, and a thread that
//! was imported once is never imported again, so repeating the import only
//! adds what is new and leaves chats continued (or deleted) in Zuse alone.
//!
//! T3 Code has two database formats. The newer one starts as a copy of the
//! older and keeps its tables, because it moves each old conversation over
//! only when the thread is opened. Both are read here the same way: new
//! tables where they exist, then whatever only the old ones have.
use crate::desktop_import::{Destination, private_json};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OpenFlags, params_from_iter};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, PoisonError},
};
use zuse_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry, SidecarPayload};
use zuse_protocol::presentation::words::ATTACHMENT;
use zuse_protocol::{
    AgentEvent, AttentionPolicy, Chat, ChatConfig, HarnessId, SandboxLevel, Space, TodoItem,
    TodoStatus, ToolCall, ToolDiff,
    t3_import::{Report, Run, Status},
};

/// How many threads are imported between two saves.
const BATCH: usize = 25;
/// The prefix T3 Code gives items it moved from its older format.
const MOVED: &str = "migration:v1:turn-item:";
/// T3 Code settles a thread nobody touched for this long unless told otherwise.
const SETTLE_AFTER_DAYS: i64 = 7;

fn id(kind: &str, original: &str) -> String {
    format!("t3_{kind}_{:x}", Sha256::digest(original.as_bytes()))
}
/// The id of a project or thread row. Computers share a workspace and may hold
/// copies of the same T3 Code data, so each computer's rows are its own.
fn row_id(destination: &Destination, kind: &str, original: &str) -> String {
    id(kind, &format!("{}:{original}", destination.device_id))
}
fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v[key].as_str().filter(|s| !s.trim().is_empty())
}
fn time(v: &Value, key: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text(v, key)?)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}
fn parsed(v: &Value, key: &str) -> Value {
    text(v, key)
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or(Value::Null)
}

// ── the job ─────────────────────────────────────────────────────────────────

fn runs() -> std::sync::MutexGuard<'static, HashMap<PathBuf, Run>> {
    static RUNS: OnceLock<Mutex<HashMap<PathBuf, Run>>> = OnceLock::new();
    RUNS.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}
/// Claims the profile's import. False while one is running.
pub(crate) fn begin(profile: &Path) -> bool {
    let mut runs = runs();
    if matches!(runs.get(profile), Some(Run::Running { .. })) {
        return false;
    }
    runs.insert(
        profile.to_owned(),
        Run::Running {
            completed: 0,
            total: 0,
        },
    );
    true
}
pub(crate) fn set_run(profile: &Path, run: Run) {
    runs().insert(profile.to_owned(), run);
}

/// T3 Code's data folder on this computer.
pub(crate) fn source() -> Option<PathBuf> {
    let base = std::env::var_os("T3CODE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::repos::home_dir().join(".t3"));
    let source = base.join("userdata");
    database(&source).map(|_| source)
}
fn database(source: &Path) -> Option<PathBuf> {
    ["statev2.sqlite", "state.sqlite"]
        .into_iter()
        .map(|name| source.join(name))
        .find(|path| path.is_file())
}

pub(crate) fn status(destination: &Destination) -> Result<Status> {
    let run = runs()
        .get(&destination.profile_root)
        .cloned()
        .unwrap_or_default();
    let Some(source) = source() else {
        return Ok(Status {
            run,
            ..Default::default()
        });
    };
    // Counting reads every thread row; a client asks several times a second
    // while the import runs and only needs its progress then.
    if matches!(run, Run::Running { .. }) {
        return Ok(Status {
            found: true,
            run,
            ..Default::default()
        });
    }
    count(destination, &source, run)
}
fn count(destination: &Destination, source: &Path, run: Run) -> Result<Status> {
    let reader = Reader::open(source, &database(source).context("T3 Code data is gone")?)?;
    let done = Receipts::load(&destination.profile_root)?;
    let threads = reader.threads()?;
    Ok(Status {
        found: true,
        projects: reader.projects.len(),
        remaining: threads.iter().filter(|t| !done.has(&t.id)).count(),
        threads: threads.len(),
        run,
    })
}

/// The T3 Code ids of everything imported so far.
struct Receipts {
    path: PathBuf,
    ids: BTreeSet<String>,
}
impl Receipts {
    fn load(profile: &Path) -> Result<Self> {
        let path = profile.join("t3-import").join("imported.json");
        let ids = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { path, ids })
    }
    fn has(&self, id: &str) -> bool {
        self.ids.contains(id)
    }
    /// Saved only after the chats it names are on disk.
    fn save(&self, destination: &Destination) -> Result<()> {
        destination.workspace.flush_checked()?;
        private_json(&self.path, &json!(self.ids))
    }
}

/// A private copy of the database, deleted when the import ends.
struct Copy(PathBuf);
impl Copy {
    fn take(database: &Path, folder: &Path) -> Result<Self> {
        std::fs::create_dir_all(folder)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
        }
        let copy = Self(folder.join("source.sqlite3"));
        // One an interrupted import left behind.
        copy.remove();
        let from = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        from.busy_timeout(std::time::Duration::from_secs(10))?;
        let mut to = Connection::open(&copy.0)?;
        // In one step: a copy in slices starts over whenever T3 Code writes.
        let step = rusqlite::backup::Backup::new(&from, &mut to)?.step(-1)?;
        ensure!(
            step == rusqlite::backup::StepResult::Done,
            "T3 Code is busy. Try again in a moment."
        );
        Ok(copy)
    }
    fn remove(&self) {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut path = self.0.clone().into_os_string();
            path.push(suffix);
            let _ = std::fs::remove_file(path);
        }
    }
}
impl Drop for Copy {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Imports what is new. Returns the report and the repositories its projects use.
pub(crate) fn import(destination: &Destination, source: &Path) -> Result<(Report, Vec<String>)> {
    let sessions = crate::external_chats::session_files().into_iter().collect();
    import_with(destination, source, &sessions)
}
fn import_with(
    destination: &Destination,
    source: &Path,
    sessions: &HashSet<(HarnessId, String)>,
) -> Result<(Report, Vec<String>)> {
    let folder = destination.profile_root.join("t3-import");
    let copy = Copy::take(&database(source).context("T3 Code data is gone")?, &folder)?;
    let reader = Reader::open(source, &copy.0)?;
    let mut receipts = Receipts::load(&destination.profile_root)?;
    let mut report = Report::default();

    let threads: Vec<Thread> = reader
        .threads()?
        .into_iter()
        .filter(|t| !receipts.has(&t.id))
        .collect();
    let (spaces, repositories) = projects(destination, &reader, &threads, &mut receipts)?;
    let attachments = Attachments::new(source, &destination.profile_root)?;

    for (index, thread) in threads.iter().enumerate() {
        set_run(
            &destination.profile_root,
            Run::Running {
                completed: index,
                total: threads.len(),
            },
        );
        // Deleted after an import that stopped before saving its receipts.
        if destination
            .workspace
            .chat_deleted(&row_id(destination, "thread", &thread.id))
        {
            receipts.ids.insert(thread.id.clone());
            continue;
        }
        match import_thread(
            destination,
            &reader,
            thread,
            &spaces,
            &attachments,
            sessions,
        ) {
            Ok(imported) => {
                report.threads += 1;
                report.archived += usize::from(thread.archived);
                report.settled += usize::from(imported == Some(Quiet::Settled));
                report.snoozed += usize::from(imported == Some(Quiet::Snoozed));
                receipts.ids.insert(thread.id.clone());
            }
            // One damaged thread must not keep the others out.
            Err(error) => {
                tracing::warn!(thread = %thread.id, %error, "T3 Code thread was not imported");
                report.failed += 1;
            }
        }
        if (index + 1) % BATCH == 0 {
            receipts.save(destination)?;
        }
    }
    receipts.save(destination)?;
    report.missing_attachments = attachments.missing.into_inner().len();
    Ok((report, repositories))
}

/// T3 Code project id → Zuse project, adding the ones Zuse does not have.
fn projects(
    destination: &Destination,
    reader: &Reader,
    threads: &[Thread],
    receipts: &mut Receipts,
) -> Result<(HashMap<String, String>, Vec<String>)> {
    let existing = destination.workspace.read_spaces()?;
    let (mut spaces, mut repositories) = (HashMap::new(), Vec::new());
    for project in reader.projects.values() {
        let receipt = format!("project:{}", project.id);
        // A project removed from Zuse stays removed unless a new thread needs it.
        if receipts.has(&receipt) && !threads.iter().any(|t| t.project == project.id) {
            continue;
        }
        let real = |path: &str| Path::new(path).canonicalize().ok();
        let known = existing.iter().find(|space| {
            space.device_id == destination.device_id
                && (space.path == project.path
                    || real(&space.path)
                        .zip(real(&project.path))
                        .is_some_and(|(a, b)| a == b))
        });
        let space_id = known
            .map(|space| space.id.clone())
            .unwrap_or_else(|| row_id(destination, "project", &project.id));
        // Known ones too: an earlier import may have stopped before this.
        let git = Path::new(&project.path).join(".git").exists();
        if git {
            repositories.push(project.path.clone());
        }
        if known.is_none() {
            let space: Space = serde_json::from_value(json!({
                "id": space_id, "deviceId": destination.device_id, "path": project.path,
                "name": project.name, "gitDetected": git, "createdAt": project.created,
            }))?;
            destination.workspace.import_space_row(&space)?;
        }
        receipts.ids.insert(receipt);
        spaces.insert(project.id.clone(), space_id);
    }
    Ok((spaces, repositories))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quiet {
    Settled,
    Snoozed,
}

fn import_thread(
    destination: &Destination,
    reader: &Reader,
    thread: &Thread,
    spaces: &HashMap<String, String>,
    attachments: &Attachments,
    sessions: &HashSet<(HarnessId, String)>,
) -> Result<Option<Quiet>> {
    let chat_id = row_id(destination, "thread", &thread.id);
    let items = reader.transcript(&thread.id)?;
    let mut transcript = Transcript::default();
    for item in &items {
        transcript.push(item, attachments);
    }
    let Transcript {
        mut entries,
        sidecars,
    } = transcript;
    let last = entries.last().map(|e| e.created_at);
    let quiet = reader.quiet(
        thread,
        last.and_then(DateTime::from_timestamp_millis),
        Utc::now(),
    );
    // The row is written last, so a chat that has one is complete. It is here
    // without a receipt only when the app stopped between the two.
    if destination.workspace.chat(&chat_id)?.is_some() {
        return Ok(quiet);
    }

    destination.doc_host.mask_imported_messages(&mut entries);
    for entry in &mut entries {
        entry.device_id = destination.device_id.clone();
    }
    for (entry_id, payload) in &sidecars {
        let (output, diff) = destination
            .doc_host
            .persist_tool_sidecar(&chat_id, entry_id, payload)?;
        let part = entries
            .iter_mut()
            .filter(|e| e.id == *entry_id)
            .flat_map(|e| &mut e.parts)
            .find(|p| p.id() == payload.part_id);
        if let Some(MessagePart::Tool {
            output_ref,
            diff_ref,
            output_bytes,
            ..
        }) = part
        {
            *output_ref = output;
            *diff_ref = diff;
            *output_bytes = payload.output.as_ref().map(|o| o.len() as u64);
        }
    }
    let handle = destination.doc_host.open_local(&chat_id)?;
    handle.import_transcript(|| -> Result<()> {
        let existing: HashSet<_> = handle
            .doc()
            .read_entries()?
            .into_iter()
            .map(|m| m.id)
            .collect();
        for entry in entries.iter().filter(|e| !existing.contains(&e.id)) {
            handle.doc().push_message(entry)?;
        }
        Ok(())
    })?;
    destination.doc_host.flush_chat_checked(&handle)?;

    let project = reader
        .projects
        .get(&thread.project)
        .context("Thread belongs to an unavailable project")?;
    let cwd = thread.worktree.as_deref().unwrap_or(&project.path);
    // The agent's own session, when it is still on this computer. Without it
    // the engine gives the agent this transcript with the next message.
    let resume = thread
        .native
        .iter()
        .find(|n| {
            n.cwd.as_deref().is_none_or(|c| c == cwd)
                && Some(n.harness) == thread.harness
                && sessions.contains(&(n.harness, n.session.clone()))
        })
        .filter(|_| Path::new(cwd).is_dir())
        .map(|n| (n.session.as_str(), cwd, n.harness));
    let at = last
        .and_then(DateTime::from_timestamp_millis)
        .unwrap_or(thread.created);
    // A side chat whose thread was deleted in Zuse is a thread itself.
    let main = match &thread.side_of {
        Some(parent) => destination
            .workspace
            .chat(&row_id(destination, "thread", parent))?
            .map(|chat| chat.id),
        None => None,
    };
    let preview = entries
        .iter()
        .rev()
        .flat_map(|e| &e.parts)
        .find_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.chars().take(160).collect::<String>()),
            _ => None,
        });
    let chat: Chat = serde_json::from_value(json!({
        "id": chat_id, "deviceId": destination.device_id, "title": thread.title,
        "archived": thread.archived, "cwd": cwd, "branch": thread.branch, "checkoutId": Value::Null,
        "spaceId": spaces.get(&thread.project),
        "config": ChatConfig {
            harness: thread.harness.unwrap_or(HarnessId::ClaudeCode),
            // A model of an agent Zuse does not have means nothing to another.
            model: thread.harness.and(thread.model.clone()),
            reasoning: thread.harness.and(thread.reasoning),
            model_options: Default::default(),
            sandbox: thread.sandbox,
            plan: thread.plan,
        },
        "lastMessagePreview": preview, "lastMessageAt": at, "createdAt": thread.created,
        // What someone put away is not news.
        "lastSeenAt": thread.seen.filter(|_| quiet.is_none() && !thread.archived).unwrap_or(at),
        "roomGen": 2,
        "parentChatId": Value::Null,
        "threadId": main,
    }))?;
    let change_id = format!("t3-import-{:x}", Sha256::digest(thread.id.as_bytes()));
    let policy = quiet.map(|quiet| match (quiet, thread.snoozed_until) {
        (Quiet::Snoozed, Some(until)) => AttentionPolicy::Snoozed {
            change_id,
            until,
            since: Some(Utc::now()),
        },
        _ => AttentionPolicy::Settled { change_id },
    });
    destination
        .workspace
        .import_quiet_chat(&chat, policy, resume)?;
    Ok(quiet)
}

// ── reading T3 Code ─────────────────────────────────────────────────────────

struct Project {
    id: String,
    name: String,
    path: String,
    archived: bool,
    created: DateTime<Utc>,
}
/// An agent CLI's own session.
struct Native {
    harness: HarnessId,
    session: String,
    cwd: Option<String>,
}
struct Thread {
    id: String,
    project: String,
    title: String,
    created: DateTime<Utc>,
    updated: DateTime<Utc>,
    seen: Option<DateTime<Utc>>,
    archived: bool,
    /// `settled`, `active`, or nothing when nobody chose.
    settled: Option<String>,
    /// Pinned threads and ones told to stay never settle by themselves.
    stays: bool,
    snoozed_until: Option<DateTime<Utc>>,
    branch: Option<String>,
    worktree: Option<String>,
    /// `None` for an agent Zuse does not have.
    harness: Option<HarnessId>,
    model: Option<String>,
    reasoning: Option<zuse_protocol::ReasoningLevel>,
    sandbox: SandboxLevel,
    plan: bool,
    native: Vec<Native>,
    /// The thread this one is a side chat of; it becomes a tab there.
    side_of: Option<String>,
}

struct Reader {
    db: Connection,
    tables: HashSet<String>,
    projects: HashMap<String, Project>,
    settings: Value,
}
impl Reader {
    fn open(source: &Path, database: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA query_only=ON;")?;
        let mut reader = Self {
            db,
            tables: HashSet::new(),
            projects: HashMap::new(),
            settings: std::fs::read(source.join("settings.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or(Value::Null),
        };
        reader.tables = reader
            .rows("SELECT name FROM sqlite_master WHERE type='table'", &[])?
            .iter()
            .filter_map(|r| text(r, "name").map(str::to_owned))
            .collect();
        ensure!(
            reader.has("projection_projects")
                && (reader.has("projection_threads") || reader.has(THREADS)),
            "This version of T3 Code is not supported yet."
        );
        for row in reader.rows("SELECT * FROM projection_projects", &[])? {
            let (Some(key), Some(path)) = (text(&row, "project_id"), text(&row, "workspace_root"))
            else {
                continue;
            };
            if !row["deleted_at"].is_null() {
                continue;
            }
            let folder = Path::new(path).file_name().map(|n| n.to_string_lossy());
            reader.projects.insert(
                key.to_owned(),
                Project {
                    id: key.to_owned(),
                    name: text(&row, "title")
                        .map(str::to_owned)
                        .or_else(|| folder.map(|f| f.into_owned()))
                        .unwrap_or_else(|| path.to_owned()),
                    path: path.to_owned(),
                    archived: !row["archived_at"].is_null(),
                    created: time(&row, "created_at").unwrap_or(DateTime::UNIX_EPOCH),
                },
            );
        }
        Ok(reader)
    }
    fn has(&self, table: &str) -> bool {
        self.tables.contains(table)
    }
    /// Rows by column name, so a column a version lacks reads as null.
    fn rows(&self, sql: &str, params: &[&str]) -> Result<Vec<Value>> {
        let mut statement = self.db.prepare(sql)?;
        let names: Vec<String> = statement
            .column_names()
            .iter()
            .map(|n| (*n).to_owned())
            .collect();
        let mut query = statement.query(params_from_iter(params))?;
        let mut rows = Vec::new();
        while let Some(row) = query.next()? {
            let mut value = serde_json::Map::new();
            for (i, name) in names.iter().enumerate() {
                use rusqlite::types::ValueRef;
                let field = match row.get_ref(i)? {
                    ValueRef::Integer(n) => json!(n),
                    ValueRef::Real(n) => json!(n),
                    ValueRef::Text(s) => json!(String::from_utf8_lossy(s)),
                    ValueRef::Null | ValueRef::Blob(_) => Value::Null,
                };
                value.insert(name.clone(), field);
            }
            rows.push(Value::Object(value));
        }
        Ok(rows)
    }

    /// Every thread a person would see in T3 Code: no deleted ones, and no
    /// subagents, whose result is in the thread that ran them.
    fn threads(&self) -> Result<Vec<Thread>> {
        let mut natives = self.natives()?;
        let mut threads = Vec::new();
        let mut seen = HashSet::new();
        if self.has(THREADS) {
            for row in self.rows(&format!("SELECT * FROM {THREADS}"), &[])? {
                let Some(key) = text(&row, "thread_id") else {
                    continue;
                };
                seen.insert(key.to_owned());
                let v = parsed(&row, "payload_json");
                let lineage = &v["lineage"];
                if lineage["relationshipToParent"] == "subagent" || !v["delegatedFrom"].is_null() {
                    continue;
                }
                let side_of = text(lineage, "parentThreadId")
                    .filter(|_| lineage["sideChat"] == true)
                    .map(str::to_owned);
                threads.extend(self.thread(
                    &row,
                    &json!({
                        "branch": v["branch"], "worktree_path": v["worktreePath"],
                        "settled_override": v["settledOverride"],
                        "snoozed_until": v["snoozedUntil"], "pinned_at": v["pinnedAt"],
                        "auto_settle_disabled_at": v["autoSettleDisabledAt"],
                        "last_visited_at": v["lastVisitedAt"],
                    }),
                    &v["modelSelection"],
                    natives.remove(key).unwrap_or_default(),
                    side_of,
                ));
            }
        }
        if self.has("projection_threads") {
            for row in self.rows("SELECT * FROM projection_threads", &[])? {
                let Some(key) = text(&row, "thread_id").filter(|k| !seen.contains(*k)) else {
                    continue;
                };
                threads.extend(self.thread(
                    &row,
                    &row,
                    &parsed(&row, "model_selection_json"),
                    natives.remove(key).unwrap_or_default(),
                    None,
                ));
            }
        }
        // A side chat needs its thread; without it, it is a thread itself.
        let main: HashSet<String> = threads
            .iter()
            .filter(|t| t.side_of.is_none())
            .map(|t| t.id.clone())
            .collect();
        for thread in &mut threads {
            thread.side_of = thread.side_of.take().filter(|p| main.contains(p));
        }
        threads.sort_by(|a, b| {
            // A side chat joins its thread, so that one goes first.
            (a.side_of.is_some(), a.created, &a.id).cmp(&(b.side_of.is_some(), b.created, &b.id))
        });
        Ok(threads)
    }
    /// `row` has the columns both formats share, `more` the rest.
    fn thread(
        &self,
        row: &Value,
        more: &Value,
        model: &Value,
        native: Vec<Native>,
        side_of: Option<String>,
    ) -> Option<Thread> {
        let project = self.projects.get(text(row, "project_id")?)?;
        if !row["deleted_at"].is_null() {
            return None;
        }
        let updated = time(row, "updated_at").unwrap_or(DateTime::UNIX_EPOCH);
        let instance = text(model, "instanceId").or_else(|| text(row, "provider_instance_id"));
        let option = |key: &str| {
            model["options"]
                .as_array()?
                .iter()
                .find(|o| o["id"] == key)
                .map(|o| o["value"].clone())
        };
        Some(Thread {
            id: text(row, "thread_id")?.to_owned(),
            project: project.id.clone(),
            title: text(row, "title").unwrap_or("Untitled thread").to_owned(),
            created: time(row, "created_at").unwrap_or(updated),
            updated,
            seen: time(more, "last_visited_at"),
            archived: project.archived || !row["archived_at"].is_null(),
            settled: text(more, "settled_override").map(str::to_owned),
            stays: !more["pinned_at"].is_null() || !more["auto_settle_disabled_at"].is_null(),
            snoozed_until: time(more, "snoozed_until"),
            branch: text(more, "branch").map(str::to_owned),
            worktree: text(more, "worktree_path").map(str::to_owned),
            harness: instance
                .and_then(|i| self.driver(i))
                .or_else(|| native.first().map(|n| n.harness)),
            model: text(model, "model").map(str::to_owned),
            reasoning: option("reasoningEffort")
                .or_else(|| option("effort"))
                .and_then(|v| serde_json::from_value(v).ok()),
            sandbox: match text(row, "runtime_mode") {
                Some("full-access") => SandboxLevel::DangerFullAccess,
                Some("auto") => SandboxLevel::Auto,
                _ => SandboxLevel::WorkspaceWrite,
            },
            plan: text(row, "interaction_mode") == Some("plan"),
            native,
            side_of,
        })
    }
    /// The agent behind a configured one, which people can name themselves.
    fn driver(&self, instance: &str) -> Option<HarnessId> {
        harness(instance).or_else(|| {
            harness(text(
                &self.settings["providerInstances"][instance],
                "driver",
            )?)
        })
    }
    /// Agent CLI sessions by thread, newest first.
    fn natives(&self) -> Result<HashMap<String, Vec<Native>>> {
        let mut found: HashMap<String, Vec<Native>> = HashMap::new();
        if self.has(PROVIDER_THREADS) && self.has(PROVIDER_SESSIONS) {
            for row in self.rows(
                &format!(
                    "SELECT t.thread_id, t.payload_json, json_extract(s.payload_json,'$.cwd') AS cwd \
                     FROM {PROVIDER_THREADS} t LEFT JOIN {PROVIDER_SESSIONS} s \
                     ON s.provider_session_id=t.provider_session_id \
                     WHERE t.owner_node_id IS NULL ORDER BY t.updated_at DESC"
                ),
                &[],
            )? {
                let native = &parsed(&row, "payload_json")["nativeThreadRef"];
                if let (Some(thread), Some(session), Some(harness)) = (
                    text(&row, "thread_id"),
                    text(native, "nativeId"),
                    text(native, "driver").and_then(harness),
                ) {
                    found.entry(thread.to_owned()).or_default().push(Native {
                        harness,
                        session: session.to_owned(),
                        cwd: text(&row, "cwd").map(str::to_owned),
                    });
                }
            }
        }
        if self.has("provider_session_runtime") {
            for row in self.rows("SELECT * FROM provider_session_runtime", &[])? {
                let cursor = parsed(&row, "resume_cursor_json");
                let Some((thread, harness)) =
                    text(&row, "thread_id").zip(text(&row, "provider_name").and_then(harness))
                else {
                    continue;
                };
                let session = match harness {
                    HarnessId::Codex => text(&cursor, "threadId"),
                    HarnessId::ClaudeCode => text(&cursor, "resume"),
                    _ => None,
                };
                // Older than any session of the newer format.
                if let Some(session) = session {
                    found.entry(thread.to_owned()).or_default().push(Native {
                        harness,
                        session: session.to_owned(),
                        cwd: text(&parsed(&row, "runtime_payload_json"), "cwd").map(str::to_owned),
                    });
                }
            }
        }
        Ok(found)
    }

    /// Whether T3 Code keeps the thread out of the way. It stores that choice,
    /// also when it made it itself, but only while it runs: a thread that
    /// went quiet since then is settled here as T3 Code would on its next start.
    fn quiet(
        &self,
        thread: &Thread,
        last: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Option<Quiet> {
        // An archived thread is out of the sidebar already, and a side chat
        // follows its thread.
        if thread.archived || thread.side_of.is_some() {
            return None;
        }
        if thread.settled.as_deref() == Some("settled") {
            return Some(Quiet::Settled);
        }
        if thread.snoozed_until.is_some_and(|until| until > now) {
            return Some(Quiet::Snoozed);
        }
        if thread.settled.is_some() || thread.stays {
            return None;
        }
        const DAYS: &str = "sidebarAutoSettleAfterDays";
        let days = self.settings["projectSettingsOverrides"][&thread.project]
            .get(DAYS)
            .or_else(|| self.settings.get(DAYS))
            .map_or(Some(SETTLE_AFTER_DAYS), Value::as_i64)?;
        let active = last
            .unwrap_or(thread.updated)
            .max(thread.snoozed_until.unwrap_or(DateTime::UNIX_EPOCH));
        (active < now - Duration::try_days(days)?).then_some(Quiet::Settled)
    }

    /// What the thread shows, oldest first. A fork starts with its parent's
    /// conversation up to the turn it was cut from.
    fn transcript(&self, thread: &str) -> Result<Vec<Value>> {
        // From the oldest ancestor down, each with the last turn it shares.
        let mut chain = vec![(thread.to_owned(), i64::MAX)];
        let mut seen = HashSet::from([thread.to_owned()]);
        while self.has(THREADS) {
            let from = self
                .rows(
                    &format!(
                        "SELECT r.thread_id, r.ordinal FROM {THREADS} t JOIN {RUNS} r \
                         ON r.run_id=json_extract(t.payload_json,'$.forkedFrom.runId') \
                         WHERE t.thread_id=?"
                    ),
                    &[&chain[chain.len() - 1].0],
                )?
                .pop();
            let Some(parent) = from.as_ref().and_then(|r| text(r, "thread_id")) else {
                break;
            };
            if !seen.insert(parent.to_owned()) {
                break;
            }
            let run = from.as_ref().and_then(|r| r["ordinal"].as_i64());
            chain.push((parent.to_owned(), run.unwrap_or(0)));
        }
        let mut items = Vec::new();
        for (thread, until) in chain.iter().rev() {
            items.extend(self.items(thread, *until)?);
        }
        Ok(items)
    }
    fn items(&self, thread: &str, until: i64) -> Result<Vec<Value>> {
        let mut old = Vec::new();
        if self.has("projection_thread_messages") {
            for row in self.rows(
                "SELECT * FROM projection_thread_messages WHERE thread_id=? \
                 AND role IN ('user','assistant') ORDER BY created_at, message_id",
                &[thread],
            )? {
                old.push(json!({
                    "id": format!("{MOVED}{}", row["message_id"].as_str().unwrap_or_default()),
                    "type": if row["role"] == "user" {"user_message"} else {"assistant_message"},
                    "text": row["text"], "attachments": parsed(&row, "attachments_json"),
                    "startedAt": row["created_at"], "status": "completed",
                }));
            }
        }
        let mut items = Vec::new();
        if self.has(ITEMS) {
            // The position is T3 Code's own order across turns.
            for row in self.rows(
                &format!(
                    "SELECT i.payload_json FROM {ITEMS} i \
                     LEFT JOIN {RUNS} r ON r.run_id=i.run_id \
                     LEFT JOIN {POSITIONS} p ON p.thread_id=i.thread_id AND p.turn_item_id=i.turn_item_id \
                     WHERE i.thread_id=?1 AND COALESCE(r.ordinal,0)<=CAST(?2 AS INTEGER) \
                     ORDER BY COALESCE(p.ordinal, COALESCE(r.ordinal,0)*1000000+i.ordinal), i.turn_item_id"
                ),
                &[thread, &until.to_string()],
            )? {
                items.push(parsed(&row, "payload_json"));
            }
        }
        // The old conversation is complete in the old tables, while some of it
        // may not have been moved yet.
        let moved: HashSet<String> = old
            .iter()
            .filter_map(|m| text(m, "id").map(str::to_owned))
            .collect();
        items.retain(|i| text(i, "id").is_none_or(|id| !moved.contains(id)));
        old.extend(items);
        Ok(old)
    }
}
const THREADS: &str = "orchestration_v2_projection_threads";
const RUNS: &str = "orchestration_v2_projection_runs";
const ITEMS: &str = "orchestration_v2_projection_turn_items";
const POSITIONS: &str = "orchestration_v2_turn_item_positions";
const PROVIDER_THREADS: &str = "orchestration_v2_projection_provider_threads";
const PROVIDER_SESSIONS: &str = "orchestration_v2_projection_provider_sessions";

fn harness(driver: &str) -> Option<HarnessId> {
    Some(match driver {
        "claudeAgent" => HarnessId::ClaudeCode,
        "codex" => HarnessId::Codex,
        "cursor" => HarnessId::Cursor,
        "opencode" => HarnessId::Opencode,
        "grok" => HarnessId::Grok,
        "antigravity" => HarnessId::Antigravity,
        "kiro" => HarnessId::Kiro,
        "muse" => HarnessId::Muse,
        "pi" => HarnessId::Pi,
        _ => return None,
    })
}

// ── attachments ─────────────────────────────────────────────────────────────

struct Attachments {
    /// Attachment id → its file in T3 Code's folder.
    files: HashMap<String, PathBuf>,
    folder: PathBuf,
    missing: std::cell::RefCell<HashSet<String>>,
}
impl Attachments {
    fn new(source: &Path, profile: &Path) -> Result<Self> {
        let mut files = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(source.join("attachments")) {
            for entry in entries.flatten() {
                let path = entry.path();
                // Regular files only: a link could point anywhere.
                if entry.file_type().is_ok_and(|t| t.is_file())
                    && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                {
                    files.insert(stem.to_owned(), path);
                }
            }
        }
        let folder = profile.join("uploads").join("t3-import");
        std::fs::create_dir_all(&folder)?;
        Ok(Self {
            files,
            folder,
            missing: Default::default(),
        })
    }
    fn copy(&self, key: &str) -> Option<String> {
        let from = self.files.get(key)?;
        let extension = from.extension().and_then(|e| e.to_str()).unwrap_or("bin");
        let to = self
            .folder
            .join(format!("{}.{extension}", id("attachment", key)));
        if !to.exists() {
            let pending = to.with_extension("pending");
            std::fs::copy(from, &pending).ok()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&pending, std::fs::Permissions::from_mode(0o600)).ok()?;
            }
            std::fs::rename(pending, &to).ok()?;
        }
        Some(to.to_string_lossy().into_owned())
    }
    fn part(&self, attachment: &Value) -> Option<MessagePart> {
        let key = text(attachment, "id")?;
        let name = text(attachment, "name").unwrap_or("Attachment");
        let mime = text(attachment, "mimeType").unwrap_or("application/octet-stream");
        let part_id = id("attachment", key);
        let path = self.copy(key);
        if path.is_none() {
            self.missing.borrow_mut().insert(key.to_owned());
        }
        Some(match path {
            Some(path) if mime.starts_with("image/") => MessagePart::Image {
                id: part_id,
                path,
                name: name.to_owned(),
                mime_type: mime.to_owned(),
            },
            path => MessagePart::Text {
                id: part_id,
                text: match path {
                    Some(path) => format!("{ATTACHMENT}{name}; {path}]"),
                    None => format!("{ATTACHMENT}{name}; file unavailable]"),
                },
            },
        })
    }
}

// ── items to messages ───────────────────────────────────────────────────────

#[derive(Default)]
struct Transcript {
    entries: Vec<SessionMessageEntry>,
    /// Full tool output and diffs, by the entry they belong to.
    sidecars: Vec<(String, SidecarPayload)>,
}
impl Transcript {
    fn push(&mut self, item: &Value, attachments: &Attachments) {
        let Some(original) = text(item, "id") else {
            return;
        };
        let part_id = id("part", original);
        let body = text(item, "text").map(str::to_owned);
        match item["type"].as_str().unwrap_or_default() {
            "user_message" => {
                let mut parts: Vec<_> = body
                    .map(|text| MessagePart::Text { id: part_id, text })
                    .into_iter()
                    .collect();
                parts.extend(files(item).filter_map(|a| attachments.part(a)));
                if !parts.is_empty() {
                    self.entry(MessageRole::User, original, item).parts = parts;
                }
            }
            "assistant_message" => {
                let mut parts: Vec<_> = body
                    .map(|text| MessagePart::Text { id: part_id, text })
                    .into_iter()
                    .collect();
                parts.extend(files(item).filter_map(|a| attachments.part(a)));
                self.assistant(original, item, parts);
            }
            "reasoning" => {
                let part = body.map(|text| MessagePart::Reasoning { id: part_id, text });
                self.assistant(original, item, part);
            }
            "proposed_plan" => {
                let part = text(item, "markdown").map(|plan| MessagePart::Text {
                    id: part_id,
                    text: plan.to_owned(),
                });
                self.assistant(original, item, part);
            }
            "error" => {
                let part = text(&item["failure"], "message").map(|message| MessagePart::Error {
                    id: part_id,
                    message: message.to_owned(),
                });
                self.assistant(original, item, part);
            }
            "user_input_request" => {
                let part = question(item, part_id);
                self.assistant(original, item, part);
            }
            _ => {
                if let Some((call, output, diff)) = tool(item) {
                    self.tool(original, item, part_id, call, output, diff);
                }
            }
        }
    }
    fn entry(
        &mut self,
        role: MessageRole,
        original: &str,
        item: &Value,
    ) -> &mut SessionMessageEntry {
        let at = ["startedAt", "completedAt", "updatedAt"]
            .into_iter()
            .find_map(|key| time(item, key))
            .map(|t| t.timestamp_millis());
        // Without a time of its own it belongs right after the one before.
        let at = at
            .or(self.entries.last().map(|e| e.created_at))
            .unwrap_or(0);
        self.entries.push(SessionMessageEntry {
            id: id("message", original),
            role,
            parts: Vec::new(),
            created_at: at,
            device_id: String::new(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        });
        self.entries.last_mut().unwrap()
    }
    /// The reply being written, or a new one after a user message.
    fn reply(&mut self, original: &str, item: &Value) -> &mut SessionMessageEntry {
        if self
            .entries
            .last()
            .is_none_or(|e| e.role != MessageRole::Assistant)
        {
            self.entry(MessageRole::Assistant, original, item);
        }
        let entry = self.entries.last_mut().unwrap();
        // The agent went on after this error, so it is not how the turn ended.
        if matches!(entry.parts.last(), Some(MessagePart::Error { .. })) {
            entry.parts.pop();
        }
        entry
    }
    fn assistant(
        &mut self,
        original: &str,
        item: &Value,
        parts: impl IntoIterator<Item = MessagePart>,
    ) {
        let mut parts = parts.into_iter().peekable();
        if parts.peek().is_some() {
            self.reply(original, item).parts.extend(parts);
        }
    }
    fn tool(
        &mut self,
        original: &str,
        item: &Value,
        part_id: String,
        call: ToolCall,
        output: Option<String>,
        diff: Option<ToolDiff>,
    ) {
        let failed =
            item["status"] == "failed" || item["exitCode"].as_i64().is_some_and(|code| code != 0);
        // Folded like a live run's events, so it is stored the same way.
        let result = AgentEvent::ToolResult {
            id: part_id.clone(),
            is_error: failed,
            output,
            diff,
        };
        let entry = self.reply(original, item);
        zuse_model::fold_event_into_parts(
            &mut entry.parts,
            &AgentEvent::ToolCall {
                id: part_id,
                call: zuse_model::sanitize_tool_call(&call),
            },
        );
        zuse_model::fold_event_into_parts(&mut entry.parts, &result);
        let entry = entry.id.clone();
        self.sidecars
            .extend(zuse_doc::sidecar_payload(&result).map(|payload| (entry, payload)));
    }
}
fn files(item: &Value) -> impl Iterator<Item = &Value> {
    item["attachments"].as_array().into_iter().flatten()
}

fn tool(item: &Value) -> Option<(ToolCall, Option<String>, Option<ToolDiff>)> {
    let output = plain(&item["output"]);
    Some(match item["type"].as_str()? {
        "command_execution" => (
            ToolCall::Exec {
                command: item["input"].as_str().unwrap_or_default().to_owned(),
            },
            output,
            None,
        ),
        "file_change" => {
            let path = text(item, "fileName")?.to_owned();
            let field = |key: &str| item[key].as_str().map(str::to_owned);
            let diff = match (field("oldStr"), field("newStr")) {
                (None, None) => field("diffStr").map(|patch| sides(&patch)),
                (old, new) => Some((old, new.unwrap_or_default())),
            }
            .map(|(old_text, new_text)| ToolDiff {
                path: path.clone(),
                old_text,
                new_text,
            });
            let call = ToolCall::EditFile {
                path,
                old_string: None,
                new_string: None,
            };
            (call, None, diff)
        }
        "file_search" => (
            ToolCall::Search {
                pattern: item["pattern"].as_str().unwrap_or_default().to_owned(),
                path: None,
            },
            listed(&item["results"], "fileName"),
            None,
        ),
        "web_search" => (
            ToolCall::WebSearch {
                query: item["patterns"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
            },
            listed(&item["results"], "url"),
            None,
        ),
        "todo_list" => {
            let items = item["steps"].as_array()?.iter().map(|step| {
                let status = match step["status"].as_str() {
                    Some("completed") => TodoStatus::Completed,
                    Some("running" | "in_progress" | "inProgress") => TodoStatus::InProgress,
                    _ => TodoStatus::Pending,
                };
                TodoItem {
                    text: step["text"].as_str().unwrap_or_default().to_owned(),
                    done: status == TodoStatus::Completed,
                    status: Some(status),
                }
            });
            let items = items.collect();
            (ToolCall::Todo { items }, None, None)
        }
        "subagent" => {
            let name = text(item, "title").or_else(|| text(item, "prompt"))?;
            let name: String = name.lines().next()?.chars().take(80).collect();
            (
                ToolCall::Unknown {
                    name: format!("Agent: {name}"),
                    input: None,
                },
                text(item, "result").map(str::to_owned),
                None,
            )
        }
        "dynamic_tool" => {
            let name = text(item, "toolName")
                .or_else(|| text(item, "title"))
                .unwrap_or("Tool");
            let input = (!item["input"].is_null()).then(|| item["input"].clone());
            let path = text(&item["input"], "file_path").or_else(|| text(&item["input"], "path"));
            let call = match (name, path, name.split_once('.')) {
                ("Read" | "read", Some(path), _) => ToolCall::ReadFile {
                    path: path.to_owned(),
                },
                (_, _, Some((server, tool))) => ToolCall::Mcp {
                    server: server.to_owned(),
                    tool: tool.to_owned(),
                    input,
                },
                _ => ToolCall::Unknown {
                    name: name.to_owned(),
                    input,
                },
            };
            (call, output, None)
        }
        // Checkpoints, approvals, notices and other records of the app itself.
        _ => return None,
    })
}
/// Tool output as text: a string, text blocks, or else its JSON.
fn plain(output: &Value) -> Option<String> {
    match output {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) if blocks.iter().all(|b| b["text"].is_string()) => Some(
            blocks
                .iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        other => Some(other.to_string()),
    }
}
fn listed(results: &Value, key: &str) -> Option<String> {
    let lines: Vec<_> = results
        .as_array()?
        .iter()
        .filter_map(|r| r[key].as_str())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}
/// The two sides of a unified diff, as far as its hunks show them.
fn sides(patch: &str) -> (Option<String>, String) {
    let (mut old, mut new) = (String::new(), String::new());
    let mut hunk = false;
    for line in patch.lines() {
        if line.starts_with("@@") {
            hunk = true;
            continue;
        }
        if line.starts_with("diff --git ") {
            hunk = false;
        }
        let Some(kind) = line.chars().next().filter(|_| hunk) else {
            // Some writers leave an unchanged empty line without its space.
            if hunk {
                old.push('\n');
                new.push('\n');
            }
            continue;
        };
        let (before, after) = match kind {
            '-' => (true, false),
            '+' => (false, true),
            ' ' => (true, true),
            _ => continue,
        };
        for (_, side) in [(before, &mut old), (after, &mut new)]
            .into_iter()
            .filter(|(on, _)| *on)
        {
            side.push_str(&line[1..]);
            side.push('\n');
        }
    }
    ((!old.is_empty()).then_some(old), new)
}
fn question(item: &Value, part_id: String) -> Option<MessagePart> {
    let questions: Vec<Value> = item["questions"]
        .as_array()?
        .iter()
        .map(|q| {
            let options: Vec<_> = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| o.as_str().or_else(|| o["label"].as_str()))
                .collect();
            json!({
                "id": q["id"].as_str().unwrap_or_default(),
                "header": q["header"].as_str().unwrap_or_default(),
                "question": q["question"].as_str().unwrap_or_default(),
                "options": options, "multiSelect": q["multiSelect"] == true,
            })
        })
        .collect();
    let answers: Vec<Value> = item["questionAnswer"]["answers"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(question, answer)| {
            let labels: Vec<_> = match answer {
                Value::Array(labels) => labels.iter().filter_map(Value::as_str).collect(),
                other => other.as_str().into_iter().collect(),
            };
            json!({"questionId": question, "labels": labels})
        })
        .collect();
    // Nothing waits for an answer here any more.
    serde_json::from_value(json!({
        "kind": "input", "id": part_id, "requestId": part_id,
        "questions": questions, "answers": answers, "resolved": true,
    }))
    .ok()
}

#[cfg(test)]
mod tests;
