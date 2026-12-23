//! Terminals — PTY sessions owned by this device (feature-inventory §3.4; port of
//! zuse's `terminals.ts` over `portable-pty`).
//!
//! - `open` spawns the user's login shell in the chat's cwd; `subscribe` replays a
//!   bounded 1MB window (resumable via `afterSeq`) then tails live output, batched
//!   at [`TERMINAL_OUTPUT_BATCH_MS`]; data rides base64 (PTY bytes ≠ UTF-8).
//! - Live shells survive subscriber detach — a detached session is the user's
//!   running process, kept until its tab is explicitly closed, its managed
//!   checkout is archived, or the engine exits.
//!   Only EXITED sessions expire (30min TTL on their inert replay buffers), and
//!   [`MAX_TERMINALS`] bounds leakage from renderers that lost their tab state.
//! - Ownership: M5 is single-user local — every IPC/relay caller is the device
//!   owner, so the per-user owner re-checks from zuse's Router land with real
//!   multi-account auth in M6.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use portable_pty::PtySize;
#[cfg(not(windows))]
use portable_pty::{CommandBuilder, native_pty_system};
#[cfg(windows)]
mod windows;
use tokio::sync::mpsc;

use zuse_doc::TERMINAL_OUTPUT_BATCH_MS;
use zuse_protocol::{TerminalEvent, TerminalSession};

use crate::{EngineError, new_id};

const MAX_TERMINALS: usize = 32;
const MAX_INPUT_BYTES: usize = 64 * 1024;
const MAX_REPLAY_BYTES: usize = 1024 * 1024;
const EXITED_TTL: Duration = Duration::from_secs(30 * 60);
const REAPER_INTERVAL: Duration = Duration::from_secs(60);
const RESTARTED_BANNER: &str =
    "\r\n\x1b[2m[Computer restarted: this is a new shell; the previous session ended]\x1b[0m\r\n";

#[derive(serde::Serialize, serde::Deserialize)]
struct Restorable {
    id: String,
    owner: String,
    cwd: String,
}

struct LiveTerminal {
    owner: Option<String>,
    /// Ran one command to its end: its output stays listed for the owner after
    /// it exits, and a restart never reopens it as a shell.
    one_shot: bool,
    description: TerminalSession,
    cwd: std::path::PathBuf,
    // Keep the private action script alive until the shell exits or the tab is closed.
    initial_script: Option<tempfile::NamedTempFile>,
    #[cfg(all(test, windows))]
    process_id: u32,
    #[cfg(unix)]
    shell_pid: Option<u32>,
    master: Option<Box<dyn portable_pty::MasterPty + Send>>,
    writer: Option<Box<dyn Write + Send>>,
    killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
    #[cfg(windows)]
    reader_thread: Option<std::thread::JoinHandle<()>>,
    #[cfg(windows)]
    cleanup: Option<Arc<windows::Cleanup>>,
    subscribers: Vec<mpsc::UnboundedSender<TerminalEvent>>,
    replay: VecDeque<TerminalEvent>,
    replay_bytes: usize,
    seq: u64,
    last_active_at: std::time::Instant,
    exited: bool,
}

impl LiveTerminal {
    /// Stamp a seq, append to the bounded replay window, and fan out to live
    /// subscribers. On `Exit` the subscriber senders are dropped so every
    /// attached stream ends after delivering the event.
    fn emit(&mut self, event: TerminalEvent) {
        self.last_active_at = std::time::Instant::now();
        let bytes = match &event {
            TerminalEvent::Data { data, .. } => data.len(),
            TerminalEvent::Exit { .. } => 16,
        };
        self.replay.push_back(event.clone());
        self.replay_bytes += bytes;
        while self.replay_bytes > MAX_REPLAY_BYTES && self.replay.len() > 1 {
            if let Some(dropped) = self.replay.pop_front() {
                self.replay_bytes -= match &dropped {
                    TerminalEvent::Data { data, .. } => data.len(),
                    TerminalEvent::Exit { .. } => 16,
                };
            }
        }
        self.subscribers.retain(|tx| tx.send(event.clone()).is_ok());
        if matches!(event, TerminalEvent::Exit { .. }) {
            self.initial_script.take();
            self.exited = true;
            self.subscribers.clear();
        }
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }
}

