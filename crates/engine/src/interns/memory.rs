//! Drive owns revisions. The private search index is disposable and never grants authority.
use super::*;
use serde_json::{Value, json};

/// Cache just the most recently searched Intern. Reconcile against the live
/// listing on every query, including after a Drive cutover or file deletion.
pub(super) struct Index {
    owner: String,
    remote: bool,
    db: Connection,
    files: std::collections::BTreeMap<String, RemoteFile>,
}

impl Interns {
    /// A decision record's path, text and the version it replaces. Reads
    /// only: callers write it where the Intern's files live.
    pub(super) fn decision_record(
        tx: &rusqlite::Connection,
        intern: &Intern,
        command: &InternCommand,
        actor: Option<&str>,
    ) -> Result<(String, String, u32)> {
        let InternAction::RecordDecision {
            key,
            scope,
            decision,
            rationale,
            request_id,
            expected_version,
        } = &command.action
        else {
            unreachable!()
        };
        valid_id(key)?;
        ensure!(
            [scope, decision, rationale]
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 8192),
            "Include the scope, decision and rationale (up to 8192 bytes each)"
        );
        let source = if let Some(id) = request_id {
            let message: String = tx.query_row(
                "SELECT summary FROM intern_events WHERE intern=?1 AND id=?2 AND kind='ownerRequest'",
                params![intern.id, id],
                |r| r.get(0),
            ).context("Unknown owner request on this Intern")?;
            format!("Owner message {id}\n\n> {}", message.replace('\n', "\n> "))
        } else {
            "No owner message cited.".into()
        };
        let path = format!("decisions/{key}.md");
        let prior = if *expected_version > 0 {
            format!("\nSupersedes version {expected_version}.\n")
        } else {
            String::new()
        };
        let body = format!(
            "# {decision}\n\nScope: {scope}\n\n## Why\n\n{rationale}\n\n## Source\n\n{source}\n\nRecorded by {} in command {}. This record conveys no permissions.\n{prior}",
            actor.unwrap_or("owner"),
            command.command_id
        );
        Ok((path, body, *expected_version))
    }

    /// Records a decision in the local store. On the Drive it was written
    /// before the transaction (see `Interns::drive_effects`).
    pub(super) fn record_decision(
        &self,
        tx: &rusqlite::Transaction<'_>,
        intern: &Intern,
        command: &InternCommand,
        actor: Option<&str>,
    ) -> Result<()> {
        let (path, body, expected_version) = Self::decision_record(tx, intern, command, actor)?;
        if self.remote_files().is_none() {
            write_file(tx, &intern.id, &path, &body, expected_version)?;
        }
        Ok(())
    }

    /// Restrict the corpus to live memory documents. Never search another Intern,
    /// credentials, deleted versions, or old revisions by default.
    pub(crate) fn search_memory(&self, id: &str, query: &str) -> Result<Vec<Value>> {
        let terms = words(query)
            .take(12)
            .map(quoted)
            .collect::<Vec<_>>()
            .join(" OR ");
        ensure!(!terms.is_empty(), "Enter a memory search term");
        self.with_notes(id, |db| {
            let mut stmt = db.prepare(
                "SELECT path,version,snippet(docs,1,'','','…',48) FROM docs
                 WHERE docs MATCH ?1 ORDER BY rank,path LIMIT 8",
            )?;
            Ok(stmt
                .query_map([terms], |row| hit(row, 900))?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Saved notes that share enough words with an owner message to be worth
    /// showing beside it. Files every turn already carries are left out.
    pub(super) fn recall(&self, id: &str, message: &str) -> Result<Vec<Value>> {
        let mut terms: Vec<String> = Vec::new();
        for word in words(capture::own_words(message)) {
            let word = word.to_lowercase();
            if word.chars().count() > 2 && !COMMON.contains(&&*word) && !terms.contains(&word) {
                terms.push(word);
            }
        }
        terms.truncate(24);
        if terms.is_empty() {
            return Ok(vec![]);
        }
        // One shared word is chance, unless the message has only one.
        let needed = terms.len().min(2);
        self.ready_notes(id, |db| {
            let mut shared = std::collections::BTreeMap::<String, usize>::new();
            let mut stmt = db.prepare("SELECT path FROM docs WHERE docs MATCH ?1")?;
            for term in &terms {
                for path in stmt.query_map([quoted(term)], |row| row.get(0))? {
                    *shared.entry(path?).or_default() += 1;
                }
            }
            let mut found: Vec<_> = shared
                .into_iter()
                .filter(|(path, count)| *count >= needed && path.contains('/'))
                .collect();
            found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let query = terms
                .iter()
                .map(|t| quoted(t))
                .collect::<Vec<_>>()
                .join(" OR ");
            let mut stmt = db.prepare(
                "SELECT path,version,snippet(docs,1,'','','…',48) FROM docs
                 WHERE docs MATCH ?1 AND path=?2",
            )?;
            found
                .into_iter()
                .take(RECALLED)
                .map(|(path, _)| Ok(stmt.query_row(params![query, path], |row| hit(row, 600))?))
                .collect()
        })
    }

    /// [`Self::with_notes`] for a turn about to start. Notes on a Drive are
    /// read as last indexed and refreshed behind the turn, never ahead of it.
    fn ready_notes<T: Default>(
        &self,
        id: &str,
        read: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<T> {
        if self.remote_files().is_none() {
            return self.with_notes(id, read);
        }
        let found = match self.inner.memory_index.try_lock() {
            Ok(cache) => match cache.as_ref().filter(|i| i.owner == id && i.remote) {
                Some(index) => read(&index.db)?,
                None => T::default(),
            },
            // Already being refreshed.
            Err(_) => return Ok(T::default()),
        };
        let (interns, id) = (self.clone(), id.to_owned());
        std::thread::spawn(move || {
            if let Err(error) = interns.with_notes(&id, |_| Ok(())) {
                tracing::debug!(%error, "Intern notes index not refreshed");
            }
        });
        Ok(found)
    }

    /// Runs `read` over this Intern's notes, indexing what changed since.
    /// Drive reads happen with no lock held: the index is snapshotted under
    /// a short lock, changed notes are fetched, then applied under it again.
    fn with_notes<T>(&self, id: &str, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let include = |path: &str| {
            matches!(path, "MEMORY.md" | "USER.md" | "SOUL.md" | "NOTES.md")
                || (path.ends_with(".md")
                    && ["decisions/", "knowledge/", "memory/", "skills/", "shared/"]
                        .iter()
                        .any(|s| path.starts_with(s)))
        };
        let remote = self.remote_files();
        let lock_index = || {
            let mut cache = self
                .inner
                .memory_index
                .lock()
                .map_err(|_| anyhow::anyhow!("Memory search unavailable"))?;
            if cache
                .as_ref()
                .is_none_or(|i| i.owner != id || i.remote != remote.is_some())
            {
                let db = Connection::open_in_memory()?;
                db.execute_batch("CREATE VIRTUAL TABLE docs USING fts5(path, body, version UNINDEXED, tokenize='porter unicode61')")?;
                *cache = Some(Index {
                    owner: id.into(),
                    remote: remote.is_some(),
                    db,
                    files: Default::default(),
                });
            }
            anyhow::Ok(cache)
        };
        let known = lock_index()?
            .as_ref()
            .expect("initialized above")
            .files
            .clone();
        let (live, bodies) = match &remote {
            Some(drive) => {
                let live: std::collections::BTreeMap<_, _> = drive
                    .list(id)?
                    .files
                    .into_iter()
                    .filter(|f| include(&f.path))
                    .map(|f| (f.path.clone(), f))
                    .collect();
                let mut bodies = std::collections::BTreeMap::new();
                for (path, f) in &live {
                    if known.get(path) == Some(f) {
                        continue;
                    }
                    let doc = drive.read(id, path, None)?;
                    ensure!(
                        doc.item_id == f.item_id && doc.version == f.version,
                        "Drive changed during search. Search again."
                    );
                    bodies.insert(path.clone(), doc.content);
                }
                (live, bodies)
            }
            None => {
                let db = self
                    .inner
                    .db
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
                let live: std::collections::BTreeMap<_, _> = files::live(&db, id)?
                    .into_iter()
                    .filter(|(path, _)| include(path))
                    .map(|(path, version)| {
                        let file = RemoteFile {
                            path: path.clone(),
                            version,
                            item_id: None,
                        };
                        (path, file)
                    })
                    .collect();
                let mut bodies = std::collections::BTreeMap::new();
                for (path, f) in &live {
                    if known.get(path) == Some(f) {
                        continue;
                    }
                    let body: String = db.query_row(
                        "SELECT content FROM intern_files WHERE intern=?1 AND path=?2 AND version=?3",
                        params![id, path, f.version],
                        |r| r.get(0),
                    )?;
                    bodies.insert(path.clone(), body);
                }
                (live, bodies)
            }
        };
        let mut cache = lock_index()?;
        let index = cache.as_mut().expect("initialized above");
        let tx = index.db.transaction()?;
        let mut indexed = std::collections::BTreeMap::new();
        for (path, previous) in &index.files {
            if live.get(path) == Some(previous) {
                indexed.insert(path.clone(), previous.clone());
            } else {
                tx.execute("DELETE FROM docs WHERE path=?", [path])?;
            }
        }
        for (path, f) in &live {
            if indexed.contains_key(path) {
                continue;
            }
            // Another refresh changed the index meanwhile; the next one
            // picks this note up.
            let Some(body) = bodies.get(path) else {
                continue;
            };
            tx.execute(
                "INSERT INTO docs VALUES(?,?,?)",
                params![path, body, f.version],
            )?;
            indexed.insert(path.clone(), f.clone());
        }
        tx.commit()?;
        index.files = indexed;
        read(&index.db)
    }
}

/// Most notes one message brings along.
const RECALLED: usize = 3;

/// Words that say nothing about what a message is about.
const COMMON: &[&str] = &[
    "about", "after", "again", "all", "also", "and", "any", "are", "around", "back", "because",
    "been", "before", "but", "can", "check", "could", "did", "does", "doing", "done", "don", "for",
    "from", "get", "give", "going", "good", "had", "has", "have", "hello", "help", "here", "hey",
    "how", "into", "its", "just", "know", "let", "like", "look", "make", "man", "more", "need",
    "new", "nice", "not", "now", "off", "okay", "one", "only", "our", "out", "over", "please",
    "really", "same", "see", "should", "show", "some", "still", "sure", "take", "tell", "than",
    "thanks", "that", "the", "their", "them", "then", "there", "they", "thing", "things", "think",
    "this", "time", "too", "try", "use", "using", "very", "want", "was", "way", "well", "were",
    "what", "when", "where", "which", "who", "why", "will", "with", "work", "would", "yeah", "yes",
    "you", "your",
];

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
}

fn quoted(word: &str) -> String {
    format!("\"{}\"", word.chars().take(80).collect::<String>())
}

fn hit(row: &rusqlite::Row<'_>, max: usize) -> rusqlite::Result<Value> {
    Ok(json!({
        "path": row.get::<_, String>(0)?,
        "version": row.get::<_, u32>(1)?,
        "excerpt": row.get::<_, String>(2)?.chars().take(max).collect::<String>()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interns::tests::{command, create};
    #[test]
    fn decision_reversal_is_scoped_searchable_and_preserves_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let s = Interns::open(dir.path(), "local").unwrap();
        create(&s, "seo");
        create(&s, "engineering");
        let chat = s.get("seo").unwrap().coordinator_chat_id;
        s.capture_request(&chat, "a", "For this test use signups")
            .unwrap();
        let request = s
            .events("seo")
            .unwrap()
            .into_iter()
            .find(|e| e.kind == "ownerRequest")
            .unwrap()
            .id;
        let save = |z: &str, key: &str, value: &str, v: u32| {
            s.command_as(
                command(
                    z,
                    key,
                    InternAction::RecordDecision {
                        key: "metric".into(),
                        scope: "experiment".into(),
                        decision: value.into(),
                        rationale: "conversion quality".into(),
                        expected_version: v,
                        request_id: Some(request.clone()),
                    },
                ),
                Some(&chat),
                true,
            )
        };
        assert!(save("engineering", "foreign", "inferred", 0).is_err());
        save("seo", "first", "subscriptions", 0).unwrap();
        assert_eq!(s.search_memory("seo", "subscriptions").unwrap().len(), 1);
        save("seo", "second", "signups", 1).unwrap();
        assert!(save("seo", "stale", "subscriptions", 1).is_err());
        assert!(s.search_memory("seo", "subscriptions").unwrap().is_empty());
        drop(s);
        let s = Interns::open(dir.path(), "local").unwrap();
        assert_eq!(s.search_memory("seo", "signups").unwrap().len(), 1);
        assert!(s.search_memory("seo", "subscriptions").unwrap().is_empty());
        assert!(
            s.search_memory("engineering", "signups")
                .unwrap()
                .is_empty()
        );
        assert!(
            s.files("seo", true)
                .unwrap()
                .iter()
                .any(|f| f.content.contains("subscriptions"))
        );
        s.command(command(
            "seo",
            "remove",
            InternAction::DeleteFile {
                path: "decisions/metric.md".into(),
                expected_version: 2,
            },
        ))
        .unwrap();
        assert!(s.search_memory("seo", "signups").unwrap().is_empty());
    }

    #[test]
    fn agent_changes_who_it_is_but_not_its_owners_rules() {
        let dir = tempfile::tempdir().unwrap();
        let s = Interns::open(dir.path(), "local").unwrap();
        create(&s, "seo");
        for path in ["AGENTS.md", "WORKERS.md"] {
            for action in [
                InternAction::WriteFile {
                    path: path.into(),
                    content: "auto publish".into(),
                    expected_version: 1,
                },
                InternAction::RestoreFile {
                    path: path.into(),
                    version: 1,
                    expected_version: 1,
                },
            ] {
                assert!(
                    s.command_as(command("seo", "unsafe", action), Some("agent"), true)
                        .is_err()
                );
            }
        }
        let before = s.get("seo").unwrap().config;
        let own = |id: &str, action| s.command_as(command("seo", id, action), Some("agent"), true);
        let write = |path: &str, content: &str| InternAction::WriteFile {
            path: path.into(),
            content: content.into(),
            expected_version: 1,
        };
        own("soul", write("SOUL.md", "Dry and exact.")).unwrap();
        own("purpose", write("INSTRUCTIONS.md", "Grow signups.")).unwrap();
        let identity = |name: &str, mascot: &str| InternAction::SetIdentity {
            name: Some(name.into()),
            mascot: Some(mascot.into()),
            color: None,
        };
        // A character no client can draw, and no name at all, change nothing.
        assert!(own("unknown", identity("Iris", "dragon")).is_err());
        assert!(own("nameless", identity(" ", "hex")).is_err());
        assert_eq!(s.get("seo").unwrap().config.name, before.name);
        let after = own("identity", identity("Iris", "hex"))
            .unwrap()
            .unwrap()
            .config;
        // Nothing but its name, look and purpose moved: not its model,
        // projects or limits.
        let expected = InternConfig {
            name: "Iris".into(),
            purpose: "Grow signups.".into(),
            avatar: after.avatar.clone(),
            ..before
        };
        assert_eq!(after, expected);
        assert_eq!(after.avatar.unwrap().mascot, "hex");
    }
}
