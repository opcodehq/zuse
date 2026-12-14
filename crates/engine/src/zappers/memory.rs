//! Drive owns revisions. The private search index is disposable and never grants authority.
use super::*;
use serde_json::{Value, json};

/// Cache just the most recently searched Zapper. Reconcile against the live
/// listing on every query, including after a Drive cutover or file deletion.
pub(super) struct Index {
    owner: String,
    remote: bool,
    db: Connection,
    files: std::collections::BTreeMap<String, RemoteFile>,
}

impl Zappers {
    pub(super) fn record_decision(
        &self,
        tx: &rusqlite::Transaction<'_>,
        zapper: &Zapper,
        command: &ZapperCommand,
        actor: Option<&str>,
    ) -> Result<()> {
        let ZapperAction::RecordDecision {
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
                "SELECT summary FROM zapper_events WHERE zapper=?1 AND id=?2 AND kind='ownerRequest'",
                params![zapper.id, id],
                |r| r.get(0),
            ).context("Unknown owner request on this Zapper")?;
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
        if let Some(remote) = self.remote_files() {
            remote.write(
                &zapper.id,
                &command.command_id,
                &path,
                &body,
                *expected_version,
            )?;
        } else {
            write_file(tx, &zapper.id, &path, &body, *expected_version)?;
        }
        Ok(())
    }

    /// Restrict the corpus to live memory documents. Never search another Zapper,
    /// credentials, deleted versions, or old revisions by default.
    pub(crate) fn search_memory(&self, id: &str, query: &str) -> Result<Vec<Value>> {
        let terms = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .take(12)
            .map(|s| format!("\"{}\"", s.chars().take(80).collect::<String>()))
            .collect::<Vec<_>>()
            .join(" OR ");
        ensure!(!terms.is_empty(), "Enter a memory search term");
        let include = |path: &str| {
            matches!(path, "MEMORY.md" | "USER.md" | "SOUL.md" | "NOTES.md")
                || (path.ends_with(".md")
                    && ["decisions/", "knowledge/", "memory/", "skills/", "shared/"]
                        .iter()
                        .any(|s| path.starts_with(s)))
        };
        let mut cache = self
            .inner
            .memory_index
            .lock()
            .map_err(|_| anyhow::anyhow!("Memory search unavailable"))?;
        let remote = self.remote_files();
        if cache
            .as_ref()
            .is_none_or(|i| i.owner != id || i.remote != remote.is_some())
        {
            let db = Connection::open_in_memory()?;
            db.execute_batch("CREATE VIRTUAL TABLE docs USING fts5(path, body, version UNINDEXED, tokenize='unicode61')")?;
            *cache = Some(Index {
                owner: id.into(),
                remote: remote.is_some(),
                db,
                files: Default::default(),
            });
        }
        let index = cache.as_mut().expect("initialized above");
        let local = if remote.is_none() {
            Some(
                self.inner
                    .db
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Zapper storage unavailable"))?,
            )
        } else {
            None
        };
        let listing = match (&remote, &local) {
            (Some(drive), _) => drive.list(id)?.files,
            (_, Some(db)) => files::live(db, id)?
                .into_iter()
                .map(|(path, version)| RemoteFile {
                    path,
                    version,
                    item_id: None,
                })
                .collect(),
            _ => unreachable!(),
        };
        let live: std::collections::BTreeMap<_, _> = listing
            .into_iter()
            .filter(|f| include(&f.path))
            .map(|f| (f.path.clone(), f))
            .collect();
        let tx = index.db.transaction()?;
        for (path, previous) in &index.files {
            if live.get(path) != Some(previous) {
                tx.execute("DELETE FROM docs WHERE path=?", [path])?;
            }
        }
        for (path, f) in &live {
            if index.files.get(path) == Some(f) {
                continue;
            }
            let body: String = match (&remote, &local) {
                (Some(drive), _) => {
                    let doc = drive.read(id, path, None)?;
                    ensure!(
                        doc.item_id == f.item_id && doc.version == f.version,
                        "Drive changed during search. Search again."
                    );
                    doc.content
                }
                (_, Some(db)) => db.query_row(
                    "SELECT content FROM zapper_files WHERE zapper=?1 AND path=?2 AND version=?3",
                    params![id, path, f.version],
                    |r| r.get(0),
                )?,
                _ => unreachable!(),
            };
            tx.execute(
                "INSERT INTO docs VALUES(?,?,?)",
                params![path, body, f.version],
            )?;
        }
        drop(local);
        tx.commit()?;
        index.files = live;
        let mut stmt = index.db.prepare(
            "SELECT path,version,snippet(docs,1,'','','…',48) FROM docs
             WHERE docs MATCH ?1 ORDER BY rank,path LIMIT 8",
        )?;
        Ok(stmt
            .query_map([terms], |row| {
                Ok(json!({
                    "path": row.get::<_,String>(0)?,
                    "version": row.get::<_,u32>(1)?,
                    "excerpt": row.get::<_,String>(2)?.chars().take(900).collect::<String>()
                }))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zappers::tests::{command, create};
    #[test]
    fn decision_reversal_is_scoped_searchable_and_preserves_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let s = Zappers::open(dir.path(), "local").unwrap();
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
                    ZapperAction::RecordDecision {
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
        let s = Zappers::open(dir.path(), "local").unwrap();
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
            ZapperAction::DeleteFile {
                path: "decisions/metric.md".into(),
                expected_version: 2,
            },
        ))
        .unwrap();
        assert!(s.search_memory("seo", "signups").unwrap().is_empty());
    }

    #[test]
    fn agent_cannot_redefine_its_role_or_restore_old_rules() {
        let dir = tempfile::tempdir().unwrap();
        let s = Zappers::open(dir.path(), "local").unwrap();
        create(&s, "seo");
        for path in ["AGENTS.md", "SOUL.md", "INSTRUCTIONS.md", "WORKERS.md"] {
            for action in [
                ZapperAction::WriteFile {
                    path: path.into(),
                    content: "auto publish".into(),
                    expected_version: 1,
                },
                ZapperAction::RestoreFile {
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
    }
}
