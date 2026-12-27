//! Which chat an archive belongs to.
//!
//! Archives were found by folder alone, and a folder name was used again once
//! its chat was archived: the next chat archived there replaced the record,
//! and restoring the first one would have brought back the other's files.
//! Every archive now has its own record naming its chats. `record.json` stays
//! the folder's newest archive, as older versions of Zuse expect.
use super::*;
use std::collections::{HashMap, HashSet};
use zuse_protocol::Chat;

const OWN_RECORD: &str = "archive.json";

impl Archives {
    fn own_record_path(&self, record: &CheckoutArchive) -> PathBuf {
        self.root
            .join(key(&record.checkout))
            .join(&record.generation)
            .join(OWN_RECORD)
    }
    fn read_own(&self, checkout: &Path, generation: &str) -> Option<CheckoutArchive> {
        let path = self
            .root
            .join(key(checkout))
            .join(generation)
            .join(OWN_RECORD);
        serde_json::from_slice::<CheckoutArchive>(&std::fs::read(path).ok()?)
            .ok()
            .filter(|record| record.generation == generation && record.valid_for(checkout))
    }
    fn generations(&self, checkout: &Path) -> Result<Vec<String>, EngineError> {
        let entries = match std::fs::read_dir(self.root.join(key(checkout))) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(err) => return Err(err.into()),
        };
        let mut found = Vec::new();
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir()
                && let Ok(name) = entry.file_name().into_string()
            {
                found.push(name);
            }
        }
        Ok(found)
    }
    /// Every archive with a record, for one checkout, oldest first. The folder's
    /// newest one takes its state from `record.json`, which older versions also write.
    pub(super) fn archives_of(
        &self,
        current: &CheckoutArchive,
    ) -> Result<Vec<CheckoutArchive>, EngineError> {
        let mut found = Vec::new();
        for generation in self.generations(&current.checkout)? {
            if generation != current.generation
                && let Some(record) = self.read_own(&current.checkout, &generation)
            {
                found.push(record);
            }
        }
        found.sort_by_key(|record| record.archived_at);
        let mut current = current.clone();
        self.fill_owners(&mut current);
        found.push(current);
        Ok(found)
    }
    fn fill_owners(&self, record: &mut CheckoutArchive) {
        if let Some(own) = self.read_own(&record.checkout, &record.generation) {
            if record.chats.is_empty() {
                record.chats = own.chats;
            }
            record.archived_at = record.archived_at.or(own.archived_at);
        }
    }
    /// The archive holding this chat's files. `None` when there is none, or
    /// when the folder's archive cannot be shown to be this chat's: another
    /// chat's files are never an answer.
    pub(crate) fn record_for(
        &self,
        checkout: &Path,
        chat: &Chat,
    ) -> Result<Option<CheckoutArchive>, EngineError> {
        let Some(current) = self.record(checkout)? else {
            return Ok(None);
        };
        let archives = self.archives_of(&current)?;
        let own = archives
            .iter()
            .filter(|record| record.chats.contains(&chat.id))
            .max_by_key(|record| (record.archived_at, record.generation == current.generation));
        if own.is_some() {
            return Ok(own.cloned());
        }
        let Some(newest) = archives.last().filter(|record| record.chats.is_empty()) else {
            return Ok(None);
        };
        // Made before archives named their chats.
        let same_branch = chat.branch.is_some() && chat.branch == newest.branch;
        let only_one = self.generations(&current.checkout)?.len() <= 1;
        Ok((same_branch || only_one).then(|| newest.clone()))
    }
    /// Whether an archived chat still has its files filed under this folder.
    pub(crate) fn holds(&self, checkout: &Path) -> bool {
        self.root.join(key(&canonical(checkout))).exists()
    }
    /// Chats among `ids` that already have files in another archive here:
    /// they only share the folder's name with the one being archived now.
    pub(crate) fn elsewhere(
        &self,
        checkout: &Path,
        ids: &[String],
    ) -> Result<HashSet<String>, EngineError> {
        let Some(current) = self.record(checkout)? else {
            return Ok(HashSet::new());
        };
        Ok(self
            .archives_of(&current)?
            .into_iter()
            .filter(|record| record.phase == Phase::Removed)
            .flat_map(|record| record.chats)
            .filter(|id| ids.contains(id))
            .collect())
    }
    /// Write a record. A new archive becomes the folder's newest, after the
    /// one it replaces has a record of its own.
    pub(super) fn save_now(&self, record: &CheckoutArchive) -> Result<(), EngineError> {
        let mut record = record.clone();
        self.fill_owners(&mut record);
        let newest = self.record_path(&record.checkout);
        let current = match std::fs::read(&newest) {
            Ok(bytes) => Some(
                serde_json::from_slice::<CheckoutArchive>(&bytes)
                    .map_err(|_| error("Archive metadata is damaged. It was left untouched."))?,
            ),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
        };
        if let Some(mut current) = current
            .as_ref()
            .filter(|current| current.generation != record.generation)
            .filter(|_| record.phase == Phase::Prepared)
            .cloned()
        {
            self.fill_owners(&mut current);
            durable_json(&self.own_record_path(&current), &current)?;
        }
        durable_json(&self.own_record_path(&record), &record)?;
        if record.phase == Phase::Prepared
            || current.is_none_or(|current| current.generation == record.generation)
        {
            durable_json(&newest, &record)?;
        }
        Ok(())
    }
    /// Forget the archives only these chats own, keeping the rest of the folder's.
    pub(crate) async fn discard_owned(
        &self,
        checkout: &Path,
        chats: &HashSet<String>,
    ) -> Result<(), EngineError> {
        let Some(current) = self.record(checkout)? else {
            return Ok(());
        };
        let (gone, mut kept): (Vec<_>, Vec<_>) =
            self.archives_of(&current)?.into_iter().partition(|record| {
                !record.chats.is_empty() && record.chats.iter().all(|id| chats.contains(id))
            });
        // One shared with chats that stay goes when the last of them does.
        for record in &mut kept {
            let shared = record.chats.len();
            record.chats.retain(|id| !chats.contains(id));
            if record.chats.len() != shared {
                self.save_now(record)?;
            }
        }
        if gone.is_empty() {
            return Ok(());
        }
        // The folder's record must never name an archive that is gone. With
        // nothing left to name, the others here have no record either: stay.
        if gone
            .iter()
            .any(|record| record.generation == current.generation)
        {
            // One that no chat or branch is known for is not named either:
            // the folder's record is taken as an answer.
            kept.retain(|record| !record.chats.is_empty() || record.branch.is_some());
            kept.sort_by_key(|record| record.archived_at);
            let Some(newest) = kept.last() else {
                return Ok(());
            };
            durable_json(&self.record_path(&current.checkout), newest)?;
        }
        self.delete_archives(gone).await?;
        self.notify_change();
        Ok(())
    }
    /// The same chats were archived here before and restored since. Their
    /// files went back to the checkout this newer archive was made from.
    pub(super) async fn discard_superseded(
        &self,
        record: &CheckoutArchive,
    ) -> Result<(), EngineError> {
        let gone = self
            .archives_of(record)?
            .into_iter()
            .filter(|old| {
                old.generation != record.generation
                    && old.phase == Phase::Restored
                    && !old.chats.is_empty()
                    && old.chats.iter().all(|id| record.chats.contains(id))
            })
            .collect();
        self.delete_archives(gone).await
    }
    async fn delete_archives(&self, gone: Vec<CheckoutArchive>) -> Result<(), EngineError> {
        for record in gone {
            if !record
                .reference
                .starts_with(&reference_prefix(&record.checkout))
            {
                return Err(error("Unexpected archive checkpoint reference."));
            }
            text(&record.repo, &["update-ref", "-d", &record.reference]).await?;
            let folder = self
                .root
                .join(key(&record.checkout))
                .join(&record.generation);
            tokio::task::spawn_blocking(move || std::fs::remove_dir_all(folder))
                .await
                .map_err(|err| error(err.to_string()))??;
        }
        Ok(())
    }
    /// Give archives made before records named their chats back to them.
    /// Only sure matches count; everything else stays on disk, unclaimed.
    /// `exclusive` keeps an archive or restore from changing a record meanwhile.
    pub(crate) async fn reconnect<Guard, Wait>(
        &self,
        chats: &[Chat],
        exclusive: &impl Fn() -> Wait,
    ) -> Result<usize, EngineError>
    where
        Guard: Send + 'static,
        Wait: Future<Output = Guard>,
    {
        let mut folders: HashMap<PathBuf, (CheckoutArchive, Vec<&Chat>)> = HashMap::new();
        for chat in chats.iter().filter(|chat| chat.archived) {
            let Some(cwd) = chat.cwd.as_deref().map(Path::new) else {
                continue;
            };
            // One damaged record must not keep the others from their chats.
            if let Ok(Some(record)) = self.record(cwd) {
                folders
                    .entry(record.checkout.clone())
                    .or_insert_with(|| (record, vec![]))
                    .1
                    .push(chat);
            }
        }
        let mut claimed = 0;
        for (current, chats) in folders.into_values() {
            match self.reconnect_folder(&current, &chats, exclusive).await {
                Ok(found) => claimed += found,
                Err(err) => tracing::debug!(
                    checkout = %current.checkout.display(), error = %err,
                    "archives: older archives not matched"
                ),
            }
        }
        if claimed > 0 {
            self.notify_change();
        }
        Ok(claimed)
    }
    /// Write down archives that have no record or no date, so they can be
    /// listed, and cleared by age. This claims nothing for a chat.
    pub(crate) async fn record_unclaimed<Guard, Wait>(
        &self,
        exclusive: &impl Fn() -> Wait,
    ) -> Result<(), EngineError>
    where
        Guard: Send + 'static,
        Wait: Future<Output = Guard>,
    {
        let archives = self.clone();
        let folders = tokio::task::spawn_blocking(move || archives.folder_records())
            .await
            .map_err(|err| error(err.to_string()))??;
        for current in folders {
            let known = self.archives_of(&current)?;
            let dated = known
                .iter()
                .filter(|record| record.archived_at.is_some())
                .map(|record| record.generation.clone())
                .collect::<HashSet<_>>();
            if !current.repo.is_dir() || dated.len() >= self.generations(&current.checkout)?.len() {
                continue;
            }
            let Ok(timeline) = self.timeline(&current, &known).await else {
                continue;
            };
            for record in timeline {
                if record.archived_at.is_some() && !dated.contains(&record.generation) {
                    self.update_own(record, exclusive, |record, found| {
                        record.archived_at = record.archived_at.or(found.archived_at);
                    })
                    .await?;
                }
            }
        }
        Ok(())
    }
    async fn reconnect_folder<Guard, Wait>(
        &self,
        current: &CheckoutArchive,
        chats: &[&Chat],
        exclusive: &impl Fn() -> Wait,
    ) -> Result<usize, EngineError>
    where
        Guard: Send + 'static,
        Wait: Future<Output = Guard>,
    {
        let known = self.archives_of(current)?;
        let owned: HashSet<&str> = known
            .iter()
            .flat_map(|record| record.chats.iter().map(String::as_str))
            .collect();
        let open: Vec<&&Chat> = chats
            .iter()
            .filter(|chat| chat.branch.is_some() && !owned.contains(chat.id.as_str()))
            .collect();
        if open.is_empty() || !current.repo.is_dir() {
            return Ok(0);
        }
        let timeline = self.timeline(current, &known).await?;
        let mut found: HashMap<String, (CheckoutArchive, Vec<String>)> = HashMap::new();
        for chat in open {
            let branch = chat.branch.as_deref().unwrap_or_default();
            let record = if current.branch.as_deref() == Some(branch) {
                let current = known.last().filter(|record| record.chats.is_empty());
                current.cloned()
            } else {
                let tip = format!("refs/heads/{branch}^{{commit}}");
                let Ok(tip) = text(
                    &current.repo,
                    &["rev-parse", "--verify", "--quiet", "--end-of-options", &tip],
                )
                .await
                else {
                    continue;
                };
                // Chats without commits share their starting commit, so the
                // archive must also be the first one made after the chat.
                let after = chat.last_message_at.unwrap_or(chat.created_at);
                timeline
                    .iter()
                    .filter(|record| record.archived_at >= Some(second(after)))
                    .min_by_key(|record| record.archived_at)
                    .filter(|record| record.head == tip && record.generation != current.generation)
                    .map(|record| CheckoutArchive {
                        branch: Some(branch.to_owned()),
                        ..record.clone()
                    })
            };
            if let Some(record) = record {
                found
                    .entry(record.generation.clone())
                    .or_insert_with(|| (record, vec![]))
                    .1
                    .push(chat.id.clone());
            }
        }
        let mut claimed = 0;
        for (record, ids) in found.into_values() {
            let count = ids.len();
            let written = self
                .update_own(record, exclusive, move |record, found| {
                    record.chats.extend(ids);
                    record.branch = record.branch.take().or(found.branch);
                })
                .await?;
            claimed += if written { count } else { 0 };
        }
        Ok(claimed)
    }
    /// Change an archive's own record as it is now, not as it was when `found`
    /// was read: it may have been restored since. False when it is gone.
    async fn update_own<Guard, Wait>(
        &self,
        found: CheckoutArchive,
        exclusive: &impl Fn() -> Wait,
        change: impl FnOnce(&mut CheckoutArchive, CheckoutArchive) + Send + 'static,
    ) -> Result<bool, EngineError>
    where
        Guard: Send + 'static,
        Wait: Future<Output = Guard>,
    {
        let guard = exclusive().await;
        let archives = self.clone();
        tokio::task::spawn_blocking(move || {
            // Held until the write is done, also when the caller goes away.
            let _guard = guard;
            let folder = archives.root.join(key(&found.checkout));
            let Some(current) = archives.record(&found.checkout)? else {
                return Ok(false);
            };
            if !folder.join(&found.generation).is_dir() {
                return Ok(false);
            }
            let mut record = archives
                .archives_of(&current)?
                .into_iter()
                .find(|record| record.generation == found.generation)
                .unwrap_or_else(|| found.clone());
            change(&mut record, found);
            durable_json(&archives.own_record_path(&record), &record)?;
            Ok(true)
        })
        .await
        .map_err(|err| error(err.to_string()))?
    }
    /// Every archive made here, with its time. One whose record was replaced
    /// is read back from its checkpoint.
    async fn timeline(
        &self,
        current: &CheckoutArchive,
        known: &[CheckoutArchive],
    ) -> Result<Vec<CheckoutArchive>, EngineError> {
        let prefix = reference_prefix(&current.checkout);
        let listed = text(
            &current.repo,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname) %(parent) %(committerdate:unix)",
                &prefix,
            ],
        )
        .await?;
        let mut found = Vec::new();
        for line in listed.lines() {
            let fields: Vec<&str> = line.split(' ').collect();
            let [reference, checkpoint, head, at] = fields[..] else {
                continue;
            };
            let Some(generation) = reference.strip_prefix(&prefix) else {
                continue;
            };
            let at = at
                .parse()
                .ok()
                .and_then(|at| chrono::DateTime::from_timestamp(at, 0));
            if let Some(record) = known.iter().find(|r| r.generation == generation) {
                found.push(CheckoutArchive {
                    archived_at: record.archived_at.or(at),
                    ..record.clone()
                });
                continue;
            }
            let folder = self.root.join(key(&current.checkout)).join(generation);
            if !safe_relative(Path::new(generation)) || !folder.is_dir() {
                continue;
            }
            let changed = git(
                &current.repo,
                &["diff", "--name-only", "-z", head, checkpoint].map(OsStr::new),
                None,
            )
            .await?;
            let mut retained = Vec::new();
            match std::fs::read_dir(folder.join("retained")) {
                Ok(entries) => {
                    for entry in entries {
                        retained.push(PathBuf::from(entry?.file_name()));
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
            retained.sort();
            found.push(CheckoutArchive {
                head: head.into(),
                branch: None,
                checkpoint: checkpoint.into(),
                reference: reference.into(),
                phase: Phase::Removed,
                changed_paths: paths(&changed)?
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect(),
                generation: generation.into(),
                retained,
                chats: vec![],
                archived_at: at,
                ..current.clone()
            });
        }
        Ok(found)
    }
}
/// Git keeps whole seconds.
fn second(at: chrono::DateTime<chrono::Utc>) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp(at.timestamp(), 0).unwrap_or(at)
}
