//! Portable repository checkpoints for moving an agent between execution hosts.
//! Capture only after stopping writers. Restore into a new directory; never merge
//! a checkpoint into an existing checkout. Runtime credentials are not included.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::{Cursor, Read, Seek, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

/// Bounds both transport bytes and decompressed data, including repository history.
pub const MAX_BYTES: usize = 20 * 1024 * 1024;
const MAX_FILES: usize = 10_000;
const FORMAT: u32 = 1;
pub mod receive;
pub mod v2;

const UNSUPPORTED_LINK: &str = "Symbolic links and submodules are not supported by handoff yet";
const TOO_LARGE: &str = "exceed the 20 MB handoff limit";
const TOO_MANY: &str = "exceed the 10,000-file handoff limit";

/// Git reports names as bytes. Explain names the portable format cannot carry.
fn name(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| {
        anyhow::anyhow!(
            "File names that are not valid UTF-8 are not supported by handoff yet: {}",
            String::from_utf8_lossy(bytes)
        )
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    pub head: String,
    pub branch: Option<String>,
    /// Relative to the repository root, so a task started in a subfolder stays there.
    pub cwd: String,
    /// Caller-owned conversation checkpoint; no engine-local provider session ids.
    pub conversation: serde_json::Value,
    pub untracked: Vec<String>,
    /// Paths recorded with `git add -N`: tracked by the index, content only in
    /// the worktree. Omitted when empty so older receivers accept the archive.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub intent_to_add: Vec<String>,
}

pub struct Checkpoint {
    pub bytes: Vec<u8>,
    pub sha256: String,
}

fn regular_tree(root: &Path, revision: &str) -> Result<()> {
    let tree = git(root, &["ls-tree", "-rlz", revision])?;
    let mut total = 0usize;
    let mut files = 0usize;
    for entry in tree.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let file = name(
            entry
                .splitn(2, |b| *b == b'\t')
                .nth(1)
                .context("Invalid Git tree")?,
        )?;
        ensure!(
            entry.starts_with(b"100644 ") || entry.starts_with(b"100755 "),
            "{UNSUPPORTED_LINK}: {file}"
        );
        path(file)?;
        let header = std::str::from_utf8(
            entry
                .split(|b| *b == b'\t')
                .next()
                .context("Invalid Git tree")?,
        )?;
        let size = header
            .split_whitespace()
            .nth(3)
            .context("Missing Git file size")?
            .parse::<usize>()?;
        total = total
            .checked_add(size)
            .context("Repository tree is too large")?;
        files += 1;
        ensure!(total <= MAX_BYTES, "Committed files {TOO_LARGE}");
        ensure!(files <= MAX_FILES, "Committed files {TOO_MANY}");
    }
    Ok(())
}

fn regular_index(root: &Path) -> Result<()> {
    let entries = git(root, &["ls-files", "--stage", "-z"])?;
    let mut objects = tempfile::tempfile()?;
    let mut files = 0usize;
    for entry in entries.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        files += 1;
        ensure!(files <= MAX_FILES, "Staged files {TOO_MANY}");
        let mut parts = entry.splitn(2, |b| *b == b'\t');
        let header = std::str::from_utf8(parts.next().context("Invalid index")?)?;
        let file = name(parts.next().context("Invalid index")?)?;
        let mut fields = header.split_whitespace();
        ensure!(
            matches!(fields.next(), Some("100644" | "100755")),
            "{UNSUPPORTED_LINK}: {file}"
        );
        let object = fields.next().context("Missing index object")?;
        ensure!(
            fields.next() == Some("0"),
            "Resolve merge conflicts before handoff"
        );
        writeln!(objects, "{object}")?;
    }
    objects.rewind()?;
    let output = output(
        command(root)
            .args(["cat-file", "--batch-check=%(objectsize)"])
            .stdin(objects),
    )?;
    let mut total = 0usize;
    for size in std::str::from_utf8(&output)?.lines() {
        total = total
            .checked_add(size.parse()?)
            .context("Index is too large")?;
        ensure!(total <= MAX_BYTES, "Staged files {TOO_LARGE}");
    }
    Ok(())
}

fn regular_patch(bytes: &[u8]) -> Result<()> {
    for line in bytes.split(|b| *b == b'\n') {
        if [
            b"old mode ".as_slice(),
            b"new mode ",
            b"new file mode ",
            b"deleted file mode ",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
        {
            ensure!(
                !line.ends_with(b"120000") && !line.ends_with(b"160000"),
                "{UNSUPPORTED_LINK}"
            );
        }
    }
    Ok(())
}

fn command(root: &Path) -> Command {
    let mut command = Command::new("git");
    // Ambient Git variables must not redirect a snapshot to another repository.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_NAMESPACE",
    ] {
        command.env_remove(name);
    }
    // Receiving a bundle must not run global checkout filters or inherit
    // command-scoped configuration supplied to the host process.
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_CONFIG_") {
            command.env_remove(name);
        }
    }
    command.env("GIT_TERMINAL_PROMPT", "0");
    command.env("GIT_CONFIG_NOSYSTEM", "1");
    #[cfg(unix)]
    command.env("GIT_CONFIG_GLOBAL", "/dev/null");
    #[cfg(windows)]
    command.env("GIT_CONFIG_GLOBAL", "NUL");
    command.args([
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.autocrlf=false",
        "-c",
        "protocol.file.allow=always",
    ]);
    command.current_dir(root);
    command
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    output(command(root).args(args))
}

const GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(unix)]
fn kill_process_group(pid: u32) {
    unsafe extern "C" {
        fn kill(pid: std::os::raw::c_int, sig: std::os::raw::c_int) -> std::os::raw::c_int;
    }
    const SIGKILL: std::os::raw::c_int = 9;
    if let Ok(pgid) = i32::try_from(pid)
        && pgid > 1
    {
        unsafe {
            kill(-pgid, SIGKILL);
        }
    }
}

struct ChildGuard(Option<std::process::Child>);
impl ChildGuard {
    fn kill_and_reap(&mut self) {
        if let Some(mut child) = self.0.take() {
            #[cfg(unix)]
            kill_process_group(child.id());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
}

fn output(command: &mut Command) -> Result<Vec<u8>> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().context("Missing git output")?;
    let mut guard = ChildGuard(Some(child));
    let deadline = std::time::Instant::now() + GIT_TIMEOUT;
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let res = stdout
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = tx.send(res);
    });
    let bytes = match rx.recv_timeout(GIT_TIMEOUT) {
        Ok(Ok(bytes)) => {
            let _ = reader.join();
            bytes
        }
        Ok(Err(error)) => {
            guard.kill_and_reap();
            let _ = reader.join();
            return Err(error.into());
        }
        Err(_) => {
            // Do not join `reader`: a surviving descendant holding stdout open would hang.
            guard.kill_and_reap();
            anyhow::bail!("Git timed out preparing the repository checkpoint");
        }
    };
    if bytes.len() > MAX_BYTES {
        guard.kill_and_reap();
        anyhow::bail!("Project changes {TOO_LARGE}");
    }
    let status = loop {
        let child = guard.0.as_mut().context("Missing git process")?;
        if let Some(status) = child.try_wait()? {
            guard.0 = None;
            break status;
        }
        if std::time::Instant::now() >= deadline {
            guard.kill_and_reap();
            anyhow::bail!("Git timed out preparing the repository checkpoint");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    ensure!(
        status.success(),
        "Git could not prepare the repository checkpoint"
    );
    Ok(bytes)
}

fn path(value: &str) -> Result<&Path> {
    ensure!(
        !value.is_empty() && value.len() <= 4096 && !value.contains(['\\', '\0', ':']),
        "Invalid checkpoint path"
    );
    let p = Path::new(value);
    ensure!(p.components().all(|c| matches!(c, Component::Normal(s) if !s.to_string_lossy().eq_ignore_ascii_case(".git"))), "Invalid checkpoint path");
    // Components normalizes `a/./b`; require one unambiguous spelling.
    ensure!(
        value.split('/').all(|c| !matches!(c, "" | "." | "..")),
        "Invalid checkpoint path"
    );
    Ok(p)
}

fn regular(root: &Path, relative: &str) -> Result<PathBuf> {
    let relative = path(relative)?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        ensure!(
            !fs::symlink_metadata(&current)?.file_type().is_symlink(),
            "{UNSUPPORTED_LINK}: {}",
            relative.display()
        );
    }
    ensure!(
        fs::metadata(&current)?.is_file(),
        "Checkpoint entry must be a regular file"
    );
    Ok(current)
}

fn text(bytes: Vec<u8>) -> Result<String> {
    Ok(String::from_utf8(bytes)?
        .trim_end_matches(['\r', '\n'])
        .to_owned())
}