struct TerminalsInner {
    sessions: Mutex<HashMap<String, Arc<Mutex<LiveTerminal>>>>,
    /// Where open chat terminals are remembered, so a computer that restarts
    /// without its memory reopens them. Unset: terminals are not remembered.
    restore_path: Mutex<Option<std::path::PathBuf>>,
    /// Held from snapshot through publication, so concurrent opens and closes
    /// publish in order and the newest state wins.
    save_lock: Mutex<()>,
    host_environment: Mutex<Arc<std::collections::BTreeMap<String, zeroize::Zeroizing<String>>>>,
}

/// First event sequence for a restored shell (see [`Terminals::restore`]).
fn restored_seq_base() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_micros() as u64)
}

impl Drop for TerminalsInner {
    fn drop(&mut self) {
        let sessions = self
            .sessions
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, session)| session)
            .collect::<Vec<_>>();
        for session in sessions {
            dispose(&session, true);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub struct Terminals {
    inner: Arc<TerminalsInner>,
}

impl Default for Terminals {
    fn default() -> Self {
        Self::new()
    }
}

/// What [`Terminals::open_session`] starts beyond a plain shell in a folder.
#[derive(Default)]
struct Launch<'a> {
    shell: Option<&'a str>,
    environment: Option<&'a HashMap<String, String>>,
    command: Option<&'a str>,
    /// Shown above the shell's own output.
    intro: Option<&'a str>,
    /// Set for a terminal that ends with its command.
    one_shot: Option<OneShot<'a>>,
    id: Option<String>,
}

struct OneShot<'a> {
    owner: &'a str,
    title: &'a str,
}

/// How a command run by [`Terminals::run_to_end`] finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandEnd {
    Exited(i32),
    TimedOut,
}

fn clamp_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols: cols.clamp(2, 500),
        rows: rows.clamp(1, 300),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// The user's interactive shell: `$SHELL`, else the platform default.
fn selected_shell() -> String {
    if cfg!(windows) {
        return std::env::var("COMSPEC").unwrap_or_else(|_| "powershell.exe".into());
    }
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "/bin/zsh".into()
            } else {
                "/bin/bash".into()
            }
        })
}

impl Terminals {
    /// Requires a tokio runtime (spawns the exited-session reaper).
    pub fn new() -> Self {
        let terminals = Self {
            inner: Arc::new(TerminalsInner {
                sessions: Mutex::new(HashMap::new()),
                restore_path: Mutex::new(None),
                save_lock: Mutex::new(()),
                host_environment: Mutex::new(Arc::new(std::collections::BTreeMap::new())),
            }),
        };
        tokio::spawn(reaper_task(Arc::downgrade(&terminals.inner)));
        terminals
    }

    /// Task-local values never enter terminal descriptions or action scripts.
    /// Existing PTYs retain their original process environment.
    pub fn set_host_environment(
        &self,
        values: Arc<std::collections::BTreeMap<String, zeroize::Zeroizing<String>>>,
    ) {
        *lock(&self.inner.host_environment) = values;
    }

    /// Workload values shared with explicitly configured background services.
    /// Runtime bootstrap credentials are never part of this map.
    pub fn host_environment(
        &self,
    ) -> Arc<std::collections::BTreeMap<String, zeroize::Zeroizing<String>>> {
        lock(&self.inner.host_environment).clone()
    }

    /// Open a login shell in `cwd`. The PTY outlives every subscriber; it dies on
    /// [`Self::close`], managed-checkout archive, shell exit + TTL, or engine shutdown.
    pub fn open(&self, cwd: &str, cols: u16, rows: u16) -> Result<TerminalSession, EngineError> {
        self.open_with_environment(cwd, cols, rows, &HashMap::new())
    }

    /// UI shells belong to a chat on this execution environment. Discovery never
    /// creates a process and does not expose project-action or other-chat PTYs.
    pub fn open_owned(
        &self,
        owner: &str,
        cwd: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalSession, EngineError> {
        let session = self.open(cwd, cols, rows)?;
        let live = self.session(&session.id)?;
        lock(&live).owner = Some(owner.into());
        self.remember();
        Ok(session)
    }

    /// Remember open chat terminals in `path` from now on.
    pub fn persist_to(&self, path: std::path::PathBuf) {
        *lock(&self.inner.restore_path) = Some(path);
    }

    fn restorable(&self) -> Vec<Restorable> {
        let sessions = lock(&self.inner.sessions);
        let mut entries = sessions
            .values()
            .filter_map(|session| {
                let session = lock(session);
                let owner = session.owner.clone()?;
                (!session.exited && !session.one_shot).then(|| Restorable {
                    id: session.description.id.clone(),
                    owner,
                    cwd: session.description.cwd.clone(),
                })
            })
            .collect::<Vec<_>>();
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        entries
    }

    fn save(&self, entries: &[Restorable]) {
        let Some(path) = lock(&self.inner.restore_path).clone() else {
            return;
        };
        let write = || -> std::io::Result<()> {
            let temporary = path.with_extension("tmp");
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&temporary)?;
            file.write_all(&serde_json::to_vec(entries).unwrap_or_default())?;
            file.sync_all()?;
            std::fs::rename(&temporary, &path)
        };
        if let Err(error) = write() {
            tracing::debug!(%error, "open terminals not remembered");
        }
    }

