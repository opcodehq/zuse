//! Saved computers: private connection recipes and each computer's last-seen
//! sidebar snapshot, kept apart from UI preferences. The file format is fixed;
//! renaming these types must not change it.
use super::{ChatRef, ComputerConnection, Computers, Recipe};
use gpui::{App, Task};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const FILE: &str = "computer-connections.json";
/// Each computer's open chat as last seen, so it reads offline after a restart.
const TRANSCRIPTS: &str = "computer-transcripts";
pub(crate) const CACHED_ENTRIES: usize = 200;
const MAX_TRANSCRIPT_BYTES: u64 = 4 * 1024 * 1024;
/// A chat is cached once it has been still this long, not on every frame.
pub(crate) const TRANSCRIPT_SETTLE: Duration = Duration::from_secs(2);

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum SavedRecipe {
    Paired {
        link: String,
    },
    Account {
        subject: String,
        environment: String,
        label: String,
        controller: String,
    },
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    pub(crate) device: Option<String>,
    pub(crate) spaces: Vec<zuse_protocol::Space>,
    pub(crate) chats: Vec<zuse_protocol::Chat>,
    pub(crate) selected: Option<String>,
    /// When this was last live, for a computer that was offline when saved.
    /// Absent for one that was connected: it was live until the file was
    /// written (see [`Registry::saved_at`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) seen_at: Option<chrono::DateTime<chrono::Utc>>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SavedComputer {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) recipe: SavedRecipe,
    pub(crate) snapshot: Snapshot,
}
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Saved {
    pub(crate) version: u32,
    /// The other computer in front, for builds that predate [`Self::front`].
    pub(crate) active: Option<String>,
    pub(crate) computers: Vec<SavedComputer>,
    /// The chat in front and its computer. Absent from files older builds
    /// wrote; [`Computers::load`] then reads it from `active`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) front: Option<ChatRef>,
}

impl Saved {
    /// The chat in front: as saved, else the selected chat of the computer
    /// an older build saved in front.
    pub(crate) fn front(&self) -> Option<ChatRef> {
        self.front.clone().or_else(|| {
            let key = self.active.as_ref()?;
            let computer = self
                .computers
                .iter()
                .find(|computer| &computer.key == key)?;
            Some(ChatRef::new(
                key.clone(),
                computer.snapshot.selected.clone()?,
            ))
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedChat {
    pub(crate) chat: String,
    pub(crate) entries: Vec<zuse_doc::SessionMessageEntry>,
}
/// The owner's saved-computer bookkeeping. The tasks are spawned by the root
/// shell, which drives restoring, saving and the account catalog.
#[derive(Default)]
pub(crate) struct Registry {
    pub(crate) loaded: bool,
    /// Saved computers not reconnected yet (their recipe cannot be used yet).
    pub(crate) pending: Vec<SavedComputer>,
    /// The key of the computer that was in front when saved.
    pub(crate) active: Option<String>,
    /// The chat that was in front when saved, with its computer.
    pub(crate) front: Option<ChatRef>,
    /// When the saved file was last written: computers connected then were
    /// live at least until this moment.
    pub(crate) saved_at: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) digest: Option<[u8; 32]>,
    pub(crate) data: Option<Vec<u8>>,
    pub(crate) removing: std::collections::HashMap<String, Task<()>>,
    pub(crate) save: Option<Task<()>>,
    pub(crate) catalog: Option<Task<()>>,
    /// The chat and revision each computer last queued for its cache.
    pub(crate) cached_chats: std::collections::HashMap<String, (String, u64)>,
    pub(crate) chat_saves: std::collections::HashMap<String, Task<()>>,
}

fn read(root: &Path) -> anyhow::Result<Saved> {
    use std::io::Read;
    let path = root.join(FILE);
    let metadata = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Saved::default()),
        value => value?,
    };
    anyhow::ensure!(
        metadata.is_file() && metadata.len() <= MAX_BYTES,
        "Invalid saved computer registry"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        anyhow::ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "Saved computer registry must be private"
        );
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "Saved computer registry is too large"
    );
    let saved: Saved = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(
        saved.version == 1 && saved.computers.len() <= 64,
        "Invalid saved computer registry"
    );
    for computer in &saved.computers {
        anyhow::ensure!(
            computer.key.len() <= 1024 && computer.label.len() <= 1024,
            "Invalid saved computer"
        );
        if let SavedRecipe::Paired { link } = &computer.recipe {
            zuse_remote::PairedTarget::parse_link(link)?;
        }
    }
    Ok(saved)
}
pub(crate) fn write(root: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "Saved computer registry is too large"
    );
    write_private(root, FILE, bytes)
}
fn transcript_name(key: &str) -> String {
    format!("{:x}.json", Sha256::digest(key.as_bytes()))
}
pub(crate) fn read_transcript(root: &Path, key: &str) -> Option<CachedChat> {
    let path = root.join(TRANSCRIPTS).join(transcript_name(key));
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_TRANSCRIPT_BYTES {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
pub(crate) fn write_transcript(root: &Path, key: &str, cached: &CachedChat) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec(cached)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_TRANSCRIPT_BYTES,
        "Cached chat is too large"
    );
    write_private(&root.join(TRANSCRIPTS), &transcript_name(key), &bytes)
}
pub(crate) fn remove_transcript(root: &Path, key: &str) {
    let _ = std::fs::remove_file(root.join(TRANSCRIPTS).join(transcript_name(key)));
}
fn write_private(root: &Path, name: &str, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(root)?;
    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(root.join(name))?;
    Ok(())
}

