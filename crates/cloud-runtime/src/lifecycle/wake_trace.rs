//! Bounded, best-effort local wake timings; no credentials or HTTP traffic.
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};
static NEXT: AtomicU64 = AtomicU64::new(0);
pub(super) struct Trace {
    directory: PathBuf,
    binding: Value,
    started: Instant,
    events: Vec<Value>,
}
impl Trace {
    pub(super) fn start(
        directory: &Path,
        workspace: &str,
        operation: &str,
        generation: i64,
        disk: &str,
    ) -> Option<Self> {
        if generation < 1
            || [workspace, operation, disk].iter().any(|s| {
                s.is_empty()
                    || s.len() > 128
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
        {
            return None;
        }
        let meta = fs::symlink_metadata(directory).ok()?;
        if !meta.is_dir()
            || meta.file_type().is_symlink()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
        {
            return None;
        }
        let mut trace = Self {
            directory: directory.into(),
            binding: json!({"workspaceId":workspace,"operationId":operation,"generation":generation,"storageIncarnationId":disk}),
            started: Instant::now(),
            events: Vec::new(),
        };
        trace.record("wake-observed");
        Some(trace)
    }
    pub(super) fn record(&mut self, stage: &'static str) {
        const STAGES: &[&str] = &[
            "wake-observed",
            "authorize-start",
            "authorized",
            "grant-start",
            "granted",
            "grant-not-configured",
            "transport-not-required",
            "transport-reset-start",
            "transport-reset-complete",
            "resumed-ack-start",
            "resumed-acknowledged",
            "core-reopened",
            "authorization-not-admitted",
            "connection-not-admitted",
            "transport-recovery-required",
        ];
        if self.events.len() >= 16 || !STAGES.contains(&stage) {
            return;
        }
        self.events.push(json!({"stage":stage,"elapsedMs":self.started.elapsed().as_millis().min(u64::MAX as u128) as u64}));
        let body = json!({"version":1,"binding":self.binding,"events":self.events});
        let Ok(bytes) = serde_json::to_vec(&body) else {
            return;
        };
        if bytes.len() > 8192 {
            return;
        }
        let temporary = self.directory.join(format!(
            ".resume-trace-{}-{}.next",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| -> std::io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&temporary)?;
            file.write_all(&bytes)?;
            // Diagnostic data need not fsync each stage on the measured critical path.
            // Rename replaces a preexisting symlink/hardlink entry without following it.
            fs::rename(&temporary, self.directory.join("resume-timing.json"))
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
    }
}
pub(super) fn record(trace: &mut Option<Trace>, stage: &'static str) {
    if let Some(trace) = trace {
        trace.record(stage)
    }
}