    fn remember(&self) {
        let _publishing = lock(&self.inner.save_lock);
        let entries = self.restorable();
        self.save(&entries);
    }

    /// Reopen the chat terminals remembered before the process last ended, with
    /// their original ids so attached views reconnect. Each is a fresh shell
    /// (the old process is gone) that starts by saying so. Returns how many.
    pub fn restore(&self) -> usize {
        let Some(path) = lock(&self.inner.restore_path).clone() else {
            return 0;
        };
        let entries: Vec<Restorable> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let mut restored = 0;
        for entry in entries.into_iter().take(MAX_TERMINALS) {
            if entry.id.is_empty()
                || entry.id.len() > 128
                || entry.id.chars().any(char::is_control)
                || lock(&self.inner.sessions).contains_key(&entry.id)
            {
                continue;
            }
            let Ok(session) = self.open_session(
                &entry.cwd,
                80,
                24,
                Launch {
                    id: Some(entry.id),
                    ..Launch::default()
                },
            ) else {
                continue;
            };
            if let Ok(live) = self.session(&session.id) {
                let mut live = lock(&live);
                live.owner = Some(entry.owner);
                // Same id, new shell: start its events past any cursor a
                // client kept from the old one, so a reconnect with that
                // `afterSeq` still replays the restart notice. Microseconds
                // since the epoch outrun the old shell's per-chunk counter.
                live.seq = live.seq.max(restored_seq_base());
                let seq = live.next_seq();
                live.emit(TerminalEvent::Data {
                    seq,
                    data: BASE64.encode(RESTARTED_BANNER),
                });
                restored += 1;
            }
        }
        self.remember();
        restored
    }

    pub fn list_owned(&self, owner: &str) -> Vec<TerminalSession> {
        let sessions = lock(&self.inner.sessions);
        let mut result = sessions
            .values()
            .filter_map(|session| {
                let session = lock(session);
                (session.owner.as_deref() == Some(owner) && (!session.exited || session.one_shot))
                    .then(|| session.description.clone())
            })
            .collect::<Vec<_>>();
        result.sort_by(|a, b| a.id.cmp(&b.id));
        result
    }

    /// Open a login shell with host-resolved environment overrides.
    pub fn open_with_environment(
        &self,
        cwd: &str,
        cols: u16,
        rows: u16,
        environment: &HashMap<String, String>,
    ) -> Result<TerminalSession, EngineError> {
        self.open_with_shell_and_environment(cwd, cols, rows, None, environment)
    }

    /// Explicit shell override (tests use `/bin/sh`).
    pub fn open_with_shell(
        &self,
        cwd: &str,
        cols: u16,
        rows: u16,
        shell: Option<&str>,
    ) -> Result<TerminalSession, EngineError> {
        self.open_with_shell_and_environment(cwd, cols, rows, shell, &HashMap::new())
    }

    /// Explicit shell and environment override for focused integration tests.
    pub fn open_with_shell_and_environment(
        &self,
        cwd: &str,
        cols: u16,
        rows: u16,
        shell: Option<&str>,
        environment: &HashMap<String, String>,
    ) -> Result<TerminalSession, EngineError> {
        self.open_session(
            cwd,
            cols,
            rows,
            Launch {
                shell,
                environment: Some(environment),
                ..Launch::default()
            },
        )
    }

    /// Run an exact command in a fresh interactive login shell. On Unix, only a
    /// short bootstrap crosses the PTY's limited initial canonical line buffer.
    pub fn open_with_command(
        &self,
        cwd: &str,
        cols: u16,
        rows: u16,
        environment: &HashMap<String, String>,
        command: &str,
        intro: Option<&str>,
    ) -> Result<TerminalSession, EngineError> {
        self.open_session(
            cwd,
            cols,
            rows,
            Launch {
                environment: Some(environment),
                command: Some(command),
                intro,
                ..Launch::default()
            },
        )
    }

