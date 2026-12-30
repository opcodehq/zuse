//! The desktop release gate: the real Shell, its AppState and the embedded
//! engine, signed in to the staging account, doing what a person does in
//! the core flows, and asserting on what the person would see (notices,
//! toasts, chip labels, the connection strip), not only on API answers.
//!
//! Run it with `scripts/desktop-release-gate.sh`; release.yml waits for it
//! before publishing. Each flow is one test, so a failure names its flow:
//!
//! 1. New Intern → Runs on Cloud → project → Create; its computer comes
//!    up and its coordinator replies; then it is deleted.
//! 2. New chat → Run on Cloud: a connected Cloud model is picked by
//!    itself, credit models are listed, the message gets a reply, and the
//!    started chat shows no "Choose a Cloud model" notice.
//! 3. A cloud chat whose connection drops (the staging API restarts)
//!    reconnects by itself and never shows the stopped "Couldn't reach the
//!    computer" strip.
//! 4. Settings → Slack lists repositories and agents with Connect enabled
//!    (stops before Slack's sign-in).
//! 5. Settings → Agent accounts lists exactly the connected accounts, and
//!    the launch offers can run each of them.
//!
//! Flows 6-10 are the everyday flows from AGENTS.md that 1-5 miss (see
//! `everyday`): a new cloud Intern's kickoff, question and answer; an Intern
//! worker thread; a team computer's chat staying connected; a deploy under
//! an open chat with no reconnect strip; a Slack-started chat. Run them
//! against a branch with `scripts/real-usage-check.sh <ref>`.
//!
//! 11. The same Intern in a team workspace (`team_intern`): the workspace
//!     switcher picks the staging team, a cloud Intern starts and asks, and
//!     then a queued message's Send next, an image message, a model change
//!     and the Interns icon all work with no error notice on screen.
//!
//! Flows 12-17 are the owner's everyday scenarios (`owner_scenarios`):
//! 12. a cloud chat's model changed mid-chat, the next turn running on it;
//! 13. the same on a cloud Intern after its kickoff;
//! 14. a message steered into a running turn is delivered into it;
//! 15. an Intern's question answered while its computer sleeps: accepted,
//!     the computer wakes and the Intern replies;
//! 16. the model picker on a sleeping computer lists models and takes one;
//! 17. a queued message goes with Send next exactly once, no stale revision.
//!
//! Flows 18-22 pull a fault switch on the stack (`faults`), so they run on
//! the local target only and are skipped on staging:
//! 18. the runtime is killed under a turn that has acted: its message shows
//!     with Retry and is not run again by itself, the next message is
//!     answered, and Retry runs it once more;
//! 19. the model fails, sends nothing or sends only keepalives: tried again
//!     once, then shown with a Retry that works;
//! 20. an image sent to a model that cannot view images gets a reply, and so
//!     does the message after it;
//! 21. the app's connection drops mid-turn: the reply that finished meanwhile
//!     shows once it is back;
//! 28. Stop in the middle of a long answer on credits: the model's request is
//!     cut, and only what was written until then is charged.
//!
//! Flow 27 (`traffic`) holds what the database sends the server for one person
//! with a large account to a budget: the app idle, opened again, and a message
//! sent.
//!
//! Staging access comes from two commands (never printed):
//! `ZUSE_GATE_TOKEN_COMMAND` prints a fresh access token for the staging
//! owner, `ZUSE_GATE_RESTART_API_COMMAND` restarts the staging API, and
//! `ZUSE_GATE_SLACK_COMMAND <nonce> [thread_ts]` has the staging host sign
//! and deliver a Slack @mention of the bot (it holds the signing secret; the
//! gate never sees it).

use super::*;
use gpui::{TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

mod cloud_chat;
mod everyday;
mod faults;
mod intern;
mod owner_scenarios;
mod settings_flows;
mod team_intern;
mod traffic;

const STAGING_API: &str = "https://api-rust-stag.zuse.sh";
/// The staging account the gate signs in as, and its Cloud project.
const STAGING_OWNER: &str = "user_01M0HA239JJ7P73AA1X5M8KDHF";
const STAGING_PROJECT: &str = "project_a21b91bf578a4cc79a3ae607bfb706ef";
/// The staging team workspace and its Cloud project (flows 8 and 11).
const STAGING_TEAM_ORG: &str = "org_01MABWNGXADT1Z4CR1A5HKSG5H";
const STAGING_TEAM_PROJECT: &str = "project_e47d6706262b4959befe6dd4940c284e";
/// One UI tick: real time passes, and the UI clock moves with it.
const TICK: Duration = Duration::from_millis(100);
/// How often the signed-in token is replaced; tokens handed out have at
/// least three minutes left.
const TOKEN_EVERY: Duration = Duration::from_secs(60);

/// Where the gate runs, and everything a flow needs from its surroundings:
/// staging (the default), or the loopback stack `scripts/fast-flows.sh`
/// starts (`ZUSE_GATE_TARGET=local`, described by the JSON file named in
/// `ZUSE_GATE_LOCAL_TARGET`). The flows are one set of code for both: they
/// reach their surroundings only through this.
#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Target {
    /// `staging` or `local`, for the report.
    pub(super) name: String,
    api: String,
    /// The account the gate signs in as, and its Cloud project.
    pub(super) owner: String,
    pub(super) project: String,
    /// The team workspace that account belongs to, and its Cloud project.
    pub(super) team_org: String,
    pub(super) team_project: String,
    /// Whether the model list has credit models. A stack without them says
    /// so where they are checked and moves on.
    pub(super) credit_models: bool,
    /// Whether the computers record a message as stopped when another one joins
    /// its turn, as releases up to 0.29.4 do (MSG-30). Those also start a
    /// message that a Stop ended before the agent read it (MSG-46).
    #[serde(default)]
    pub(super) stops_joined_messages: bool,
    /// Whether flow 8 switches to the team workspace first. Staging keeps
    /// running it in the workspace its account opens in.
    #[serde(default)]
    pub(super) team_chat: bool,
    /// Product defects a flow is known to hit on this target, by flow number.
    /// The flow reports a KNOWN FAILURE, never a pass; failing at another
    /// step, or passing, fails it.
    #[serde(default)]
    known_failures: std::collections::BTreeMap<String, KnownFailure>,
    /// Prints a fresh access token for the owner (never logged).
    token_command: String,
    /// Restarts the API (and the gateway in it).
    #[serde(default)]
    restart_api_command: Option<String>,
    /// `<command> <nonce> [thread_ts]` delivers a signed chat-app @mention.
    #[serde(default)]
    chat_event_command: Option<String>,
    /// `<command> <switch> [args…]` pulls a fault switch on the stack (see
    /// [`Gate::fault`]). Staging has none.
    #[serde(default)]
    fault_command: Option<String>,
}

