//! Idempotent, crash-safe receipt publication. Receiving never starts an agent.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    pub version: u32,
    pub request_id: String,
    pub checkpoint_sha256: String,
}

fn identity(request_id: &str) -> Result<()> {
    ensure!(
        !request_id.is_empty()
            && request_id.len() <= 64
            && request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "Invalid handoff request ID"
    );
    Ok(())
}

fn received(folder: &Path, request_id: &str, sha256: &str) -> Result<Receipt> {
    ensure!(
        fs::symlink_metadata(folder)?.is_dir(),
        "Invalid handoff receipt folder"
    );
    let file = regular(folder, "receipt.json")?;
    ensure!(
        fs::metadata(&file)?.len() <= 4096,
        "Invalid handoff receipt"
    );
    let receipt: Receipt = serde_json::from_slice(&fs::read(file)?)?;
    ensure!(
        receipt.version == FORMAT
            && receipt.request_id == request_id
            && receipt.checkpoint_sha256 == sha256,
        "Handoff request already belongs to a different checkpoint"
    );
    ensure!(
        fs::symlink_metadata(folder.join("checkout"))?.is_dir(),
        "Handoff checkout is missing"
    );
    Ok(receipt)
}

fn sync_tree(root: &Path) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path())?;
        } else {
            ensure!(
                entry.file_type()?.is_file(),
                "Invalid handoff checkout entry"
            );
            fs::File::open(entry.path())?.sync_all()?;
        }
    }
    #[cfg(unix)]
    fs::File::open(root)?.sync_all()?;
    Ok(())
}

/// Staging folders older than this belong to a receive that crashed or was
/// killed; a live receive finishes well within it.
const ABANDONED_AFTER: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Remove staging folders a crashed receive left behind. Request folders are
/// never `.tmp*` (see [`identity`]), so published checkouts are never touched.
fn sweep_abandoned(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry.file_name().to_string_lossy().starts_with(".tmp")
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age > ABANDONED_AFTER);
        if stale {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Stage a checkpoint on the receiving host and return its durable receipt.
/// `root` is private storage selected by that host, never a path from the sender.
/// Repeating a request returns the same receipt without touching the checkout,
/// even if the agent has subsequently edited it. Reusing its ID with different
/// bytes fails. The caller must bind this receipt to its authenticated cloud
/// account/workspace before admitting a continuation through the command lane.
pub fn receive(root: &Path, request_id: &str, bytes: &[u8], sha256: &str) -> Result<Receipt> {
    identity(request_id)?;
    ensure!(
        bytes.len() <= MAX_BYTES && format!("{:x}", Sha256::digest(bytes)) == sha256,
        "Checkpoint integrity check failed"
    );
    fs::create_dir_all(root)?;
    ensure!(
        fs::symlink_metadata(root)?.is_dir(),
        "Invalid handoff storage folder"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    }
    sweep_abandoned(root);
    let destination = root.join(request_id);
    if fs::symlink_metadata(&destination).is_ok() {
        return received(&destination, request_id, sha256);
    }
    let staging = tempfile::tempdir_in(root)?;
    let manifest = restore(bytes, sha256, &staging.path().join("checkout"))?;
    let receipt = Receipt {
        version: FORMAT,
        request_id: request_id.to_owned(),
        checkpoint_sha256: sha256.to_owned(),
    };
    fs::write(
        staging.path().join("manifest.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    fs::write(
        staging.path().join("receipt.json"),
        serde_json::to_vec(&receipt)?,
    )?;
    sync_tree(staging.path())?;
    match fs::rename(staging.path(), &destination) {
        Ok(()) => {
            #[cfg(unix)]
            fs::File::open(root)?.sync_all()?;
            Ok(receipt)
        }
        // Another connection can have finished this same request while it was
        // being validated. Its receipt must agree; never replace its checkout.
        Err(error) if fs::symlink_metadata(&destination).is_ok() => {
            let _ = error;
            received(&destination, request_id, sha256)
        }
        Err(error) => Err(error.into()),
    }
}

/// Read the portable conversation and the cwd only after a matching receipt.
pub fn checkpoint(root: &Path, receipt: &Receipt) -> Result<(Manifest, PathBuf)> {
    identity(&receipt.request_id)?;
    ensure!(receipt.version == FORMAT, "Unsupported handoff receipt");
    let folder = root.join(&receipt.request_id);
    received(&folder, &receipt.request_id, &receipt.checkpoint_sha256)?;
    let file = regular(&folder, "manifest.json")?;
    ensure!(
        fs::metadata(&file)?.len() <= MAX_BYTES as u64,
        "Invalid checkpoint manifest"
    );
    let manifest: Manifest = serde_json::from_slice(&fs::read(file)?)?;
    ensure!(
        manifest.version == FORMAT,
        "Unsupported checkpoint manifest"
    );
    if !manifest.cwd.is_empty() {
        path(&manifest.cwd)?;
    }
    let checkout = fs::canonicalize(folder.join("checkout"))?;
    let cwd = fs::canonicalize(checkout.join(&manifest.cwd))?;
    ensure!(
        cwd.starts_with(&checkout),
        "Task working directory escaped its checkout"
    );
    ensure!(cwd.is_dir(), "Task working directory is missing");
    Ok((manifest, cwd))
}