    /// Run `command` in a terminal that ends with it, and wait. The output
    /// stays listed for `owner` like any exited terminal's, detached from
    /// `cwd` so removing that folder does not close it.
    pub(crate) async fn run_to_end(
        &self,
        owner: &str,
        title: &str,
        cwd: &str,
        environment: &HashMap<String, String>,
        command: &str,
        timeout: Duration,
    ) -> Result<(TerminalSession, CommandEnd), EngineError> {
        let session = self.open_session(
            cwd,
            120,
            32,
            Launch {
                environment: Some(environment),
                command: Some(command),
                one_shot: Some(OneShot { owner, title }),
                ..Launch::default()
            },
        )?;
        let mut events = self.subscribe(&session.id, None)?;
        let ended = async {
            while let Some(event) = events.recv().await {
                if let TerminalEvent::Exit { exit_code, .. } = event {
                    return exit_code;
                }
            }
            -1
        };
        tokio::pin!(ended);
        let end = match tokio::time::timeout(timeout, &mut ended).await {
            Ok(code) => CommandEnd::Exited(code),
            Err(_) => {
                self.stop_now(&session.id, timeout);
                // Leave time for the stopped shell's exit to be recorded.
                let _ = tokio::time::timeout(Duration::from_secs(5), &mut ended).await;
                CommandEnd::TimedOut
            }
        };
        if let Ok(live) = self.session(&session.id) {
            lock(&live).cwd = std::path::PathBuf::new();
        }
        Ok((session, end))
    }

    /// Say why in the terminal, then kill its shell and whatever it is running.
    fn stop_now(&self, terminal_id: &str, after: Duration) {
        let Ok(live) = self.session(terminal_id) else {
            return;
        };
        let mut live = lock(&live);
        let seq = live.next_seq();
        live.emit(TerminalEvent::Data {
            seq,
            data: BASE64.encode(format!(
                "\r\n\x1b[2mStopped after {} seconds\x1b[0m\r\n",
                after.as_secs()
            )),
        });
        // A foreground command is its own process group and may ignore the
        // hangup an ordinary close sends.
        #[cfg(unix)]
        if let Some(group) = live
            .master
            .as_ref()
            .and_then(|master| master.process_group_leader())
            .filter(|group| *group > 1)
        {
            // SAFETY: only signals the group in this terminal's foreground.
            unsafe { libc::kill(-group, libc::SIGKILL) };
        }
        #[cfg(unix)]
        if let Some(shell) = live.shell_pid {
            // SAFETY: the shell is unreaped until this session records its exit.
            unsafe { libc::kill(shell as i32, libc::SIGKILL) };
        }
        let _ = live.killer.kill();
    }

    fn open_session(
        &self,
        cwd: &str,
        cols: u16,
        rows: u16,
        launch: Launch<'_>,
    ) -> Result<TerminalSession, EngineError> {
        let Launch {
            shell,
            environment,
            command,
            intro,
            one_shot,
            id,
        } = launch;
        self.forget_oldest_output();
        if lock(&self.inner.sessions).len() >= MAX_TERMINALS {
            return Err(EngineError::Other(format!(
                "Too many open terminals (maximum {MAX_TERMINALS})"
            )));
        }
        if !std::fs::metadata(cwd).map(|m| m.is_dir()).unwrap_or(false) {
            return Err(EngineError::Other(
                "Session working directory is unavailable".into(),
            ));
        }

        // A worktree's own variables, then the caller's.
        let mut variables = zuse_providers::checkout_env::for_directory(cwd);
        variables.extend(environment.into_iter().flatten().map(|(name, value)| {
            (name.clone(), value.clone())
        }));

        let shell = shell.map(str::to_string).unwrap_or_else(selected_shell);
        let shell_name = std::path::Path::new(&shell)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| shell.clone());

        #[cfg(windows)]
        let (initial_script, bootstrap) = (
            None,
            command.map(|command| {
                let exit = if one_shot.is_some() { "exit\r" } else { "" };
                format!("{command}\r{exit}")
            }),
        );
        #[cfg(not(windows))]
        let (initial_script, bootstrap) = if let Some(command) = command {
            let (suffix, source) = match (shell_name.as_str(), one_shot.is_some()) {
                ("fish", false) => (".fish", "source \"$ZUSE_ACTION_SCRIPT\"\r"),
                ("fish", true) => (
                    ".fish",
                    "source \"$ZUSE_ACTION_SCRIPT\"; exit $status\r",
                ),
                (_, false) => (".sh", ". \"$ZUSE_ACTION_SCRIPT\"\r"),
                (_, true) => (".sh", ". \"$ZUSE_ACTION_SCRIPT\"; exit $?\r"),
            };
            let mut script = tempfile::Builder::new()
                .prefix("zuse-action-")
                .suffix(suffix)
                .tempfile()?;
            script.write_all(command.as_bytes())?;
            script.flush()?;
            (Some(script), Some(source.to_string()))
        } else {
            (None, None)
        };

