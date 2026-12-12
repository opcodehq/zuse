//! Read the selected agent's executable once in the background, so its first
//! start doesn't wait on a freshly restored disk. Providers that restore disks
//! lazily (E2B, Boat) otherwise spend seconds paging in a ~300 MB binary at
//! the first prompt; here that read overlaps credentials and the checkout.
use std::{io::Read, path::Path, time::Instant};

/// The environment variable the harness release sets for `agent`.
fn executable_var(agent: &str) -> &'static str {
    match agent {
        "codex" => "CODEX_EXECUTABLE",
        "grok" => "GROK_EXECUTABLE",
        "antigravity" => "ANTIGRAVITY_EXECUTABLE",
        _ => "CLAUDE_CODE_EXECUTABLE",
    }
}

/// Where the selected agent's executable is recorded for the boot supervisor,
/// which starts reading it before this process exists on the next restart.
const RECORD: &str = "cloud-agent-executable";

/// `bundle` is the adopted harness bundle's executable, when there is one;
/// otherwise the image's CLI from the harness release environment.
pub fn spawn(agent: &str, data: &Path, bundle: Option<std::path::PathBuf>) {
    let Some(path) = bundle
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os(executable_var(agent)))
        .filter(|p| !p.is_empty())
    else {
        return;
    };
    let _ = write_record(data, Path::new(&path));
    let agent = agent.to_owned();
    let _ = std::thread::Builder::new()
        .name("agent-warmup".into())
        .spawn(move || {
            let started = Instant::now();
            match read_through(Path::new(&path)) {
                Ok(bytes) => tracing::info!(
                    agent,
                    bytes,
                    duration_ms = started.elapsed().as_millis() as u64,
                    "Agent executable warmed"
                ),
                Err(error) => tracing::debug!(agent, %error, "Agent executable warm-up skipped"),
            }
        });
}

/// Replace the record atomically. The data folder is task-writable, so never
/// open an existing entry (a FIFO there would block startup): write a fresh
/// file and rename it over whatever is at the record path.
fn write_record(data: &Path, executable: &Path) -> std::io::Result<()> {
    use std::io::Write as _;
    let temporary = data.join(format!(".{RECORD}.{}", std::process::id()));
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    file.write_all(executable.as_os_str().as_encoded_bytes())?;
    drop(file);
    std::fs::rename(&temporary, data.join(RECORD))
}

/// Sequentially read a file and discard it; the page cache keeps the bytes.
fn read_through(path: &Path) -> std::io::Result<u64> {
    let mut file = std::fs::File::open(path)?;
    let mut buffer = vec![0; 1 << 20];
    let mut total = 0;
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(total),
            n => total += n as u64,
        }
    }
}