#[derive(Clone, serde::Deserialize)]
struct KnownFailure {
    /// The step that fails, as the flow words it.
    step: String,
    /// Where the finding is written down.
    reference: String,
}

static TARGET: std::sync::OnceLock<Target> = std::sync::OnceLock::new();

/// The gate's target. Set once by [`run`], before any flow code.
pub(super) fn target() -> &'static Target {
    TARGET.get().expect("the gate target is read by run()")
}

impl Target {
    fn from_env() -> Result<Self, String> {
        let command = |name: &str| {
            std::env::var(name)
                .ok()
                .filter(|command| !command.trim().is_empty())
        };
        match std::env::var("ZUSE_GATE_TARGET").as_deref() {
            Ok("local") => {
                let path = std::env::var("ZUSE_GATE_LOCAL_TARGET").map_err(|_| {
                    "ZUSE_GATE_LOCAL_TARGET is not set; run scripts/fast-flows.sh".to_owned()
                })?;
                let raw = std::fs::read_to_string(&path)
                    .map_err(|error| format!("reading the local target {path}: {error}"))?;
                let target: Self = serde_json::from_str(&raw)
                    .map_err(|error| format!("the local target {path} is not valid: {error}"))?;
                // The local target is loopback only: it can never be pointed
                // at a hosted server by mistake.
                if !target.api.starts_with("http://127.0.0.1:") {
                    return Err(format!(
                        "the local target's API {} is not loopback",
                        target.api
                    ));
                }
                Ok(target)
            }
            Ok("staging") | Err(_) => Ok(Self {
                name: "staging".into(),
                api: STAGING_API.into(),
                owner: STAGING_OWNER.into(),
                project: STAGING_PROJECT.into(),
                team_org: STAGING_TEAM_ORG.into(),
                team_project: STAGING_TEAM_PROJECT.into(),
                credit_models: true,
                stops_joined_messages: false,
                team_chat: false,
                known_failures: Default::default(),
                token_command: command("ZUSE_GATE_TOKEN_COMMAND").ok_or(
                    "ZUSE_GATE_TOKEN_COMMAND is not set; run scripts/desktop-release-gate.sh",
                )?,
                restart_api_command: command("ZUSE_GATE_RESTART_API_COMMAND"),
                chat_event_command: command("ZUSE_GATE_SLACK_COMMAND"),
                fault_command: None,
            }),
            Ok(other) => Err(format!(
                "unknown ZUSE_GATE_TARGET {other:?} (staging or local)"
            )),
        }
    }

    pub(super) fn local(&self) -> bool {
        self.name == "local"
    }

    fn run(command: &str) -> Result<String, String> {
        let output = std::process::Command::new("sh")
            .args(["-c", command])
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|error| format!("could not run a gate access command: {error}"))?;
        if !output.status.success() {
            // stderr may name the host, never a token: tokens only go to stdout.
            return Err(format!(
                "a gate access command failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    fn token(&self) -> Result<String, String> {
        let token = Self::run(&self.token_command)?;
        if token.split('.').count() != 3 {
            return Err("the token command did not print an access token".into());
        }
        Ok(token)
    }
}

/// The reply a flow waits for. Two texts side by side are easy to swap, so
/// they are named.
#[derive(Clone, Copy)]
pub(super) struct Reply<'a> {
    /// Text of the message it answers.
    pub(super) to: &'a str,
    /// What it holds; empty takes any reply.
    pub(super) says: &'a str,
}

/// One flow's run of the desktop: the window, its state and the engine.
pub(super) struct Gate<'a> {
    pub(super) flow: &'static str,
    pub(super) cx: &'a mut VisualTestContext,
    pub(super) shell: Entity<Shell>,
    pub(super) state: Entity<AppState>,
    runtime: tokio::runtime::Handle,
    /// Where the app keeps its data.
    data: tempfile::TempDir,
    session: Session,
    started: Instant,
    /// Every toast that appeared, in order: they fade, failures still name them.
    toasts: Vec<String>,
    timeline: Vec<String>,
}