        #[cfg(windows)]
        let (master, mut child) =
            windows::open(&shell, cwd, clamp_size(cols, rows), &variables)
                .map_err(|e| EngineError::Other(format!("could not open Windows terminal: {e}")))?;
        #[cfg(not(windows))]
        let (master, mut child) = {
            let pty = native_pty_system();
            let pair = pty
                .openpty(clamp_size(cols, rows))
                .map_err(|e| EngineError::Other(format!("could not open a pty: {e}")))?;
            let mut cmd = CommandBuilder::new(&shell);
            if !cfg!(windows) {
                cmd.arg("-l"); // login shell — the user's real PATH/profile
            }
            cmd.cwd(cwd);
            cmd.env("TERM", "xterm-256color");
            cmd.env("COLORTERM", "truecolor");
            cmd.env("TERM_PROGRAM", "Zuse");
            for (name, value) in lock(&self.inner.host_environment).iter() {
                cmd.env(name, value.as_str());
            }
            for (name, value) in &variables {
                cmd.env(name, value);
            }
            if let Some(script) = initial_script.as_ref() {
                cmd.env("ZUSE_ACTION_SCRIPT", script.path());
            }
            let child = pair
                .slave
                .spawn_command(cmd)
                .map_err(|e| EngineError::Other(format!("could not spawn {shell_name}: {e}")))?;
            drop(pair.slave);
            (pair.master, child)
        };
        #[cfg(unix)]
        let shell_pid = child.process_id();
        let killer = child.clone_killer();
        let reader = master
            .try_clone_reader()
            .map_err(|e| EngineError::Other(format!("pty reader: {e}")))?;
        let writer = master
            .take_writer()
            .map_err(|e| EngineError::Other(format!("pty writer: {e}")))?;

        let id = id.unwrap_or_else(new_id);
        let description = TerminalSession {
            id: id.clone(),
            cwd: cwd.into(),
            shell: shell_name,
            title: one_shot.as_ref().map(|run| run.title.to_string()),
        };
        let session = Arc::new(Mutex::new(LiveTerminal {
            cwd: std::path::PathBuf::from(cwd),
            owner: one_shot.as_ref().map(|run| run.owner.to_string()),
            one_shot: one_shot.is_some(),
            #[cfg(unix)]
            shell_pid,
            description: description.clone(),
            initial_script,
            #[cfg(all(test, windows))]
            process_id: child.process_id().expect("ConPTY child has a process id"),
            master: Some(master),
            writer: Some(writer),
            killer,
            #[cfg(windows)]
            reader_thread: None,
            #[cfg(windows)]
            cleanup: None,
            subscribers: Vec::new(),
            replay: VecDeque::new(),
            replay_bytes: 0,
            seq: 0,
            last_active_at: std::time::Instant::now(),
            exited: false,
        }));
        if let Some(intro) = intro {
            let mut live = lock(&session);
            let seq = live.next_seq();
            live.emit(TerminalEvent::Data {
                seq,
                data: BASE64.encode(intro),
            });
        }
        lock(&self.inner.sessions).insert(id.clone(), session.clone());

        // Raw PTY bytes: blocking reader thread → batcher task (12ms windows).
        let (raw_tx, raw_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let reader_thread = std::thread::Builder::new()
            .name(format!("pty-read-{id}"))
            .spawn(move || read_pty(reader, raw_tx))
            .map_err(|e| {
                #[cfg(windows)]
                {
                    lock(&self.inner.sessions).remove(&id);
                    dispose(&session, true);
                }
                EngineError::Other(format!("pty reader thread: {e}"))
            })?;
        #[cfg(windows)]
        {
            lock(&session).reader_thread = Some(reader_thread);
        }
        #[cfg(not(windows))]
        drop(reader_thread);
        #[cfg(not(windows))]
        let wait = tokio::task::spawn_blocking(move || child.wait());
        #[cfg(windows)]
        let wait = {
            // Shell lifetime must not consume workers needed by other Windows
            // process pipes, nor delay resuming a new terminal behind them.
            let (tx, rx) = tokio::sync::oneshot::channel();
            std::thread::Builder::new()
                .name(format!("pty-wait-{id}"))
                .spawn(move || {
                    let _ = tx.send(child.wait());
                })
                .map_err(|e| {
                    lock(&self.inner.sessions).remove(&id);
                    dispose(&session, true);
                    EngineError::Other(format!("pty wait thread: {e}"))
                })?;
            tokio::spawn(async move { rx.await.map_err(std::io::Error::other)? })
        };
        tokio::spawn(pump_output(Arc::downgrade(&session), raw_rx, wait));

        if let Some(bootstrap) = bootstrap
            && let Err(err) = self.write_bytes(&id, bootstrap.as_bytes())
        {
            let _ = self.close(&id);
            return Err(err);
        }

        Ok(description)
    }

