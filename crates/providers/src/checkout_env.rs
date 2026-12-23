//! Variables every process started in a checkout receives.
//!
//! The engine publishes a worktree's ports, name and paths here, keyed by the
//! worktree's own folder. Terminals and agent launches look their working
//! directory up, so a new launcher needs one call and no extra plumbing.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock};

static CHECKOUTS: RwLock<BTreeMap<PathBuf, HashMap<String, String>>> =
    RwLock::new(BTreeMap::new());

fn resolved(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Publish `variables` for processes started in `checkout` or below it.
pub fn publish(checkout: &Path, variables: HashMap<String, String>) {
    let checkout = resolved(checkout);
    CHECKOUTS
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(checkout, variables);
}

/// Stop publishing for `checkout`. Running processes keep what they have.
pub fn withdraw(checkout: &Path) {
    let resolved = resolved(checkout);
    let mut checkouts = CHECKOUTS.write().unwrap_or_else(PoisonError::into_inner);
    checkouts.remove(&resolved);
    checkouts.remove(checkout);
}

/// The variables for a process started in `directory`: those of the nearest
/// published checkout that contains it, or none.
pub fn for_directory(directory: impl AsRef<Path>) -> HashMap<String, String> {
    if CHECKOUTS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .is_empty()
    {
        return HashMap::new();
    }
    let directory = resolved(directory.as_ref());
    let checkouts = CHECKOUTS.read().unwrap_or_else(PoisonError::into_inner);
    directory
        .ancestors()
        .find_map(|folder| checkouts.get(folder))
        .cloned()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_inside_a_checkout_gets_only_that_checkouts_variables() {
        let root = tempfile::tempdir().unwrap();
        let (one, two) = (root.path().join("one"), root.path().join("two"));
        std::fs::create_dir_all(one.join("src")).unwrap();
        std::fs::create_dir_all(&two).unwrap();
        let named = |name: &str| HashMap::from([("NAME".to_string(), name.to_string())]);
        publish(&one, named("one"));
        publish(&two, named("two"));
        assert_eq!(for_directory(one.join("src")), named("one"));
        assert_eq!(for_directory(&two), named("two"));
        assert!(for_directory(root.path()).is_empty());
        withdraw(&one);
        assert!(for_directory(one.join("src")).is_empty());
        withdraw(&two);
    }
}