/// The gate's account signed in to one app's data, its token kept fresh.
struct Session {
    _account: zuse_engine::account::Account,
    refresher: tokio::task::JoinHandle<()>,
}

impl Session {
    fn open(
        access: &Target,
        runtime: &tokio::runtime::Handle,
        data_dir: &std::path::Path,
        token: String,
    ) -> Result<Self, String> {
        let account = zuse_engine::account::Account::release_gate_sign_in(data_dir, token)
            .map_err(|error| format!("installing the token: {error}"))?;
        let refreshed = account.clone();
        let access = access.clone();
        let refresher = runtime.spawn(async move {
            loop {
                tokio::time::sleep(TOKEN_EVERY).await;
                let access = access.clone();
                match tokio::task::spawn_blocking(move || access.token()).await {
                    Ok(Ok(token)) => {
                        if let Err(error) = refreshed.release_gate_install(token) {
                            eprintln!("release gate: token refresh refused: {error}");
                        }
                    }
                    Ok(Err(error)) => eprintln!("release gate: token refresh failed: {error}"),
                    Err(_) => {}
                }
            }
        });
        Ok(Self {
            _account: account,
            refresher,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.refresher.abort();
    }
}

/// Copy an app's data for the next start of it. This process still holds the
/// stopped engine's lock, so a second start in it needs its own folder. A quit
/// app's stores closed with its process; here they may still be closing, which
/// moves saved rows between a store's files and removes some of them. So SQLite
/// copies a store itself, with every saved row, and never file by file.
fn copy_data(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    let named = |path: &std::path::Path, error: std::io::Error| {
        std::io::Error::new(error.kind(), format!("{}: {error}", path.display()))
    };
    for entry in std::fs::read_dir(from).map_err(|error| named(from, error))? {
        let entry = entry?;
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            std::fs::create_dir_all(&to)?;
            copy_data(&from, &to)?;
        } else if kind.is_file()
            && ![".lock", "-wal", "-shm", "-journal"]
                .iter()
                .any(|end| name.ends_with(end))
        {
            let copied = is_store(&from).and_then(|store| {
                if store {
                    copy_store(&from, &to).map_err(std::io::Error::other)
                } else {
                    std::fs::copy(&from, &to).map(drop)
                }
            });
            // One that is gone since it was listed was a file being written,
            // which has its real name by now.
            match copied {
                Err(_) if !from.exists() => {}
                copied => copied.map_err(|error| named(&from, error))?,
            }
        }
    }
    Ok(())
}

/// Whether `path` is an SQLite database, by its first bytes.
fn is_store(path: &std::path::Path) -> std::io::Result<bool> {
    use std::io::Read;
    let mut start = Vec::new();
    std::fs::File::open(path)?
        .take(16)
        .read_to_end(&mut start)?;
    Ok(start == b"SQLite format 3\0")
}

fn copy_store(from: &std::path::Path, to: &std::path::Path) -> rusqlite::Result<()> {
    let from = rusqlite::Connection::open(from)?;
    from.busy_timeout(Duration::from_secs(5))?;
    let mut to = rusqlite::Connection::open(to)?;
    rusqlite::backup::Backup::new(&from, &mut to)?.run_to_completion(
        i32::MAX,
        Duration::from_millis(1),
        None,
    )
}

/// Start the app over `data_dir`, as opening it does.
fn open_app<'a>(
    cx: &'a mut TestAppContext,
    runtime: &tokio::runtime::Handle,
    data_dir: &std::path::Path,
) -> (Entity<AppState>, Entity<Shell>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        gpui_tokio::init_from_handle(cx, runtime.clone());
        let mut ui = settings::UiSettings::default();
        ui.onboarding_completed = true;
        settings::init(ui, data_dir.to_path_buf(), cx);
        crate::history::init(
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            cx,
        );
        gpui_base::init(cx);
        cx.set_global(Theme::default());
        crate::app_menus::init(cx);
        apply_keymap(
            cx,
            &settings::KeymapConfig::default(),
            settings::ComposerSendBehavior::default(),
        );
    });
    let boot = EngineBootConfig {
        target: None,
        data_dir: data_dir.to_path_buf(),
        ipc_port: free_port(),
        // Workspace sync stays off, as in a build without a relay.
        edge_url: "http://127.0.0.1:1".into(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: zuse_protocol::HarnessId::ClaudeCode,
    };
    let state = cx.new(|cx| {
        let mut state = AppState::new();
        state.watch_clock_transitions(cx);
        state
    });
    cx.update(|cx| AppState::bootstrap(state.clone(), boot.clone(), cx));
    let (shell, cx) = cx.add_window_view(|_, cx| Shell::new(state.clone(), boot, cx));
    (state, shell, cx)
}