    /// Output kept after a command ended must not use up the room for live
    /// terminals: when that runs out, the oldest goes first.
    fn forget_oldest_output(&self) {
        let mut sessions = lock(&self.inner.sessions);
        if sessions.len() < MAX_TERMINALS {
            return;
        }
        let oldest = sessions
            .iter()
            .filter_map(|(id, session)| {
                let session = lock(session);
                (session.one_shot && session.exited).then(|| (session.last_active_at, id.clone()))
            })
            .min()
            .map(|(_, id)| id);
        if let Some(id) = oldest {
            sessions.remove(&id);
        }
    }

    fn session(&self, terminal_id: &str) -> Result<Arc<Mutex<LiveTerminal>>, EngineError> {
        lock(&self.inner.sessions)
            .get(terminal_id)
            .cloned()
            .ok_or_else(|| EngineError::Other("Terminal not found".into()))
    }

    /// Replay (from `after_seq`, bounded 1MB window) then live tail. The stream
    /// ends after `Exit`; detaching (dropping the stream) leaves the PTY running.
    pub fn subscribe(
        &self,
        terminal_id: &str,
        after_seq: Option<u64>,
    ) -> Result<mpsc::UnboundedReceiver<TerminalEvent>, EngineError> {
        let session = self.session(terminal_id)?;
        let mut session = lock(&session);
        session.last_active_at = std::time::Instant::now();
        let (tx, rx) = mpsc::unbounded_channel();
        let after = after_seq.unwrap_or(0);
        for event in &session.replay {
            let seq = match event {
                TerminalEvent::Data { seq, .. } | TerminalEvent::Exit { seq, .. } => *seq,
            };
            if seq > after {
                let _ = tx.send(event.clone());
            }
        }
        if !session.exited {
            session.subscribers.push(tx);
        }
        // On an exited session `tx` drops here: the stream ends after the replay.
        Ok(rx)
    }

    /// Write input bytes; `data` is base64 (matching `Data` events), with a plain
    /// UTF-8 fallback for lenient callers.
    pub fn write(&self, terminal_id: &str, data: &str) -> Result<(), EngineError> {
        let bytes = BASE64
            .decode(data)
            .unwrap_or_else(|_| data.as_bytes().to_vec());
        self.write_bytes(terminal_id, &bytes)
    }