impl ComputerConnection {
    /// What the sidebar shows for this computer while it is offline.
    pub(crate) fn snapshot(&self, cx: &App) -> Snapshot {
        let state = self.state.read(cx);
        Snapshot {
            device: state.local_device_id.clone(),
            spaces: state.spaces.clone(),
            chats: state.chats.clone(),
            selected: state.selected_chat.clone(),
            seen_at: match super::Freshness::of(state) {
                super::Freshness::Live => None,
                super::Freshness::Cached { as_of } => as_of,
            },
        }
    }
}

impl Computers {
    /// Read the saved computers once. They wait in `pending` until reconnected.
    pub(crate) fn load(&mut self, root: &Path) -> anyhow::Result<()> {
        if self.saved.loaded {
            return Ok(());
        }
        self.saved.loaded = true;
        let saved = read(root)?;
        self.saved.saved_at = std::fs::metadata(root.join(FILE))
            .and_then(|metadata| metadata.modified())
            .ok()
            .map(chrono::DateTime::<chrono::Utc>::from);
        self.saved.front = saved.front();
        self.saved.active = match &self.saved.front {
            Some(front) if front.is_local() => None,
            Some(front) => Some(front.computer.clone()),
            None => saved.active.clone(),
        };
        self.saved.pending = saved.computers;
        Ok(())
    }

    /// The saved file's bytes: every computer not yet reconnected, then each
    /// connected one with its snapshot. A computer that lost its connection keeps
    /// its snapshot; only [`Self::forget`] or an account removal drops it. `None`
    /// when there are too many to save.
    pub(crate) fn encode(&self, cx: &App) -> Option<Vec<u8>> {
        let local_engine = self.local_engine(cx);
        let mut computers = self.saved.pending.clone();
        for remote in &self.remote {
            if remote.removed {
                continue;
            }
            let snapshot = remote.snapshot(cx);
            // New invalid invitations never become a launch target.
            if snapshot.device.is_none() {
                continue;
            }
            let recipe = match &remote.recipe {
                Recipe::Paired(target) => match target.export_link() {
                    Ok(link) => SavedRecipe::Paired { link },
                    Err(_) => continue,
                },
                Recipe::Account(target) => {
                    let controller =
                        if local_engine
                            .as_ref()
                            .is_some_and(|engine| engine.same_connection(&target.controller))
                        {
                            super::LOCAL.into()
                        } else {
                            match self.remote.iter().find(|other| {
                                other.state.read(cx).engine().is_some_and(|engine| {
                                    engine.same_connection(&target.controller)
                                })
                            }) {
                                Some(other) => other.key.clone(),
                                None => continue,
                            }
                        };
                    SavedRecipe::Account {
                        subject: target.subject.clone(),
                        environment: target.environment.clone(),
                        label: target.label.clone(),
                        controller,
                    }
                }
                Recipe::Local | Recipe::Unsaved => continue,
            };
            computers.push(SavedComputer {
                key: remote.key.clone(),
                label: remote.label.clone(),
                recipe,
                snapshot,
            });
        }
        if computers.len() > 64 {
            return None;
        }
        serde_json::to_vec(&Saved {
            version: 1,
            active: self.focused().map(|remote| remote.key.clone()),
            computers,
            front: self.front(cx),
        })
        .ok()
    }

