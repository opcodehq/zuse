//! Workspace-wide shared team memory.
//!
//! Backed by `/team-memory/` on the scope Drive for cloud workspaces (shared
//! across all Interns and members in the workspace), and by the reserved
//! `__team__` owner in local `intern_files` on desktop. Regular chats can read
//! the exact same store without any migration.
use super::*;
use serde_json::{Value, json};
use zuse_protocol::interns::{TEAM_MEMORY_INDEX, TEAM_MEMORY_SCOPE};

/// Maximum size of one team memory file (128 KiB).
const MAX_TEAM_FILE_BYTES: usize = 128 * 1024;

/// Paths that belong to an individual Intern's identity/config and should never
/// be written to shared team memory.
const DISALLOWED_TEAM_PATHS: &[&str] = &[
    "SOUL.md",
    "AGENTS.md",
    "INSTRUCTIONS.md",
    "WORKERS.md",
    "USER.md",
    "DIGEST.md",
];

fn validate_team_path(path: &str) -> Result<()> {
    files::check_stored(path)?;
    ensure!(
        !path.starts_with(guide::GUIDE_DIR),
        "guide/ is reserved for read-only guides"
    );
    ensure!(
        !DISALLOWED_TEAM_PATHS.contains(&path),
        "{path} belongs to an individual Intern, not shared team memory. Use TEAM.md, knowledge/<topic>.md, or decisions/<key>.md."
    );
    Ok(())
}

impl Interns {
    /// List live shared team memory files with their current versions.
    pub fn team_memory_list(&self) -> Result<Vec<Value>> {
        if let Some(remote) = self.remote_files() {
            let listing = remote.list(TEAM_MEMORY_SCOPE)?;
            return Ok(listing
                .files
                .into_iter()
                .map(|f| json!({"path": f.path, "version": f.version}))
                .collect());
        }
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let live = files::live(&db, TEAM_MEMORY_SCOPE)?;
        Ok(live
            .into_iter()
            .map(|(path, version)| json!({"path": path, "version": version}))
            .collect())
    }