    /// Write trusted host-side bytes without applying the RPC base64 decoder.
    pub fn write_bytes(&self, terminal_id: &str, bytes: &[u8]) -> Result<(), EngineError> {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(EngineError::Other("Terminal input is too large".into()));
        }
        let session = self.session(terminal_id)?;
        let mut session = lock(&session);
        if session.exited {
            return Err(EngineError::Other("Terminal has exited".into()));
        }
        session.last_active_at = std::time::Instant::now();
        let writer = session
            .writer
            .as_mut()
            .ok_or_else(|| EngineError::Other("Terminal has exited".into()))?;
        writer
            .write_all(&bytes)
            .and_then(|_| writer.flush())
            .map_err(|e| EngineError::Other(format!("Terminal write failed: {e}")))
    }

    pub fn resize(&self, terminal_id: &str, cols: u16, rows: u16) -> Result<(), EngineError> {
        let session = self.session(terminal_id)?;
        let mut session = lock(&session);
        session.last_active_at = std::time::Instant::now();
        if session.exited {
            return Ok(());
        }
        let Some(master) = session.master.as_ref() else {
            return Ok(());
        };
        master
            .resize(clamp_size(cols, rows))
            .map_err(|e| EngineError::Other(format!("Terminal resize failed: {e}")))
    }

    /// Kill the shell (if still running) and drop the session + replay buffer.
    pub fn close(&self, terminal_id: &str) -> Result<(), EngineError> {
        let session = lock(&self.inner.sessions)
            .remove(terminal_id)
            .ok_or_else(|| EngineError::Other("Terminal not found".into()))?;
        self.remember();
        if dispose(&session, true) {
            Ok(())
        } else {
            Err(EngineError::Other(
                "Windows terminal reader did not finish cleanup".into(),
            ))
        }
    }

    /// A detached shell still owns its working files until explicitly closed.
    pub(crate) fn has_live_checkout(&self, checkout: &std::path::Path) -> bool {
        lock(&self.inner.sessions).values().any(|session| {
            let session = lock(session);
            if session.exited {
                return false;
            }
            let cwd = std::fs::canonicalize(&session.cwd).unwrap_or_else(|_| session.cwd.clone());
            cwd.starts_with(checkout)
        })
    }

    /// Archive owns filesystem admission while retiring a managed checkout.
    /// Remove every matching tab, including detached shells and exited replay
    /// buffers, without touching terminals in other checkouts.
    pub(crate) async fn close_checkout(
        &self,
        checkout: &std::path::Path,
    ) -> Result<(), EngineError> {
        let mut removed = Vec::new();
        lock(&self.inner.sessions).retain(|id, session| {
            let cwd = {
                let session = lock(session);
                std::fs::canonicalize(&session.cwd).unwrap_or_else(|_| session.cwd.clone())
            };
            if cwd.starts_with(checkout) {
                removed.push((id.clone(), session.clone()));
                false
            } else {
                true
            }
        });
        if removed.is_empty() {
            return Ok(());
        }
        let mut exits = Vec::new();
        for (_, session) in &removed {
            let mut session = lock(session);
            if !session.exited {
                let (tx, rx) = mpsc::unbounded_channel();
                session.subscribers.push(tx);
                exits.push(rx);
            }
        }
        // Keep the sessions alive until their wait/output tasks observe real
        // exit. On Unix a stop request only sends SIGHUP; shutdown handlers may
        // still be saving files that must reach the checkpoint.
        let stopping = removed.clone();
        let stopped = tokio::task::spawn_blocking(move || {
            for (_, session) in stopping {
                let mut session = lock(&session);
                if !session.exited
                    && let Err(error) = session.killer.kill()
                {
                    tracing::debug!(%error, "archive terminal stop request failed");
                }
            }
        })
        .await
        .is_ok();
        let confirmed = stopped
            && tokio::time::timeout(
                Duration::from_secs(5),
                futures::future::join_all(exits.into_iter().map(|mut rx| async move {
                    while let Some(event) = rx.recv().await {
                        if matches!(event, TerminalEvent::Exit { .. }) {
                            return true;
                        }
                    }
                    false
                })),
            )
            .await
            .is_ok_and(|exited| exited.into_iter().all(|exited| exited));
        // Platform cleanup can wait for reader threads. Keep it off the async
        // worker, and finish every session even if one cleanup fails.
        let mut finished = false;
        if confirmed {
            let cleanup = removed.clone();
            finished = tokio::task::spawn_blocking(move || {
                let mut finished = true;
                for (_, session) in cleanup {
                    finished &= dispose(&session, true);
                }
                finished
            })
            .await
            .unwrap_or(false);
        }
        if finished {
            self.remember();
            Ok(())
        } else {
            lock(&self.inner.sessions).extend(removed);
            self.remember();
            Err(EngineError::Other(
                "Could not finish stopping the worktree terminals. The worktree was retained."
                    .into(),
            ))
        }
    }

    /// Any live PTY (the reaper prunes exited ones) — restarts kill shells, so
    /// the auto-updater waits for none.
    pub fn any_open(&self) -> bool {
        !lock(&self.inner.sessions).is_empty()
    }

    /// Engine shutdown: kill every live shell.
    pub fn shutdown(&self) {
        // Remember what was open before killing it: a computer that does not
        // keep memory reopens these when it wakes.
        self.remember();
        // Nothing after this point may overwrite that list.
        *lock(&self.inner.restore_path) = None;
        let sessions: Vec<_> = lock(&self.inner.sessions).drain().map(|(_, s)| s).collect();
        for session in sessions {
            dispose(&session, true);
        }
    }
}

fn dispose(session: &Arc<Mutex<LiveTerminal>>, kill: bool) -> bool {
    let mut session = lock(session);
    session.subscribers.clear();
    if kill
        && !session.exited
        && let Err(err) = session.killer.kill()
    {
        tracing::debug!(error = %err, "terminal kill failed (already exited?)");
    }
    session.initial_script.take();
    #[cfg(windows)]
    {
        let cleanup = windows::Cleanup::start(&mut session);
        drop(session);
        if !cleanup.wait(Duration::from_secs(5)) {
            tracing::warn!("Windows terminal cleanup did not acknowledge completion");
            return false;
        }
    }
    true
}