    /// What a saved computer shows until it reconnects: its snapshot, as of
    /// when it was last live.
    pub(crate) fn cached_as_of(
        &self,
        snapshot: &Snapshot,
    ) -> Option<chrono::DateTime<chrono::Utc>> {
        snapshot.seen_at.or(self.saved.saved_at)
    }

    /// Explicitly remove the other computer with this key: its connection, its
    /// saved snapshot and its cached chat all go.
    pub(crate) fn forget(&mut self, key: &str, root: &Path) {
        self.retain(|remote| remote.key != key);
        self.saved.cached_chats.remove(key);
        self.saved.chat_saves.remove(key);
        remove_transcript(root, key);
        self.saved.pending.retain(|computer| computer.key != key);
    }

    /// Drop saved, not yet reconnected computers of this account environment.
    pub(crate) fn forget_pending_account(&mut self, environment: &str, subject: &str) {
        self.saved.pending.retain(|computer| !matches!(&computer.recipe, SavedRecipe::Account { environment: id, subject: account, .. } if id == environment && account == subject));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_saved_format_is_unchanged() {
        let saved = r#"{"version":1,"active":"account:s:e","computers":[{"key":"account:s:e","label":"Desk","recipe":{"kind":"account","subject":"s","environment":"e","label":"Desk","controller":"local"},"snapshot":{"device":"d","spaces":[],"chats":[],"selected":null}}]}"#;
        let parsed: Saved = serde_json::from_str(saved).unwrap();
        assert_eq!(serde_json::to_string(&parsed).unwrap(), saved);
    }

    /// Files written before chats carried a computer id still say which chat
    /// was in front; new files keep `active` for builds that cannot read
    /// `front`.
    #[test]
    fn the_chat_in_front_reads_from_files_without_a_computer_id() {
        let old = r#"{"version":1,"active":"account:s:e","computers":[{"key":"account:s:e","label":"Desk","recipe":{"kind":"account","subject":"s","environment":"e","label":"Desk","controller":"local"},"snapshot":{"device":"d","spaces":[],"chats":[],"selected":"chat-1"}}]}"#;
        let parsed: Saved = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.front, None);
        assert_eq!(
            parsed.front(),
            Some(ChatRef::new("account:s:e", "chat-1")),
            "the computer saved in front, at the chat it had selected"
        );
        let none = r#"{"version":1,"active":null,"computers":[]}"#;
        assert_eq!(serde_json::from_str::<Saved>(none).unwrap().front(), None);

        let mut saved: Saved = serde_json::from_str(old).unwrap();
        saved.front = Some(ChatRef::local("here"));
        let written = serde_json::to_string(&saved).unwrap();
        assert!(written.contains(r#""front":"here""#), "{written}");
        let reread: Saved = serde_json::from_str(&written).unwrap();
        assert_eq!(reread.front(), Some(ChatRef::local("here")));
        assert_eq!(reread.active.as_deref(), Some("account:s:e"));
    }

    #[test]
    fn private_registry_round_trips_and_rejects_corrupt_or_shared_files() {
        let root = tempfile::tempdir().unwrap();
        let authority = zuse_remote::authority::Authority::open(root.path()).unwrap();
        let (_, invitation) = authority.create("Saved computer").unwrap();
        let target = zuse_remote::PairedTarget::new("http://127.0.0.1:1234", invitation).unwrap();
        let saved = Saved {
            version: 1,
            front: None,
            active: Some("paired".into()),
            computers: vec![SavedComputer {
                key: "paired".into(),
                label: "MacBook".into(),
                recipe: SavedRecipe::Paired {
                    link: target.export_link().unwrap(),
                },
                snapshot: Snapshot::default(),
            }],
        };
        write(root.path(), &serde_json::to_vec(&saved).unwrap()).unwrap();
        let restored = read(root.path()).unwrap();
        assert_eq!(restored.computers[0].label, "MacBook");
        assert_eq!(restored.active.as_deref(), Some("paired"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = root.path().join(FILE);
            assert_eq!(
                std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o600
            );
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(read(root.path()).is_err());
        }
        std::fs::write(root.path().join(FILE), "invalid").unwrap();
        assert!(read(root.path()).is_err());
    }
}
