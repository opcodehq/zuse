//! Keys people pasted into a message, each in a private file that agents on
//! this computer can read. A chat holds only the file's path.
//!
//! The files are the owner's alone and are deleted after a day. That keeps a
//! key out of chats, sync and logs. It doesn't keep it from other programs that
//! run as the same user.
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::{Duration, SystemTime},
};
use zeroize::Zeroizing;
use zuse_protocol::pasted_keys::{KEPT_HOURS, MAX_VALUE, STORE_FOLDER};
use zuse_providers::credentials::redaction::handed_over;

const KEEP: Duration = Duration::from_secs(KEPT_HOURS * 60 * 60);
const TIDY_EVERY: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, thiserror::Error)]
pub enum PastedKeyError {
    #[error("The key is empty.")]
    Empty,
    #[error("The key is too long.")]
    TooLong,
    #[error("The key couldn't be stored on the computer that runs the chat.")]
    Storage(#[from] std::io::Error),
}

pub struct PastedKeys {
    dir: PathBuf,
}

impl PastedKeys {
    /// The keys under `data_dir`. Expired ones go now and every hour, for as
    /// long as the store is in use.
    pub fn open(data_dir: &Path) -> Arc<Self> {
        let store = Arc::new(Self {
            dir: data_dir.join(STORE_FOLDER),
        });
        store.tidy(SystemTime::now());
        store.hide_kept();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(tidy_hourly(Arc::downgrade(&store)));
        }
        store
    }

    /// Writes `value` to a private file of its own and returns the path. From
    /// then on what an agent prints of it shows as redacted.
    pub fn store(&self, value: Zeroizing<String>) -> Result<PathBuf, PastedKeyError> {
        if value.trim().is_empty() {
            return Err(PastedKeyError::Empty);
        }
        if value.len() > MAX_VALUE {
            return Err(PastedKeyError::TooLong);
        }
        self.create_dir()?;
        hide(&value);
        let path = self.dir.join(uuid::Uuid::new_v4().simple().to_string());
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&path)?.write_all(value.as_bytes())?;
        Ok(path)
    }

    fn create_dir(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    fn tidy(&self, now: SystemTime) {
        for path in self.files() {
            let written = std::fs::metadata(&path).and_then(|file| file.modified());
            let age = written.ok().and_then(|at| now.duration_since(at).ok());
            if age.is_some_and(|age| age >= KEEP)
                && let Err(error) = std::fs::remove_file(&path)
            {
                tracing::warn!(%error, "expired pasted key not deleted");
            }
        }
    }

    /// After a restart, agents can still read the keys that are left.
    fn hide_kept(&self) {
        for path in self.files() {
            if let Ok(value) = std::fs::read_to_string(path) {
                hide(&Zeroizing::new(value));
            }
        }
    }

    fn files(&self) -> impl Iterator<Item = PathBuf> {
        let entries = std::fs::read_dir(&self.dir).into_iter().flatten();
        entries.filter_map(|entry| Some(entry.ok()?.path()))
    }
}

async fn tidy_hourly(store: Weak<PastedKeys>) {
    loop {
        tokio::time::sleep(TIDY_EVERY).await;
        let Some(store) = store.upgrade() else {
            return;
        };
        store.tidy(SystemTime::now());
    }
}

fn hide(value: &str) {
    if handed_over().record(value.trim()).is_err() {
        tracing::warn!("no room to hide another pasted key in chats");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::pasted_keys::{KeyPlace, pasted_key_link, pasted_key_links};

    fn value(text: &str) -> Zeroizing<String> {
        Zeroizing::new(text.to_owned())
    }

    #[test]
    fn a_key_is_stored_whole_in_a_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = PastedKeys::open(dir.path());
        let first = store.store(value("made-up-key-one\n")).unwrap();
        let second = store.store(value("made-up-key-two")).unwrap();
        assert_ne!(first, second);
        assert_eq!(
            std::fs::read_to_string(&first).unwrap(),
            "made-up-key-one\n"
        );
        assert!(handed_over().contains("printed made-up-key-one here"));
        let place = KeyPlace::File(first.to_string_lossy().into_owned());
        let chip = pasted_key_links(&pasted_key_link("API_KEY", &place)).remove(0);
        assert_eq!(chip.place, place, "a chip takes the paths written here");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&first), 0o600);
            assert_eq!(mode(first.parent().unwrap()), 0o700);
        }
    }

    #[test]
    fn a_key_is_deleted_after_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let store = PastedKeys::open(dir.path());
        let path = store.store(value("made-up-key-old")).unwrap();
        store.tidy(SystemTime::now() + KEEP - Duration::from_secs(60));
        assert!(path.exists());
        store.tidy(SystemTime::now() + KEEP);
        assert!(!path.exists());
    }

    #[test]
    fn a_kept_key_stays_hidden_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("pasted-keys")).unwrap();
        std::fs::write(dir.path().join("pasted-keys/a1"), "made-up-key-kept").unwrap();
        assert!(!handed_over().contains("made-up-key-kept"));
        let _store = PastedKeys::open(dir.path());
        assert!(handed_over().contains("made-up-key-kept"));
    }

    #[test]
    fn nothing_and_too_much_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = PastedKeys::open(dir.path());
        assert!(matches!(
            store.store(value(" \n")),
            Err(PastedKeyError::Empty)
        ));
        let long = "x".repeat(MAX_VALUE + 1);
        assert!(matches!(
            store.store(value(&long)),
            Err(PastedKeyError::TooLong)
        ));
        assert!(!dir.path().join("pasted-keys").exists());
    }
}