/// Run `body` as flow `flow` against staging, and fail the test with the
/// flow's name and the UI state seen when it does not hold.
pub(super) fn run(
    flow: &'static str,
    cx: &mut TestAppContext,
    body: impl FnOnce(&mut Gate) -> Result<(), String>,
) {
    let access = TARGET
        .get_or_init(|| {
            Target::from_env().unwrap_or_else(|error| panic!("{}", infra(flow, &error)))
        })
        .clone();
    // `ZUSE_GATE_LOG=zuse_ui=info,zuse_engine=info` shows the app's own log.
    if let Ok(filter) = std::env::var("ZUSE_GATE_LOG") {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
            .with_writer(std::io::stderr)
            .try_init();
    }
    // The engine reads its origins from the environment, like the app.
    // SAFETY: the gate runs one test at a time (`--test-threads=1`), before
    // any engine thread starts.
    unsafe {
        std::env::set_var("ZUSE_API_URL", &access.api);
        std::env::set_var("ZUSE_CLOUD_API_URL", &access.api);
        std::env::set_var("ZUSE_CLOUD", "1");
        std::env::remove_var("ZUSE_CLOUD_BETA");
    }
    let runtime = zuse_engine::runtime().expect("engine runtime");
    let _entered = runtime.enter();
    let directory = tempfile::tempdir().expect("data directory");
    let token = access
        .token()
        .unwrap_or_else(|error| panic!("{}", infra(flow, &format!("minting a token: {error}"))));
    let session = Session::open(&access, runtime.handle(), directory.path(), token)
        .unwrap_or_else(|error| panic!("{}", infra(flow, &error)));

    cx.executor().allow_parking();
    let (state, shell, vcx) = open_app(cx, runtime.handle(), directory.path());
    let mut gate = Gate {
        flow,
        cx: vcx,
        shell,
        state: state.clone(),
        runtime: runtime.handle().clone(),
        data: directory,
        session,
        started: Instant::now(),
        toasts: vec![],
        timeline: vec![],
    };
    let outcome = gate.signed_in().and_then(|()| body(&mut gate));
    let summary = gate.timeline.join("\n  ");
    let state = gate.state.clone();
    let engine = gate.cx.update(|_, cx| state.read(cx).engine().cloned());
    let Gate {
        data,
        session,
        shell,
        state,
        ..
    } = gate;
    drop((shell, state));
    if let Some(engine) = engine {
        let _ = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(20), engine.shutdown()).await
        });
    }
    drop((session, data));
    let known = access
        .known_failures
        .get(flow.split(' ').next().unwrap_or_default());
    match (outcome, known) {
        (Ok(()), Some(known)) => panic!(
            "{FAILED}\nflow: {flow}\nexpected: the known failure ({}); it is fixed, so take it off the target's list\nUI state seen: the flow passed\n  {summary}",
            known.reference
        ),
        (Err(failure), Some(known))
            if failure.starts_with(FAILED)
                && failure
                    .lines()
                    .any(|line| line.starts_with(&format!("expected: {}", known.step))) =>
        {
            println!(
                "{KNOWN}: {flow}: {}: {}\n{failure}",
                known.reference, known.step
            )
        }
        (Ok(()), None) => println!("{PASSED}: {flow}\n  {summary}"),
        // A flow staging can't run (a feature it has off) passes with a warning.
        (Err(skipped), _) if skipped.starts_with(SKIPPED) => println!("{skipped}\n  {summary}"),
        (Err(failure), _) => panic!("{failure}"),
    }
}

/// Cut every string in `value` to what shows a conversation's shape.
fn shorten(value: &mut Value) {
    match value {
        Value::String(text) if text.chars().count() > 160 => {
            *text = text.chars().take(160).chain(['…']).collect();
        }
        Value::Array(items) => items.iter_mut().for_each(shorten),
        Value::Object(fields) => fields.values_mut().for_each(shorten),
        _ => {}
    }
}

/// Markers scripts/desktop-release-gate.sh reads. A FAILED flow blocks the
/// release; an INFRA failure (staging or its access down) is reported but
/// does not; a SKIPPED flow could not run on staging. A KNOWN FAILURE is a
/// product defect already written down; only the local target lists any.
const PASSED: &str = "DESKTOP RELEASE GATE PASSED";
const FAILED: &str = "DESKTOP RELEASE GATE FAILED";
const INFRA: &str = "DESKTOP RELEASE GATE INFRA FAILURE";
const SKIPPED: &str = "DESKTOP RELEASE GATE SKIPPED";
const KNOWN: &str = "DESKTOP RELEASE GATE KNOWN FAILURE";

/// The gate could not reach staging: nothing about the app was tested.
fn infra(flow: &str, cause: &str) -> String {
    format!(
        "{INFRA}\nflow: {flow}\nexpected: staging and the gate's access to it work\nUI state seen: {cause}"
    )
}

/// Whether the staging API answers its health check right now.
fn staging_up() -> bool {
    Target::run(&format!(
        "curl -sf -m 10 -o /dev/null {}/healthz",
        target().api
    ))
    .is_ok()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .expect("a free local port")
}