/// Captures local commits, index state, worktree changes and non-ignored new files.
/// The caller must hold its execution barrier for the entire capture.
pub fn capture(cwd: &Path, conversation: serde_json::Value) -> Result<Checkpoint> {
    ensure!(cwd.is_dir(), "This chat's folder no longer exists");
    let root = PathBuf::from(text(
        git(cwd, &["rev-parse", "--show-toplevel"])
            .map_err(|_| anyhow::anyhow!("This chat's folder is not a Git repository"))?,
    )?);
    let cwd = fs::canonicalize(cwd)?;
    let relative = cwd
        .strip_prefix(fs::canonicalize(&root)?)?
        .to_str()
        .context("Non-UTF-8 working directory")?
        .replace('\\', "/");
    let head = text(
        git(&root, &["rev-parse", "--verify", "HEAD"])
            .map_err(|_| anyhow::anyhow!("Commit at least once before preparing a handoff"))?,
    )?;
    // Reject gitlinks and symbolic links before Git can materialize them remotely.
    regular_tree(&root, "HEAD")?;
    regular_index(&root)?;
    let branch = text(git(&root, &["rev-parse", "--abbrev-ref", "HEAD"])?)?;
    let staged = git(
        &root,
        &[
            "diff",
            "--cached",
            "--binary",
            "--no-ext-diff",
            "--no-textconv",
            "HEAD",
            "--",
        ],
    )?;
    let working = git(
        &root,
        &["diff", "--binary", "--no-ext-diff", "--no-textconv", "--"],
    )?;
    regular_patch(&staged)?;
    regular_patch(&working)?;
    let names = git(&root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let mut untracked = Vec::new();
    for entry in names.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let file = name(entry)?;
        // Git lists an untracked folder holding another repository as `dir/`.
        ensure!(
            !file.ends_with('/'),
            "Nested Git repositories are not supported by handoff yet: {}",
            file.trim_end_matches('/')
        );
        untracked.push(file.to_owned());
    }
    ensure!(untracked.len() <= MAX_FILES, "Untracked files {TOO_MANY}");
    // `git add -N` paths appear as additions only in the worktree diff.
    let intent_to_add = git(
        &root,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "--diff-filter=A",
            "-z",
            "--",
        ],
    )?
    .split(|b| *b == 0)
    .filter(|e| !e.is_empty())
    .map(|entry| name(entry).map(str::to_owned))
    .collect::<Result<Vec<_>>>()?;
    // Check new symlinks in the index/worktree too, including paths added since HEAD.
    let tracked = git(&root, &["ls-files", "-z"])?;
    let mut tracked_bytes = 0u64;
    for entry in tracked.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let name = name(entry)?;
        path(name)?;
        if root.join(name).exists() || fs::symlink_metadata(root.join(name)).is_ok() {
            let file = regular(&root, name)?;
            tracked_bytes = tracked_bytes
                .checked_add(fs::metadata(file)?.len())
                .context("Worktree is too large")?;
            ensure!(
                tracked_bytes <= MAX_BYTES as u64,
                "Project files {TOO_LARGE}"
            );
        }
    }
    let temporary = tempfile::tempdir()?;
    let bundle = temporary.path().join("repository.bundle");
    git(
        &root,
        &[
            "bundle",
            "create",
            bundle.to_str().context("Invalid bundle path")?,
            "HEAD",
        ],
    )?;
    ensure!(
        fs::metadata(&bundle)?.len() <= MAX_BYTES as u64,
        "Repository history exceeds the 20 MB handoff limit"
    );
    let manifest = Manifest {
        version: FORMAT,
        head,
        branch: (branch != "HEAD").then_some(branch),
        cwd: relative,
        conversation,
        untracked: untracked.clone(),
        intent_to_add,
    };
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut total = 0usize;
    let mut put = |name: &str, bytes: &[u8], mode: u32| -> Result<()> {
        total = total
            .checked_add(bytes.len())
            .context("Checkpoint is too large")?;
        ensure!(
            total <= MAX_BYTES,
            "Chat history and project changes {TOO_LARGE}"
        );
        archive.start_file(name, options.unix_permissions(mode))?;
        archive.write_all(bytes)?;
        Ok(())
    };
    put("manifest.json", &serde_json::to_vec(&manifest)?, 0o600)?;
    put("repository.bundle", &fs::read(bundle)?, 0o600)?;
    put("index.patch", &staged, 0o600)?;
    put("worktree.patch", &working, 0o600)?;
    for name in untracked {
        let file = regular(&root, &name)?;
        ensure!(
            fs::metadata(&file)?.len() <= MAX_BYTES as u64,
            "{name} is larger than the 20 MB handoff limit"
        );
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(&file)?.permissions().mode() & 0o777
        };
        #[cfg(not(unix))]
        let mode = 0o644;
        put(&format!("untracked/{name}"), &fs::read(file)?, mode)?;
    }
    let bytes = archive.finish()?.into_inner();
    ensure!(
        bytes.len() <= MAX_BYTES,
        "Chat history and project changes {TOO_LARGE}"
    );
    Ok(Checkpoint {
        sha256: format!("{:x}", Sha256::digest(&bytes)),
        bytes,
    })
}