/// Blocking PTY reader: forwards raw chunks until EOF. A closed PTY reads as an
/// error on some platforms (EIO on Linux once the shell exits) — both end the loop.
fn read_pty(mut reader: Box<dyn Read + Send>, tx: mpsc::UnboundedSender<Vec<u8>>) {
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if tx.send(buf[..n].to_vec()).is_err() {
                    // ConPTY must finish writing even when the output pump is
                    // gone; stopping this reader can deadlock ClosePseudoConsole.
                    #[cfg(not(windows))]
                    break;
                }
            }
        }
    }
}

/// Batches raw chunks into `Data` events every [`TERMINAL_OUTPUT_BATCH_MS`].
/// ConPTY keeps its output pipe open while the pseudoconsole handle is alive, even after
/// the child exits, so child wait and output reads must be driven concurrently. Once the
/// child is gone we close the PTY handles, drain its final buffered output, then emit `Exit`.
/// Holds only a weak session handle so a closed terminal tears this task down.
async fn pump_output(
    session: Weak<Mutex<LiveTerminal>>,
    mut raw_rx: mpsc::UnboundedReceiver<Vec<u8>>,
    mut wait: tokio::task::JoinHandle<Result<portable_pty::ExitStatus, std::io::Error>>,
) {
    let batch = Duration::from_millis(TERMINAL_OUTPUT_BATCH_MS);
    let emit = |buffer: Vec<u8>| -> bool {
        let Some(session) = session.upgrade() else {
            return false;
        };
        let mut session = lock(&session);
        let seq = session.next_seq();
        session.emit(TerminalEvent::Data {
            seq,
            data: BASE64.encode(&buffer),
        });
        true
    };

    // Start a batch only when output arrives; idle terminals need no timer.
    let flush = tokio::time::sleep(batch);
    tokio::pin!(flush);
    let mut buffer = Vec::new();
    let mut raw_open = true;
    let mut exit_code = None;

    while raw_open || exit_code.is_none() {
        tokio::select! {
            chunk = raw_rx.recv(), if raw_open => match chunk {
                Some(chunk) => {
                    if buffer.is_empty() {
                        flush.as_mut().reset(tokio::time::Instant::now() + batch);
                    }
                    buffer.extend_from_slice(&chunk);
                },
                None => raw_open = false,
            },
            result = &mut wait, if exit_code.is_none() => {
                exit_code = Some(match result {
                    Ok(Ok(status)) => status.exit_code() as i32,
                    Ok(Err(err)) => {
                        tracing::debug!(error = %err, "terminal wait failed");
                        -1
                    }
                    Err(err) => {
                        tracing::debug!(error = %err, "terminal wait task failed");
                        -1
                    }
                });

                let Some(session) = session.upgrade() else {
                    return;
                };
                #[cfg(windows)]
                {
                    let cleanup = windows::Cleanup::start(&mut lock(&session));
                    if !cleanup.wait_async().await {
                        tracing::warn!("Windows terminal cleanup failed");
                    }
                }
                #[cfg(not(windows))]
                {
                    let (master, writer) = {
                        let mut session = lock(&session);
                        (session.master.take(), session.writer.take())
                    };
                    let _ = tokio::task::spawn_blocking(move || {
                        drop(writer);
                        drop(master);
                    }).await;
                }
            }
            _ = &mut flush, if !buffer.is_empty() => {
                if !emit(std::mem::take(&mut buffer)) {
                    return;
                }
            }
        }
    }

    if !buffer.is_empty() && !emit(buffer) {
        return;
    }
    if let Some(session) = session.upgrade() {
        let mut session = lock(&session);
        let seq = session.next_seq();
        session.emit(TerminalEvent::Exit {
            seq,
            exit_code: exit_code.unwrap_or(-1),
            signal: None,
        });
    }
}

/// Live shells never expire on idleness — a detached session is the user's running
/// process. Only EXITED sessions are swept after [`EXITED_TTL`]: they're inert
/// replay buffers held so a returning viewer can show the tail + exit status.
async fn reaper_task(inner: Weak<TerminalsInner>) {
    let mut tick = tokio::time::interval(REAPER_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await; // consume the immediate first tick
    loop {
        tick.tick().await;
        let Some(inner) = inner.upgrade() else { break };
        let mut sessions = lock(&inner.sessions);
        sessions.retain(|_, session| {
            let session = lock(session);
            !(session.exited && session.last_active_at.elapsed() > EXITED_TTL)
        });
    }
}

#[cfg(all(test, unix))]
mod workload_tests;