impl Gate<'_> {
    /// Let the UI and the engine run for one tick, then paint, as a frame would.
    pub(super) fn tick(&mut self) {
        self.cx.run_until_parked();
        std::thread::sleep(TICK);
        self.cx.executor().advance_clock(TICK);
        self.cx.run_until_parked();
        self.cx.update(|window, cx| {
            // The test window delivers no display frames of its own; without
            // them a scroll or a glide stays where it began.
            window.simulate_next_frame(cx);
            window.refresh();
            window.draw(cx).clear();
        });
        let toasts = self
            .cx
            .update(|_, cx| crate::toast::messages(cx))
            .into_iter()
            .map(|toast| toast.to_string());
        for toast in toasts {
            if self.toasts.last() != Some(&toast) && !self.toasts.contains(&toast) {
                self.note(format!("toast: {toast}"));
                self.toasts.push(toast);
            }
        }
    }

    pub(super) fn note(&mut self, line: impl Into<String>) {
        let line = format!(
            "+{:>6.1}s {}",
            self.started.elapsed().as_secs_f64(),
            line.into()
        );
        println!("[{}] {line}", self.flow);
        self.timeline.push(line);
    }

    /// Tick until `probe` holds. Its `Err` says what the UI showed instead,
    /// and becomes the failure's "UI state seen".
    pub(super) fn wait<T>(
        &mut self,
        expected: &str,
        limit: Duration,
        mut probe: impl FnMut(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        let deadline = Instant::now() + limit;
        loop {
            match probe(self) {
                Ok(value) => {
                    self.note(format!("ok: {expected}"));
                    return Ok(value);
                }
                Err(seen) if Instant::now() >= deadline => {
                    return Err(self.failure(&format!("{expected} (waited {limit:?})"), &seen));
                }
                Err(_) => self.tick(),
            }
        }
    }

    /// Fail unless `holds`, with `seen` as the UI state.
    pub(super) fn expect(
        &mut self,
        expected: &str,
        holds: bool,
        seen: String,
    ) -> Result<(), String> {
        if holds {
            self.note(format!("ok: {expected}"));
            Ok(())
        } else {
            Err(self.failure(expected, &seen))
        }
    }

    /// The failure report. While staging itself is down it is labelled an
    /// infra failure: the app was not what failed.
    pub(super) fn failure(&mut self, expected: &str, seen: &str) -> String {
        self.keep_evidence(expected);
        let ui = self.ui_state();
        let notices = self.notices();
        let kind = if staging_up() { FAILED } else { INFRA };
        format!(
            "{kind}\nflow: {}\nexpected: {expected}\nUI state seen: {seen}\napp: {ui}\nnotices: {notices:?}\ntoasts shown: {:?}\ntimeline:\n  {}",
            self.flow,
            self.toasts,
            self.timeline.join("\n  ")
        )
    }

    /// Keep what the failure stood on, while the conversation still exists:
    /// the transcript this window holds, then whatever the run's own hook
    /// collects (the server's rows, the computers' event journals). Only a
    /// run that names a folder keeps any; the release gate on staging does
    /// not. Text is cut short: this is for the shape of the conversation.
    fn keep_evidence(&mut self, expected: &str) {
        let Some(folder) = std::env::var_os("ZUSE_GATE_EVIDENCE_DIR") else {
            return;
        };
        let folder = std::path::PathBuf::from(folder);
        let flow = self.flow.split(' ').next().unwrap_or_default().to_owned();
        let shell = self.shell.clone();
        let (chat, mut transcript) = self.cx.update(|_, cx| {
            let state = shell.read(cx).conversation_state(cx);
            let state = state.read(cx);
            (
                state.selected_chat.clone(),
                serde_json::to_value(&state.transcript).unwrap_or_default(),
            )
        });
        shorten(&mut transcript);
        let kept = json!({
            "flow": self.flow,
            "expected": expected,
            "chat": chat,
            "seen": self.screen().brief(),
            "transcript": transcript,
            "timeline": self.timeline,
        });
        let _ = std::fs::create_dir_all(&folder);
        let stamp = self.started.elapsed().as_millis();
        let path = folder.join(format!("flow-{flow}-desktop-{stamp}.json"));
        if let Err(error) = std::fs::write(&path, format!("{kept:#}\n")) {
            eprintln!("release gate: evidence not kept: {error}");
        }
        if let Some(hook) = std::env::var_os("ZUSE_GATE_EVIDENCE_HOOK") {
            let ran = std::process::Command::new(hook)
                .arg(&folder)
                .arg(&flow)
                .arg(chat.unwrap_or_default())
                .stdin(std::process::Stdio::null())
                .status();
            if !ran.is_ok_and(|status| status.success()) {
                eprintln!("release gate: the evidence hook failed");
            }
        }
    }

    /// The flow can't run on staging: it passes with this warning.
    pub(super) fn skipped(&mut self, reason: &str) -> String {
        format!("{SKIPPED}: {}: {reason}", self.flow)
    }

    /// What the window shows, in one line.
    pub(super) fn ui_state(&mut self) -> String {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            let shell = shell.read(cx);
            let state = shell.state.read(cx);
            format!(
                "route={:?} connection={:?} account={:?} cloud={:?} sidebar notice={:?} toasts now={:?}",
                shell.route,
                state.connection,
                state.cloud_user_id(),
                state.cloud_access(),
                shell.sidebar_notice,
                crate::toast::messages(cx)
            )
        })
    }

    /// Quit the app and open it again on the data it left: nothing of the old
    /// one's state is in memory. It is open again whatever went wrong on the
    /// way, so what the flow made can still be deleted, and the failure told.
    pub(super) fn restart_app(&mut self) -> Result<(), String> {
        let state = self.state.clone();
        let engine = self.cx.update(|_, cx| state.read(cx).engine().cloned());
        let next = Box::leak(Box::new(self.cx.new_app()));
        TestAppContext::update(self.cx, |cx| cx.shutdown());
        let data = tempfile::tempdir().map_err(|error| error.to_string())?;
        // The sign-in moves to the next start. In this process the old engine
        // comes up again once it stops; signed in, it would keep the account's
        // one event feed from the next.
        let account = std::path::Path::new("account");
        let login = account.join("session.json");
        let moved = std::fs::create_dir_all(data.path().join(account))
            .and_then(|()| std::fs::rename(self.data.path().join(&login), data.path().join(&login)))
            .map_err(|error| format!("moving the sign-in: {error}"));
        let stopped = engine.map_or(Ok(()), |engine| {
            self.runtime
                .block_on(async {
                    tokio::time::timeout(Duration::from_secs(20), engine.shutdown()).await
                })
                .map(drop)
                .map_err(|_| "the engine did not stop within 20 s".to_owned())
        });
        let copied = copy_data(self.data.path(), data.path())
            .map_err(|error| format!("copying the app's data: {error}"));
        let signed = target()
            .token()
            .and_then(|token| Session::open(target(), &self.runtime, data.path(), token))
            .map(|session| self.session = session);
        let (state, shell, cx) = open_app(next, &self.runtime, data.path());
        self.data = data;
        (self.state, self.shell, self.cx) = (state, shell, cx);
        self.note("the app was quit and opened again");
        if let Err(error) = moved.and(stopped).and(copied).and(signed) {
            return Err(self.failure("the app is quit and opened again on its data", &error));
        }
        self.signed_in()
    }

    /// The app is up and signed in to the staging account with Cloud.
    fn signed_in(&mut self) -> Result<(), String> {
        let state = self.state.clone();
        self.wait(
            "the embedded engine starts",
            Duration::from_secs(120),
            |gate| {
                gate.cx.update(|_, cx| {
                    let state = state.read(cx);
                    match (&state.connection, state.engine()) {
                        (zuse_protocol::view::ConnectionStatus::Ready, Some(_)) => Ok(()),
                        (connection, _) => Err(format!("connection {connection:?}")),
                    }
                })
            },
        )?;
        self.wait(
            "the app shows the staging account signed in with Cloud",
            Duration::from_secs(90),
            |gate| {
                gate.cx.update(|_, cx| {
                    let state = state.read(cx);
                    match (state.cloud_user_id(), state.cloud_access()) {
                        (Some(user), access) if user == target().owner && access.subscribed() => {
                            Ok(())
                        }
                        (user, access) => Err(format!("account {user:?}, Cloud {access:?}")),
                    }
                })
            },
        )?;
        self.enable_interns()
    }

    /// Interns are an experiment each workspace turns on in Settings: turn
    /// them on for the workspace in front.
    pub(super) fn enable_interns(&mut self) -> Result<(), String> {
        let state = self.state.clone();
        let scope = self
            .cx
            .update(|_, cx| state.read(cx).experiment_scope())
            .ok_or_else(|| self.failure("an account scope for Interns", "none"))?;
        self.cx.update(|_, cx| {
            settings::update(settings::SavePolicy::Immediate, cx, |settings| {
                settings.experimental_interns.insert(scope);
            });
        });
        self.tick();
        Ok(())
    }

    /// Call this computer's engine, as the app's own requests do.
    pub(super) fn engine_call(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, String> {
        let engine = self
            .cx
            .update(|_, cx| crate::computers::local_engine(cx))
            .ok_or("no engine for this computer")?;
        let task = self
            .runtime
            .spawn(async move { engine.client().call(method, params).await });
        while !task.is_finished() {
            self.tick();
        }
        self.runtime
            .block_on(task)
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    /// The cloud scope every account-bound engine call carries.
    pub(super) fn scope(&mut self) -> Value {
        let state = self.state.clone();
        self.cx.update(|_, cx| {
            let state = state.read(cx);
            json!({
                "expectedAccountId": state.cloud_user_id(),
                "expectedOrganizationId": state.cloud_organization_id(),
            })
        })
    }

    /// The gate's Cloud project in the workspace in front.
    pub(super) fn project(&mut self) -> &'static str {
        let state = self.state.clone();
        let team = self.cx.update(|_, cx| {
            state.read(cx).cloud_organization_id() == Some(target().team_org.as_str())
        });
        if team {
            &target().team_project
        } else {
            &target().project
        }
    }

    /// Restart the staging API (and the gateway in it).
    pub(super) fn restart_staging_api(&mut self) -> Result<(), String> {
        self.restart_staging_api_watching(|_| {})
    }

    /// [`Self::restart_staging_api`], calling `watch` on every tick while the
    /// restart runs, so a flow can see what the window shows meanwhile.
    pub(super) fn restart_staging_api_watching(
        &mut self,
        mut watch: impl FnMut(&mut Self),
    ) -> Result<(), String> {
        let command = target()
            .restart_api_command
            .clone()
            .ok_or("the gate target has no command that restarts the API")?;
        let task = self.runtime.spawn_blocking(move || Target::run(&command));
        while !task.is_finished() {
            watch(self);
            self.tick();
        }
        if let Err(error) = self
            .runtime
            .block_on(task)
            .map_err(|error| error.to_string())
            .and_then(|restarted| restarted)
        {
            return Err(infra(
                self.flow,
                &format!("restarting the staging API: {error}"),
            ));
        }
        self.note("staging API restarted");
        Ok(())
    }

    /// Have the staging host deliver a signed Slack @mention of the bot
    /// carrying `nonce`, in the thread `thread` when given. Returns what the
    /// host printed: `{"channel", "ts"}`.
    pub(super) fn slack_mention(
        &mut self,
        nonce: &str,
        thread: Option<&str>,
    ) -> Result<Value, everyday::SlackAccess> {
        use everyday::SlackAccess;
        let Some(command) = target().chat_event_command.clone() else {
            return Err(SlackAccess::Missing(
                "no Slack replay command (ZUSE_GATE_SLACK_COMMAND); needs the owner".into(),
            ));
        };
        let safe = |word: &str| {
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        };
        if !safe(nonce) || thread.is_some_and(|ts| !safe(ts)) {
            return Err(SlackAccess::Failed("unsafe Slack replay arguments".into()));
        }
        let command = format!("{command} {nonce} {}", thread.unwrap_or_default());
        let task = self.runtime.spawn_blocking(move || Target::run(&command));
        while !task.is_finished() {
            self.tick();
        }
        let output = self
            .runtime
            .block_on(task)
            .map_err(|error| SlackAccess::Failed(error.to_string()))?;
        match output {
            Ok(printed) => serde_json::from_str(&printed).map_err(|_| {
                SlackAccess::Failed("the Slack replay command printed no JSON".into())
            }),
            // An access script without the verb: the host is not set up yet.
            Err(error) if error.contains("usage:") || error.contains("slack-gate") => {
                Err(SlackAccess::Missing(format!(
                    "the staging host cannot replay Slack events yet ({error}); needs the owner: \
                     install scripts/desktop-release-gate/staging-access.py as \
                     /root/e2e/desktop-gate-access.py and write /etc/zuse/cloud/staging/slack-gate.json"
                )))
            }
            Err(error) => Err(SlackAccess::Failed(error)),
        }
    }

    /// Pull a fault switch on the stack under the app, e.g.
    /// `fault("kill-runtime", &[workspace])`. Only a target with switches
    /// (the local stack) can: elsewhere the flow is skipped, saying so.
    /// Returns what the switch printed.
    pub(super) fn fault(&mut self, switch: &str, args: &[&str]) -> Result<String, String> {
        let Some(command) = target().fault_command.clone() else {
            return Err(self.skipped(&format!(
                "the {} target has no fault switches (needs the local stack: scripts/fast-flows.sh)",
                target().name
            )));
        };
        let safe = |word: &str| {
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
        };
        if !safe(switch) || args.iter().any(|arg| !safe(arg)) {
            return Err(self.failure("fault switch arguments are plain words", switch));
        }
        let line = format!("{command} {switch} {}", args.join(" "));
        let task = self.runtime.spawn_blocking(move || Target::run(&line));
        while !task.is_finished() {
            self.tick();
        }
        match self
            .runtime
            .block_on(task)
            .map_err(|error| error.to_string())
        {
            Ok(Ok(printed)) => {
                self.note(format!("fault switch {switch} {args:?}: {printed}"));
                Ok(printed)
            }
            Ok(Err(error)) | Err(error) => Err(infra(
                self.flow,
                &format!("the fault switch {switch} failed: {error}"),
            )),
        }
    }

    /// The composer's pickers in front.
    pub(super) fn pickers(&mut self) -> Entity<crate::pickers::Pickers> {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            shell
                .read(cx)
                .chat(cx)
                .composer()
                .read(cx)
                .pickers()
                .clone()
        })
    }

    pub(super) fn cloud_picker(&mut self) -> crate::pickers::GateCloud {
        let pickers = self.pickers();
        self.cx.update(|_, cx| pickers.read(cx).gate_cloud(cx))
    }
}

