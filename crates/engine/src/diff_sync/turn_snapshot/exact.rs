//! The bytes on disk, where git would store others.
//!
//! `git add` rewrites content on the way in (`core.autocrlf`, `text`, `eol`,
//! `ident`, `working-tree-encoding`), so a tree it wrote does not say what the files looked like.
//! Restoring needs that, so a saved state is a second tree that differs from
//! git's only in those files. Content filters (large file storage) keep git's
//! version: what they store is a pointer, and the file comes back through the
//! filter.
use super::*;
use std::collections::HashSet;

const MAX_LISTING_BYTES: usize = 64 * 1024 * 1024;

/// Run git on `paths` (or other stdin) with `store`'s objects.
async fn run(
    root: &Path,
    snapshot: &TreeSnapshot,
    index: &Path,
    args: &[&str],
    stdin: Vec<u8>,
) -> Result<Vec<u8>, EngineError> {
    let output = snapshot_git(root, &snapshot.store, index, args, Some(stdin)).await?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    Err(EngineError::Other(format!(
        "git {}: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

/// The paths among `paths` whose Git attribute `name` has a value: `filter`
/// for files a content filter handles, `working-tree-encoding` for files git
/// stores in another encoding.
async fn with_attribute(
    root: &Path,
    snapshot: &TreeSnapshot,
    index: &Path,
    name: &str,
    paths: &[Vec<u8>],
) -> Result<HashSet<Vec<u8>>, EngineError> {
    let args = ["check-attr", "-z", "--stdin", name];
    if paths.is_empty() {
        return Ok(HashSet::new());
    }
    let listed = run(root, snapshot, index, &args, nul_joined(paths)).await?;
    let fields: Vec<&[u8]> = listed.split(|byte| *byte == 0).collect();
    Ok(fields
        .chunks_exact(3)
        .filter(|field| !matches!(field[2], b"unspecified" | b"unset"))
        .map(|field| field[0].to_vec())
        .collect())
}

fn nul_joined(paths: &[Vec<u8>]) -> Vec<u8> {
    paths
        .iter()
        .flat_map(|path| path.iter().copied().chain([0]))
        .collect()
}

/// The object ids of files as they are on disk, in the order of `paths`.
async fn hash_files(
    root: &Path,
    snapshot: &TreeSnapshot,
    index: &Path,
    paths: &[Vec<u8>],
    write: bool,
) -> Result<Vec<String>, EngineError> {
    let mut stdin = Vec::new();
    for path in paths {
        // One path a line, less a carriage return at its end; git reads a
        // quoted one like a C string.
        if path.iter().any(|byte| matches!(byte, b'\n' | b'\r')) || path.starts_with(b"\"") {
            stdin.push(b'"');
            for byte in path {
                match byte {
                    b'\n' => stdin.extend_from_slice(b"\\n"),
                    b'\r' => stdin.extend_from_slice(b"\\r"),
                    b'"' | b'\\' => stdin.extend_from_slice(&[b'\\', *byte]),
                    _ => stdin.push(*byte),
                }
            }
            stdin.push(b'"');
        } else {
            stdin.extend_from_slice(path);
        }
        stdin.push(b'\n');
    }
    let mut args = vec!["hash-object", "--no-filters", "--stdin-paths"];
    if write {
        args.push("-w");
    }
    let hashed = run(root, snapshot, index, &args, stdin).await?;
    let ids: Vec<String> = String::from_utf8_lossy(&hashed)
        .lines()
        .map(str::to_owned)
        .collect();
    if ids.len() != paths.len() {
        return Err(EngineError::Other("git hash-object: missing ids".into()));
    }
    Ok(ids)
}

/// `snapshot`, holding the bytes on disk. Files git stored unchanged have the
/// size of their blob, so nothing is read twice unless something differs.
/// Another encoding can take as many bytes, so those files are always read.
pub(in crate::diff_sync) async fn exact(
    root: &Path,
    snapshot: &TreeSnapshot,
) -> Result<TreeSnapshot, EngineError> {
    let listed = super::super::capture_git_in(
        root,
        &["ls-tree", "-r", "-z", "-l", snapshot.tree()],
        MAX_LISTING_BYTES,
        Some(snapshot),
    )
    .await?;
    if listed.truncated {
        return Err(EngineError::Other("Too many files to save.".into()));
    }
    let checkout = root.to_path_buf();
    // (mode, path) of the regular files, by whether their size on disk is
    // their blob's.
    type Files = Vec<(Vec<u8>, Vec<u8>)>;
    let (same_size, mut changed): (Files, Files) = tokio::task::spawn_blocking(move || {
        let (mut same_size, mut changed) = (Files::new(), Files::new());
        for line in listed.stdout.split(|byte| *byte == 0) {
            let file = || {
                // "100644 blob <id>     123\t<path>"
                let tab = line.iter().position(|byte| *byte == b'\t')?;
                let path = &line[tab + 1..];
                let mut fields = line[..tab]
                    .split(|byte| *byte == b' ')
                    .filter(|field| !field.is_empty());
                let mode = fields.next().filter(|mode| mode.starts_with(b"100"))?;
                let size: u64 = std::str::from_utf8(fields.nth(2)?).ok()?.parse().ok()?;
                let metadata =
                    std::fs::symlink_metadata(checkout.join(path_argument(path))).ok()?;
                metadata
                    .is_file()
                    .then(|| (metadata.len() == size, (mode.to_vec(), path.to_vec())))
            };
            match file() {
                Some((true, file)) => same_size.push(file),
                Some((false, file)) => changed.push(file),
                None => {}
            }
        }
        (same_size, changed)
    })
    .await
    .map_err(|error| EngineError::Other(format!("saved files: {error}")))?;
    let index = snapshot
        .store
        .dir
        .join(format!("index-{}", uuid::Uuid::new_v4()));
    let paths: Vec<Vec<u8>> = same_size.iter().map(|(_, path)| path.clone()).collect();
    let encoded = with_attribute(root, snapshot, &index, "working-tree-encoding", &paths).await?;
    let same_size = same_size.into_iter();
    changed.extend(same_size.filter(|(_, path)| encoded.contains(path)));
    // Left out of the snapshot: the tree has an older state on purpose.
    changed.retain(|(_, path)| !snapshot.skips(path));
    if changed.is_empty() {
        return Ok(snapshot.clone());
    }
    let written = async {
        let args = ["read-tree", snapshot.tree()];
        run(root, snapshot, &index, &args, Vec::new()).await?;
        let paths: Vec<Vec<u8>> = changed.iter().map(|(_, path)| path.clone()).collect();
        let filtered = with_attribute(root, snapshot, &index, "filter", &paths).await?;
        changed.retain(|(_, path)| !filtered.contains(path));
        let paths: Vec<Vec<u8>> = changed.iter().map(|(_, path)| path.clone()).collect();
        let ids = hash_files(root, snapshot, &index, &paths, true).await?;
        let mut entries = Vec::new();
        for ((mode, path), id) in changed.iter().zip(ids) {
            entries.extend_from_slice(mode);
            entries.extend_from_slice(format!(" {id}\t").as_bytes());
            entries.extend_from_slice(path);
            entries.push(0);
        }
        let args = ["update-index", "-z", "--index-info"];
        run(root, snapshot, &index, &args, entries).await?;
        run(root, snapshot, &index, &["write-tree"], Vec::new()).await
    }
    .await;
    let _ = tokio::fs::remove_file(&index).await;
    let tree = String::from_utf8_lossy(&written?).trim().to_owned();
    Ok(snapshot.with_tree(tree))
}

/// Write `files` (path and blob, regular files `checkout-index` just wrote)
/// again where git changed the bytes on the way out.
pub(in crate::diff_sync) async fn write_exact(
    root: &Path,
    target: &TreeSnapshot,
    index: &Path,
    files: &[(Vec<u8>, String)],
) -> Result<(), EngineError> {
    if files.is_empty() {
        return Ok(());
    }
    let paths: Vec<Vec<u8>> = files.iter().map(|(path, _)| path.clone()).collect();
    let ids = hash_files(root, target, index, &paths, false).await?;
    let changed: Vec<&(Vec<u8>, String)> = files
        .iter()
        .zip(ids)
        .filter(|((_, blob), id)| blob != id)
        .map(|(file, _)| file)
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    let paths: Vec<Vec<u8>> = changed.iter().map(|(path, _)| path.clone()).collect();
    let filtered = with_attribute(root, target, index, "filter", &paths).await?;
    for (path, blob) in changed {
        if filtered.contains(path) {
            continue;
        }
        // Truncated in place: the file keeps the mode git gave it.
        let file = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(root.join(path_argument(path)))?;
        let mut cmd = tokio::process::Command::new("git");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.as_std_mut().creation_flags(0x08000000);
        }
        cmd.arg("-C").arg(root).args(["cat-file", "blob", blob]);
        target.apply_to(&mut cmd);
        let status = cmd
            .stdin(std::process::Stdio::null())
            .stdout(file)
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .status()
            .await?;
        if !status.success() {
            return Err(EngineError::Other("git cat-file failed".into()));
        }
    }
    Ok(())
}