    /// Read one shared team memory file (current version when `version` is None).
    pub fn team_memory_read(&self, path: &str, version: Option<u32>) -> Result<InternFile> {
        validate_team_path(path)?;
        if let Some(remote) = self.remote_files() {
            return remote.read(TEAM_MEMORY_SCOPE, path, version);
        }
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let version = match version {
            Some(v) => v,
            None => {
                let current: Option<u32> = db
                    .query_row(
                        "SELECT MAX(version) FROM intern_files WHERE intern=?1 AND path=?2",
                        params![TEAM_MEMORY_SCOPE, path],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                let Some(v) = current else {
                    bail!("Team memory file {path} does not exist yet");
                };
                ensure!(
                    !files::is_deletion(&db, TEAM_MEMORY_SCOPE, path, v)?,
                    "Team memory file {path} was deleted"
                );
                v
            }
        };
        let content: String = db
            .query_row(
                "SELECT content FROM intern_files WHERE intern=?1 AND path=?2 AND version=?3",
                params![TEAM_MEMORY_SCOPE, path, version],
                |r| r.get(0),
            )
            .with_context(|| format!("Team memory file {path} version {version} not found"))?;
        Ok(InternFile {
            item_id: None,
            path: path.to_owned(),
            version,
            content,
            deleted: false,
        })
    }

    /// Version history of one shared team memory file, newest first.
    pub fn team_memory_history(&self, path: &str) -> Result<Vec<u32>> {
        validate_team_path(path)?;
        if let Some(remote) = self.remote_files() {
            return remote.history(TEAM_MEMORY_SCOPE, path);
        }
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let mut stmt = db.prepare(
            "SELECT version FROM intern_files WHERE intern=?1 AND path=?2 ORDER BY version DESC LIMIT 20",
        )?;
        let rows = stmt
            .query_map(params![TEAM_MEMORY_SCOPE, path], |r| r.get::<_, u32>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Full-text search across shared team memory files.
    pub fn team_memory_search(&self, query: &str) -> Result<Vec<Value>> {
        self.search_memory(TEAM_MEMORY_SCOPE, query)
    }

    /// Create (`expected_version == 0`) or update a shared team memory file.
    pub fn team_memory_write(
        &self,
        command_id: &str,
        path: &str,
        content: &str,
        expected_version: u32,
    ) -> Result<u32> {
        validate_team_path(path)?;
        ensure!(
            !command_id.trim().is_empty() && command_id.len() <= 256,
            "Provide a non-empty commandId (up to 256 characters)"
        );
        ensure!(
            content.len() <= MAX_TEAM_FILE_BYTES,
            "Team memory file {path} exceeds {MAX_TEAM_FILE_BYTES} bytes; split into smaller topic files under knowledge/"
        );
        if let Some(remote) = self.remote_files() {
            return remote.write(
                TEAM_MEMORY_SCOPE,
                command_id,
                path,
                content,
                expected_version,
            );
        }
        let mut db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let tx = db.transaction()?;
        let current = files::check_write(&tx, TEAM_MEMORY_SCOPE, path)?;
        if current != expected_version {
            return Err(files::conflict(path, expected_version, current));
        }
        let next = current + 1;
        files::insert(&tx, TEAM_MEMORY_SCOPE, path, next, content)?;
        tx.commit()?;
        Ok(next)
    }

    /// Best-effort read of the root `TEAM.md` index for turn prompt injection.
    /// Returns `None` when not created yet, empty, or temporarily unreachable.
    pub(super) fn team_memory_index(&self) -> Option<InternFile> {
        match self.team_memory_read(TEAM_MEMORY_INDEX, None) {
            Ok(file) if !file.content.trim().is_empty() => Some(file),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interns::tests::create;

    #[test]
    fn team_memory_is_shared_across_interns_and_checks_expected_version() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "alpha");
        create(&store, "beta");

        assert!(store.team_memory_list().unwrap().is_empty());
        assert!(store.team_memory_index().is_none());

        // Intern-private files are rejected from shared team memory.
        assert!(
            store
                .team_memory_write("c0", "USER.md", "private", 0)
                .is_err()
        );
        assert!(
            store
                .team_memory_write("c0", "SOUL.md", "private", 0)
                .is_err()
        );

        // Alpha writes TEAM.md and a knowledge file.
        let v1 = store
            .team_memory_write("c1", "TEAM.md", "# Team\nDeploy on Tuesdays with pnpm.", 0)
            .unwrap();
        assert_eq!(v1, 1);
        let k1 = store
            .team_memory_write(
                "c2",
                "knowledge/deploy.md",
                "Staging DB lives in zuse_staging.",
                0,
            )
            .unwrap();
        assert_eq!(k1, 1);

        // Stale expectedVersion is refused.
        assert!(
            store
                .team_memory_write("c3", "TEAM.md", "overwrite", 0)
                .is_err()
        );

        // Beta reads TEAM.md and searches team memory.
        let index = store.team_memory_index().unwrap();
        assert_eq!(index.version, 1);
        assert!(index.content.contains("Deploy on Tuesdays"));

        let hits = store.team_memory_search("zuse_staging").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["path"], "knowledge/deploy.md");

        // Updating with current version advances version and preserves history.
        let v2 = store
            .team_memory_write(
                "c4",
                "TEAM.md",
                "# Team\nDeploy on Tuesdays and Thursdays with pnpm.",
                1,
            )
            .unwrap();
        assert_eq!(v2, 2);
        assert_eq!(store.team_memory_history("TEAM.md").unwrap(), vec![2, 1]);
        assert_eq!(
            store.team_memory_read("TEAM.md", Some(1)).unwrap().content,
            "# Team\nDeploy on Tuesdays with pnpm."
        );
    }
}