#[gpui::test]
fn flow_1_new_intern_on_cloud(cx: &mut TestAppContext) {
    run("1 New Intern on Cloud", cx, intern::new_intern_on_cloud);
}

#[gpui::test]
fn flow_2_new_cloud_chat(cx: &mut TestAppContext) {
    run("2 New chat on Cloud", cx, cloud_chat::new_cloud_chat);
}

#[gpui::test]
fn flow_3_cloud_chat_reconnects(cx: &mut TestAppContext) {
    run(
        "3 Cloud chat reconnects",
        cx,
        cloud_chat::reconnects_after_api_restart,
    );
}

#[gpui::test]
fn flow_4_slack_settings(cx: &mut TestAppContext) {
    run("4 Settings Slack", cx, settings_flows::slack_panel);
}

#[gpui::test]
fn flow_5_agent_accounts(cx: &mut TestAppContext) {
    run("5 Agent accounts", cx, settings_flows::agent_accounts);
}

#[gpui::test]
fn flow_6_intern_kickoff_and_question(cx: &mut TestAppContext) {
    run(
        "6 Intern kickoff and question",
        cx,
        everyday::intern_kickoff,
    );
}

#[gpui::test]
fn flow_7_intern_worker_thread(cx: &mut TestAppContext) {
    run("7 Intern worker thread", cx, everyday::intern_worker_thread);
}

