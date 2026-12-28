//! The user's branch and pull request settings on this device. The desktop app
//! sends them (`SetGitDefaults`); a cloud computer reads them with its GitHub
//! grant.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use zuse_protocol::pull_request_settings::{GitDefaults, normalize_prefix, with_open_in_zuse};

use crate::EngineError;

pub(crate) struct GitDefaultsStore {
    path: PathBuf,
    defaults: Mutex<GitDefaults>,
    /// The web page of this computer's chat, when pull requests link to it.
    chat_url: Mutex<Option<String>>,
}

impl GitDefaultsStore {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("git-defaults.json");
        let defaults = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<GitDefaults>(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            defaults: Mutex::new(defaults),
            chat_url: Mutex::new(None),
        }
    }

    pub fn get(&self) -> GitDefaults {
        self.defaults
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn set(&self, mut next: GitDefaults) -> Result<GitDefaults, EngineError> {
        next.branch_prefix = normalize_prefix(&next.branch_prefix);
        let mut current = self.defaults.lock().unwrap_or_else(PoisonError::into_inner);
        if *current == next {
            return Ok(next);
        }
        let parent = self.path.parent().expect("defaults have a data directory");
        std::fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temp, &next)
            .map_err(|error| EngineError::Other(error.to_string()))?;
        temp.write_all(b"\n")?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path)
            .map_err(|error| EngineError::Io(error.error))?;
        *current = next.clone();
        Ok(next)
    }

    pub fn set_chat_url(&self, url: Option<String>) {
        *self.chat_url.lock().unwrap_or_else(PoisonError::into_inner) = url;
    }

    /// `body` for a pull request opened from this computer.
    pub fn pull_request_body(&self, body: &str) -> String {
        match &*self.chat_url.lock().unwrap_or_else(PoisonError::into_inner) {
            Some(url) => with_open_in_zuse(body, url),
            None => body.to_owned(),
        }
    }
}

/// The prefix for a new branch: `wanted`, or Zuse's own when a branch already
/// has that name. Git cannot hold both `team` and `team/fix-login`.
pub(crate) fn usable_prefix(wanted: &str, branches: &std::collections::HashSet<String>) -> String {
    let wanted = normalize_prefix(wanted);
    let taken = wanted
        .match_indices('/')
        .map(|(at, _)| &wanted[..at])
        .chain(std::iter::once(wanted.as_str()))
        .any(|part| branches.contains(part));
    if taken {
        zuse_protocol::pull_request_settings::DEFAULT_BRANCH_PREFIX.to_owned()
    } else {
        wanted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::pull_request_settings::PullRequestOpenAs;

    #[test]
    fn defaults_survive_a_restart_and_are_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let store = GitDefaultsStore::open(dir.path());
        assert_eq!(store.get(), GitDefaults::default());
        store
            .set(GitDefaults {
                branch_prefix: " my team/ ".into(),
                open_as: PullRequestOpenAs::Draft,
                ..Default::default()
            })
            .unwrap();
        let again = GitDefaultsStore::open(dir.path()).get();
        assert_eq!(again.branch_prefix, "my-team");
        assert_eq!(again.open_as, PullRequestOpenAs::Draft);
    }

    #[test]
    fn a_prefix_a_branch_already_uses_falls_back_to_zuse() {
        let branches = ["main", "team"].map(str::to_owned).into();
        assert_eq!(usable_prefix("swaraj", &branches), "swaraj");
        assert_eq!(usable_prefix("team", &branches), "zuse");
        assert_eq!(usable_prefix("team/a", &branches), "zuse");
        assert_eq!(usable_prefix("", &branches), "");
    }

    #[test]
    fn only_a_computer_with_a_chat_page_links_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = GitDefaultsStore::open(dir.path());
        assert_eq!(store.pull_request_body("Body"), "Body");
        store.set_chat_url(Some("https://code.zuse.sh/app/?cloud-chat=w".into()));
        assert!(store.pull_request_body("Body").contains("Open in Zuse"));
    }
}
