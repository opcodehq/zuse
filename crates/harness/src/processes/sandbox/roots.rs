//! Which folders a workspace-write command may change.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// The chat's checkout, the parts of a shared Git folder a linked worktree
/// needs, and the download caches cargo, npm, bun and pip keep in the home
/// folder. Configuration, credentials and installed programs beside those
/// caches stay read-only.
pub fn workspace_roots(cwd: &Path, env: &BTreeMap<String, String>) -> Vec<PathBuf> {
    let mut roots = checkout_roots(cwd);
    let set = |name: &str| {
        env.get(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let home = set("HOME").map(real);
    let below = |path: &str| home.as_ref().map(|home| home.join(path));
    if let Some(cargo) = set("CARGO_HOME").or_else(|| below(".cargo")) {
        roots.extend(cargo_caches(&cargo));
    }
    let bun = set("BUN_INSTALL").or_else(|| below(".bun"));
    let folders = [
        set("TMPDIR"),
        set("CARGO_TARGET_DIR"),
        set("npm_config_cache").or_else(|| below(".npm")),
        set("BUN_INSTALL_CACHE_DIR").or_else(|| bun.map(|bun| bun.join("install/cache"))),
        set("PIP_CACHE_DIR"),
        set("XDG_CACHE_HOME").or_else(|| below(".cache")),
        cfg!(target_os = "macos")
            .then(|| below("Library/Caches"))
            .flatten(),
    ];
    roots.extend(folders.into_iter().flatten().filter(|folder| {
        // A variable pointing at the whole home folder is not a cache.
        let folder = real(folder.to_path_buf());
        folder.is_absolute() && !home.as_ref().is_some_and(|home| home.starts_with(folder))
    }));
    roots
}

/// The checkout, and what Git keeps for it elsewhere.
pub fn checkout_roots(cwd: &Path) -> Vec<PathBuf> {
    let mut roots = vec![cwd.to_owned()];
    roots.extend(worktree_git(cwd));
    roots
}

/// Where a folder really is: a home folder can be reached through a link, and
/// blocked writes are reported by their real path.
pub(crate) fn real(folder: PathBuf) -> PathBuf {
    std::fs::canonicalize(&folder).unwrap_or(folder)
}

/// Cargo's downloads and their locks. The locks sit directly in Cargo's home,
/// next to its configuration and credentials, so they are allowed one by one
/// and have to exist first; Cargo creates the same empty files itself.
fn cargo_caches(cargo: &Path) -> Vec<PathBuf> {
    if !cargo.is_dir() {
        return vec![];
    }
    for folder in ["registry", "git"] {
        let _ = std::fs::create_dir(cargo.join(folder));
    }
    let locks = [".package-cache", ".package-cache-mutate", ".global-cache"];
    for lock in locks {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(cargo.join(lock));
    }
    ["registry", "git"]
        .iter()
        .chain(&locks)
        .map(|name| cargo.join(name))
        .collect()
}

/// A linked worktree keeps its index and HEAD, and every object and branch,
/// in the main checkout's Git folder. Only those parts are opened: the shared
/// hooks and config, which run or steer commands elsewhere, are not.
fn worktree_git(cwd: &Path) -> Vec<PathBuf> {
    let read = |path: PathBuf| {
        std::fs::read_to_string(path)
            .ok()
            .map(|text| text.trim().to_owned())
    };
    let link = cwd.join(".git");
    let resolve = || {
        let pointer = read(link.clone())?;
        let own = std::fs::canonicalize(cwd.join(pointer.strip_prefix("gitdir:")?.trim())).ok()?;
        // The checkout can be edited by the agent. Trust the link only when
        // the Git folder it names points back at this checkout.
        let back = std::fs::canonicalize(own.join(read(own.join("gitdir"))?)).ok()?;
        if back != std::fs::canonicalize(&link).ok()? {
            return None;
        }
        let common = std::fs::canonicalize(own.join(read(own.join("commondir"))?)).ok()?;
        own.starts_with(common.join("worktrees"))
            .then_some((own, common))
    };
    let Some((own, common)) = resolve() else {
        return vec![];
    };
    let mut roots = vec![own];
    roots.extend(
        ["objects", "refs", "logs", "lfs"]
            .iter()
            .filter_map(|part| std::fs::canonicalize(common.join(part)).ok())
            .filter(|part| part.starts_with(&common)),
    );
    roots
}