#[gpui::test]
fn flow_8_team_chat_stays_connected(cx: &mut TestAppContext) {
    run(
        "8 Team chat stays connected",
        cx,
        everyday::team_chat_stays_connected,
    );
}

#[gpui::test]
fn flow_9_deploy_shows_no_reconnect(cx: &mut TestAppContext) {
    run(
        "9 Deploy shows no reconnect",
        cx,
        everyday::deploy_shows_no_reconnect,
    );
}

#[gpui::test]
fn flow_10_slack_started_chat(cx: &mut TestAppContext) {
    run("10 Slack-started chat", cx, everyday::slack_started_chat);
}

#[gpui::test]
fn flow_11_team_intern(cx: &mut TestAppContext) {
    run("11 Team Intern", cx, team_intern::team_intern);
}

#[gpui::test]
fn flow_12_cloud_chat_model_change(cx: &mut TestAppContext) {
    run(
        "12 Cloud chat model change",
        cx,
        owner_scenarios::cloud_chat_model_change,
    );
}

#[gpui::test]
fn flow_13_intern_model_change(cx: &mut TestAppContext) {
    run(
        "13 Cloud Intern model change",
        cx,
        owner_scenarios::intern_model_change,
    );
}

#[gpui::test]
fn flow_14_steer_running_turn(cx: &mut TestAppContext) {
    run(
        "14 Steer a running turn",
        cx,
        owner_scenarios::steer_running_turn,
    );
}

