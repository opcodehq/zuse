//! Folders sandboxed commands were allowed to change, kept across restarts.
//!
//! What a command leaves there can steer programs Zuse runs later, outside the
//! sandbox: a repository's Git config can name a program for `git status` to
//! start. Zuse asks here before it runs such a program, see [`super::confined`].
use super::SandboxPolicy;
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

#[derive(Default)]
struct Reachable {
    files: Vec<PathBuf>,
    folders: BTreeSet<PathBuf>,
}
static REACHABLE: Mutex<Reachable> = Mutex::new(Reachable {
    files: Vec::new(),
    folders: BTreeSet::new(),
});
fn reachable() -> MutexGuard<'static, Reachable> {
    REACHABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keep the list in `file`, and add what an earlier run of Zuse put there.
pub fn remember_in(file: PathBuf) {
    let mut reachable = reachable();
    if let Ok(bytes) = std::fs::read(&file) {
        match serde_json::from_slice::<Vec<PathBuf>>(&bytes) {
            // A folder that is gone holds nothing any more.
            Ok(folders) => reachable
                .folders
                .extend(folders.into_iter().filter(|folder| folder.exists())),
            // Unreadable: distrust everything rather than forget something.
            Err(_) => {
                reachable.folders.insert("/".into());
            }
        }
    }
    if !reachable.files.contains(&file) {
        reachable.files.push(file);
    }
}

/// Call before a command starts. A command whose folders cannot be written
/// down must not start.
pub fn note(policy: &SandboxPolicy) -> io::Result<()> {
    let folders = policy.writable();
    let mut reachable = reachable();
    let known = reachable.folders.len();
    for folder in folders {
        if !within(&reachable.folders, &folder) {
            reachable.folders.insert(folder);
        }
    }
    if reachable.folders.len() == known {
        return Ok(());
    }
    // The data folder of an engine that has closed may be gone.
    reachable
        .files
        .retain(|file| file.parent().is_some_and(Path::is_dir));
    let bytes = serde_json::to_vec(&reachable.folders)?;
    for file in &reachable.files {
        // The lock is held, so nobody else in this process writes it.
        let next = file.with_extension("new");
        std::fs::write(&next, &bytes)?;
        std::fs::rename(next, file)?;
    }
    Ok(())
}

fn within(folders: &BTreeSet<PathBuf>, path: &Path) -> bool {
    path.ancestors().any(|path| folders.contains(path))
}

/// Whether any sandboxed command could change files at `path`, which has to be
/// a real path without links.
pub fn contains(path: &Path) -> bool {
    within(&reachable().folders, path)
}
/// Whether there is anything to ask [`contains`] about.
pub fn is_empty() -> bool {
    reachable().folders.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_stays_known_after_a_restart() {
        let home = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(home.path()).unwrap().join("work");
        std::fs::create_dir(&folder).unwrap();
        let file = home.path().join("folders.json");
        remember_in(file.clone());
        note(&SandboxPolicy::workspace_write(folder.clone())).unwrap();
        assert!(contains(&folder.join("a/b")));
        let kept: Vec<PathBuf> = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        // The shared temporary folder can already cover it.
        assert!(kept.iter().any(|kept| folder.starts_with(kept)));
        note(&SandboxPolicy::read_only()).unwrap();
        assert!(!contains(Path::new("/usr/lib")));
    }
}