/// Validates the entire archive before creating a checkout. The destination must
/// not exist; failed imports leave no partially usable project behind.
pub fn restore(bytes: &[u8], sha256: &str, destination: &Path) -> Result<Manifest> {
    ensure!(
        bytes.len() <= MAX_BYTES && format!("{:x}", Sha256::digest(bytes)) == sha256,
        "Checkpoint integrity check failed"
    );
    ensure!(
        !destination.try_exists()? && fs::symlink_metadata(destination).is_err(),
        "Handoff destination already exists"
    );
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    ensure!(
        archive.len() <= MAX_FILES + 4,
        "Too many checkpoint entries"
    );
    let parent = destination.parent().context("Missing handoff parent")?;
    fs::create_dir_all(parent)?;
    // Keep expanded bytes beside the destination, so receivers can sweep what
    // a crash leaves behind instead of leaking it into the system temp folder.
    let temporary = tempfile::tempdir_in(parent)?;
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().to_owned();
        let relative = path(&name)?;
        ensure!(
            seen.insert(name.clone())
                && !entry.is_dir()
                && entry
                    .unix_mode()
                    .is_none_or(|m| m & 0o170000 == 0 || m & 0o170000 == 0o100000),
            "Invalid checkpoint entry"
        );
        total = total
            .checked_add(entry.size())
            .context("Checkpoint is too large")?;
        ensure!(
            total <= MAX_BYTES as u64,
            "Decompressed checkpoint exceeds 20 MB"
        );
        let target = temporary.path().join(relative);
        fs::create_dir_all(target.parent().context("Invalid entry")?)?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)?;
        let copied = std::io::copy(&mut entry.by_ref().take(MAX_BYTES as u64 + 1), &mut output)?;
        ensure!(copied == entry.size(), "Invalid checkpoint entry size");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(
                entry.unix_mode().unwrap_or(0o644) & 0o777,
            ))?;
        }
    }
    let manifest: Manifest =
        serde_json::from_slice(&fs::read(temporary.path().join("manifest.json"))?)?;
    ensure!(
        manifest.version == FORMAT
            && matches!(manifest.head.len(), 40 | 64)
            && manifest.head.bytes().all(|b| b.is_ascii_hexdigit()),
        "Unsupported checkpoint manifest"
    );
    if !manifest.cwd.is_empty() {
        path(&manifest.cwd)?;
    }
    let mut expected: HashSet<String> = [
        "manifest.json",
        "repository.bundle",
        "index.patch",
        "worktree.patch",
    ]
    .map(str::to_owned)
    .into_iter()
    .collect();
    for name in &manifest.intent_to_add {
        path(name)?;
    }
    for name in &manifest.untracked {
        path(name)?;
        ensure!(
            expected.insert(format!("untracked/{name}")),
            "Duplicate untracked path"
        );
    }
    ensure!(
        seen == expected,
        "Checkpoint entries do not match the manifest"
    );
    let staging = tempfile::tempdir_in(parent)?;
    let checkout = staging.path().join("checkout");
    git(
        parent,
        &[
            "clone",
            "--no-checkout",
            "--",
            temporary
                .path()
                .join("repository.bundle")
                .to_str()
                .context("Invalid bundle")?,
            checkout.to_str().context("Invalid checkout")?,
        ],
    )?;
    regular_tree(&checkout, &manifest.head)?;
    git(&checkout, &["reset", "--hard", &manifest.head, "--"])?;
    if let Some(branch) = &manifest.branch {
        git(&checkout, &["check-ref-format", "--branch", branch])?;
        git(&checkout, &["checkout", "-B", branch])?;
    } else {
        git(&checkout, &["checkout", "--detach", &manifest.head])?;
    }
    // Never carry a machine-local bundle URL into future fetch/push operations.
    git(&checkout, &["remote", "remove", "origin"])?;
    for (patch, indexed) in [("index.patch", true), ("worktree.patch", false)] {
        let file = temporary.path().join(patch);
        if fs::metadata(&file)?.len() == 0 {
            continue;
        }
        regular_patch(&fs::read(&file)?)?;
        let file = file.to_str().context("Invalid patch path")?;
        let args = if indexed {
            vec!["apply", "--index", "--binary", "--", file]
        } else {
            vec!["apply", "--binary", "--", file]
        };
        git(&checkout, &args)?;
    }
    if !manifest.intent_to_add.is_empty() {
        let mut args = vec!["add", "--intent-to-add", "--"];
        args.extend(manifest.intent_to_add.iter().map(String::as_str));
        git(&checkout, &args)?;
    }
    for name in &manifest.untracked {
        let target = checkout.join(path(name)?);
        ensure!(
            !target.try_exists()? && fs::symlink_metadata(&target).is_err(),
            "Untracked file collides with a tracked file"
        );
        fs::create_dir_all(target.parent().context("Invalid untracked path")?)?;
        fs::copy(temporary.path().join("untracked").join(name), target)?;
    }
    // Git does not record empty directories; a task can still have started
    // inside one. Restore its relative cwd before publishing the checkpoint.
    fs::create_dir_all(checkout.join(&manifest.cwd))?;
    fs::rename(checkout, destination)?;
    Ok(manifest)
}

#[cfg(test)]
mod tests;