#[gpui::test]
fn flow_15_intern_answer_while_asleep(cx: &mut TestAppContext) {
    run(
        "15 Intern question answered while asleep",
        cx,
        owner_scenarios::intern_answer_while_asleep,
    );
}

#[gpui::test]
fn flow_16_models_while_asleep(cx: &mut TestAppContext) {
    run(
        "16 Model list on a sleeping computer",
        cx,
        owner_scenarios::models_while_asleep,
    );
}

#[gpui::test]
fn flow_17_queue_send_next_once(cx: &mut TestAppContext) {
    run(
        "17 Queue Send next once",
        cx,
        owner_scenarios::queue_send_next_once,
    );
}

#[gpui::test]
fn flow_18_runtime_killed_mid_turn(cx: &mut TestAppContext) {
    run(
        "18 Runtime killed mid-turn",
        cx,
        faults::runtime_killed_mid_turn,
    );
}

#[gpui::test]
fn flow_19_model_stops_responding(cx: &mut TestAppContext) {
    run(
        "19 Model stops responding",
        cx,
        faults::model_stops_responding,
    );
}

#[gpui::test]
fn flow_20_image_on_text_only_model(cx: &mut TestAppContext) {
    run(
        "20 Image on a text-only model",
        cx,
        faults::image_on_text_only_model,
    );
}

#[gpui::test]
fn flow_21_connection_drops_mid_turn(cx: &mut TestAppContext) {
    run(
        "21 Connection drops mid-turn",
        cx,
        faults::connection_drops_mid_turn,
    );
}

#[gpui::test]
fn flow_22_runtime_killed_as_chat_starts(cx: &mut TestAppContext) {
    run(
        "22 Runtime killed as the chat starts",
        cx,
        faults::runtime_killed_as_the_chat_starts,
    );
}

#[gpui::test]
fn flow_23_click_a_questions_option(cx: &mut TestAppContext) {
    run(
        "23 Click a question's option",
        cx,
        faults::click_a_questions_option,
    );
}

#[gpui::test]
fn flow_24_intern_threads_on_two_models(cx: &mut TestAppContext) {
    run(
        "24 Intern threads on two models",
        cx,
        everyday::intern_threads_on_two_models,
    );
}

#[gpui::test]
fn flow_25_message_after_stop(cx: &mut TestAppContext) {
    run("25 A message after Stop", cx, faults::message_after_stop);
}

#[gpui::test]
fn flow_26_stop_with_a_message_waiting(cx: &mut TestAppContext) {
    run(
        "26 Stop with a message waiting",
        cx,
        faults::stop_with_a_message_waiting,
    );
}

#[gpui::test]
fn flow_27_database_traffic(cx: &mut TestAppContext) {
    run("27 Database traffic", cx, traffic::stays_small);
}

/// The stopped engine closes its stores a moment after it stopped: they fold
/// up while they are copied, and what they held is in the copy all the same.
#[test]
fn stores_that_close_while_they_are_copied_are_copied_whole() {
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::SeqCst};
    let old = tempfile::tempdir().unwrap();
    let path = old.path().join("docs.sqlite3");
    let open = |path: &std::path::Path| {
        let store = rusqlite::Connection::open(path).unwrap();
        store.busy_timeout(Duration::from_secs(5)).unwrap();
        store
    };
    open(&path)
        .execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE docs(id INTEGER PRIMARY KEY);")
        .unwrap();
    let (saved, over) = (AtomicI64::new(0), AtomicBool::new(false));
    let failed = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !over.load(SeqCst) {
                let store = open(&path);
                store
                    .execute("INSERT INTO docs DEFAULT VALUES", [])
                    .unwrap();
                saved.fetch_add(1, SeqCst);
            }
        });
        let failed = (0..200).find_map(|round| {
            let next = tempfile::tempdir().unwrap();
            let before = saved.load(SeqCst);
            if let Err(error) = copy_data(old.path(), next.path()) {
                return Some(format!("copy {round}: {error}"));
            }
            let docs = open(&next.path().join("docs.sqlite3")).query_row(
                "SELECT count(*) FROM docs",
                [],
                |row| row.get::<_, i64>(0),
            );
            match docs {
                Ok(docs) if docs >= before => None,
                docs => Some(format!("copy {round}: {docs:?} of {before} saved")),
            }
        });
        over.store(true, SeqCst);
        failed
    });
    assert_eq!(failed, None);
}

#[gpui::test]
fn flow_28_stop_cuts_the_credit_request(cx: &mut TestAppContext) {
    run(
        "28 Stop cuts the credit request",
        cx,
        faults::stop_cuts_the_credit_request,
    );
}
