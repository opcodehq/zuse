//! Workspace-wide shared team memory.
//!
//! Backed by `/team-memory/` on the scope Drive for cloud workspaces (shared
//! across all Interns and members in the workspace), and by the reserved
//! `__team__` owner in local `intern_files` on desktop. Regular chats can read
//! the exact same store without any migration.
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use zuse_protocol::interns::{TEAM_MEMORY_INDEX, TEAM_MEMORY_SCOPE};

/// Maximum size of one team memory file (128 KiB).
const MAX_TEAM_FILE_BYTES: usize = 128 * 1024;

/// Repository guidance files inspected when seeding shared team memory, in
/// priority order so higher-signal agent instructions appear first in `TEAM.md`.
pub const REPO_SEED_CANDIDATES: &[&str] = &["AGENTS.md", "CLAUDE.md", ".cursorrules", "README.md"];

/// Skip repository guidance files larger than 512 KiB without reading them.
const MAX_SEED_SOURCE_BYTES: u64 = 512 * 1024;

/// Maximum UTF-8 bytes taken from any single repository guidance file.
const MAX_SEED_EXCERPT_BYTES: usize = 4 * 1024;

/// Maximum total UTF-8 bytes contributed by one seeding pass (well within
/// `MAX_TEAM_FILE_BYTES`).
const MAX_SEED_TOTAL_BYTES: usize = 16 * 1024;

/// Minimum remaining budget needed to include a truncated section.
const MIN_SEED_SECTION_BYTES: usize = 128;

const TRUNCATION_NOTICE: &str = "\n\n… (truncated)";

const SEED_HEADER: &str = "# Team Memory\n\nSeeded from repository guidance files. Edit or expand this index as your team's conventions evolve.";

/// One repository file included in a team memory seed pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamMemorySeedSource {
    pub path: String,
    pub bytes: usize,
    pub truncated: bool,
}

/// One repository candidate file skipped during a team memory seed pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamMemorySeedSkipped {
    pub path: String,
    pub reason: String,
}

/// Outcome of seeding shared team memory from a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamMemorySeedReport {
    pub seeded: bool,
    pub target_path: String,
    pub version: Option<u32>,
    pub overwritten: bool,
    pub already_seeded: bool,
    pub sources: Vec<TeamMemorySeedSource>,
    pub skipped: Vec<TeamMemorySeedSkipped>,
}

fn seed_start_marker(source: &str) -> String {
    format!("<!-- zuse:repo-seed:{source} -->")
}

fn seed_end_marker(source: &str) -> String {
    format!("<!-- /zuse:repo-seed:{source} -->")
}

fn format_seed_section(source: &str, excerpt: &str) -> String {
    format!(
        "{}\n## From `{source}`\n\n{}\n{}",
        seed_start_marker(source),
        excerpt,
        seed_end_marker(source),
    )
}

fn section_overhead_bytes(source: &str) -> usize {
    format_seed_section(source, "").len()
}

/// Truncate UTF-8 text to at most `max_bytes`, preferring a line boundary in
/// the second half of the budget and appending `TRUNCATION_NOTICE` when cut.
fn truncate_utf8(text: &str, max_bytes: usize) -> (String, bool) {
    let trimmed = text.trim();
    if trimmed.len() <= max_bytes {
        return (trimmed.to_owned(), false);
    }
    if max_bytes <= TRUNCATION_NOTICE.len() {
        let mut end = max_bytes;
        while end > 0 && !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        return (trimmed[..end].to_owned(), true);
    }
    let budget = max_bytes - TRUNCATION_NOTICE.len();
    let mut end = budget;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    if let Some(newline) = trimmed[..end].rfind('\n')
        && newline >= end / 2
    {
        end = newline;
    }
    let body = trimmed[..end].trim_end();
    (format!("{body}{TRUNCATION_NOTICE}"), true)
}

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

    /// Discover repository guidance files in priority order (`AGENTS.md`,
    /// `CLAUDE.md`, `.cursorrules`, `README.md`) and idempotently seed
    /// workspace-wide shared team memory (`TEAM.md`).
    ///
    /// Existing `TEAM.md` content is never overwritten unless `overwrite` is
    /// `true`; otherwise only sections not yet seeded are cleanly appended,
    /// respecting `MAX_TEAM_FILE_BYTES`.
    pub fn team_memory_seed_from_repo(
        &self,
        repo_root: &Path,
        command_id: &str,
        overwrite: bool,
    ) -> Result<TeamMemorySeedReport> {
        ensure!(
            repo_root.is_dir(),
            "Repository path does not exist or is not a directory"
        );
        ensure!(
            !command_id.trim().is_empty() && command_id.len() <= 256,
            "Provide a non-empty commandId (up to 256 characters)"
        );

        let is_live = self
            .team_memory_list()?
            .iter()
            .any(|f| f["path"].as_str() == Some(TEAM_MEMORY_INDEX));
        let (existing_live_version, expected_version, existing_content) = if is_live {
            let file = self.team_memory_read(TEAM_MEMORY_INDEX, None)?;
            (Some(file.version), file.version, file.content)
        } else {
            let head = self
                .team_memory_history(TEAM_MEMORY_INDEX)?
                .first()
                .copied()
                .unwrap_or(0);
            (None, head, String::new())
        };

        let has_existing = !existing_content.trim().is_empty();
        let fresh_write = overwrite || !has_existing;

        let (base, mut remaining_budget) = if fresh_write {
            let budget = MAX_SEED_TOTAL_BYTES
                .min(MAX_TEAM_FILE_BYTES)
                .saturating_sub(SEED_HEADER.len());
            (SEED_HEADER.to_owned(), budget)
        } else {
            let trimmed = existing_content.trim_end();
            let separator = if trimmed.ends_with("-->") {
                "\n\n"
            } else {
                "\n\n---\n\n"
            };
            let prefix = format!("{trimmed}{separator}");
            let file_room = MAX_TEAM_FILE_BYTES.saturating_sub(prefix.len());
            (prefix, MAX_SEED_TOTAL_BYTES.min(file_room))
        };

        let mut sources = Vec::new();
        let mut skipped = Vec::new();
        let mut sections = Vec::new();
        let mut already_seeded_count = 0usize;

        for &name in REPO_SEED_CANDIDATES {
            let candidate = repo_root.join(name);
            let meta = match std::fs::metadata(&candidate) {
                Ok(meta) => meta,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    skipped.push(TeamMemorySeedSkipped {
                        path: name.to_owned(),
                        reason: "unreadable".to_owned(),
                    });
                    continue;
                }
            };
            if !meta.is_file() {
                skipped.push(TeamMemorySeedSkipped {
                    path: name.to_owned(),
                    reason: "not_a_file".to_owned(),
                });
                continue;
            }
            if !overwrite && existing_content.contains(&seed_start_marker(name)) {
                already_seeded_count += 1;
                skipped.push(TeamMemorySeedSkipped {
                    path: name.to_owned(),
                    reason: "already_seeded".to_owned(),
                });
                continue;
            }
            if meta.len() > MAX_SEED_SOURCE_BYTES {
                skipped.push(TeamMemorySeedSkipped {
                    path: name.to_owned(),
                    reason: "oversized".to_owned(),
                });
                continue;
            }
            let bytes = match std::fs::read(&candidate) {
                Ok(bytes) => bytes,
                Err(_) => {
                    skipped.push(TeamMemorySeedSkipped {
                        path: name.to_owned(),
                        reason: "unreadable".to_owned(),
                    });
                    continue;
                }
            };
            if bytes.contains(&0) {
                skipped.push(TeamMemorySeedSkipped {
                    path: name.to_owned(),
                    reason: "binary".to_owned(),
                });
                continue;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                skipped.push(TeamMemorySeedSkipped {
                    path: name.to_owned(),
                    reason: "binary".to_owned(),
                });
                continue;
            };
            if text.trim().is_empty() {
                skipped.push(TeamMemorySeedSkipped {
                    path: name.to_owned(),
                    reason: "empty".to_owned(),
                });
                continue;
            }

            let sep_len = if !fresh_write && sections.is_empty() {
                0
            } else {
                2
            };
            let overhead = sep_len + section_overhead_bytes(name);
            let excerpt_budget = remaining_budget
                .saturating_sub(overhead)
                .min(MAX_SEED_EXCERPT_BYTES);
            if excerpt_budget < MIN_SEED_SECTION_BYTES {
                skipped.push(TeamMemorySeedSkipped {
                    path: name.to_owned(),
                    reason: "budget_exceeded".to_owned(),
                });
                continue;
            }

            let (excerpt, truncated) = truncate_utf8(text, excerpt_budget);
            let section = format_seed_section(name, &excerpt);
            let total_added = sep_len + section.len();
            remaining_budget = remaining_budget.saturating_sub(total_added);

            sources.push(TeamMemorySeedSource {
                path: name.to_owned(),
                bytes: excerpt.len(),
                truncated,
            });
            sections.push(section);
        }

        if sections.is_empty() {
            return Ok(TeamMemorySeedReport {
                seeded: false,
                target_path: TEAM_MEMORY_INDEX.to_owned(),
                version: existing_live_version,
                overwritten: false,
                already_seeded: already_seeded_count > 0,
                sources,
                skipped,
            });
        }

        let final_content = if fresh_write {
            format!("{base}\n\n{}", sections.join("\n\n"))
        } else {
            format!("{base}{}", sections.join("\n\n"))
        };

        let next_version = self.team_memory_write(
            command_id,
            TEAM_MEMORY_INDEX,
            &final_content,
            expected_version,
        )?;

        Ok(TeamMemorySeedReport {
            seeded: true,
            target_path: TEAM_MEMORY_INDEX.to_owned(),
            version: Some(next_version),
            overwritten: overwrite && has_existing,
            already_seeded: false,
            sources,
            skipped,
        })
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

    #[test]
    fn seed_from_repo_follows_priority_order_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();

        std::fs::write(repo.path().join("README.md"), "Readme overview.").unwrap();
        std::fs::write(repo.path().join(".cursorrules"), "Cursor style rule.").unwrap();
        std::fs::write(repo.path().join("CLAUDE.md"), "Claude build command.").unwrap();
        std::fs::write(repo.path().join("AGENTS.md"), "Agents ship checklist.").unwrap();

        let report = store
            .team_memory_seed_from_repo(repo.path(), "seed-1", false)
            .unwrap();
        assert!(report.seeded);
        assert_eq!(report.version, Some(1));
        assert!(!report.overwritten);
        assert!(!report.already_seeded);
        let source_paths: Vec<&str> = report.sources.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(
            source_paths,
            vec!["AGENTS.md", "CLAUDE.md", ".cursorrules", "README.md"]
        );

        let content = store
            .team_memory_read(TEAM_MEMORY_INDEX, None)
            .unwrap()
            .content;
        let p_agents = content.find("Agents ship checklist.").unwrap();
        let p_claude = content.find("Claude build command.").unwrap();
        let p_cursor = content.find("Cursor style rule.").unwrap();
        let p_readme = content.find("Readme overview.").unwrap();
        assert!(p_agents < p_claude && p_claude < p_cursor && p_cursor < p_readme);

        // Re-running seed on the same repo is a no-op and does not bump version.
        let second = store
            .team_memory_seed_from_repo(repo.path(), "seed-2", false)
            .unwrap();
        assert!(!second.seeded);
        assert!(second.already_seeded);
        assert_eq!(second.version, Some(1));
        assert!(second.sources.is_empty());
        assert_eq!(second.skipped.len(), 4);
        assert!(second.skipped.iter().all(|s| s.reason == "already_seeded"));
        assert_eq!(
            store.team_memory_history(TEAM_MEMORY_INDEX).unwrap(),
            vec![1]
        );
    }

    #[test]
    fn seed_from_repo_preserves_existing_memory_and_appends_new_sources_only() {
        let dir = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();

        store
            .team_memory_write(
                "manual-1",
                TEAM_MEMORY_INDEX,
                "# Custom Team Rules\nShip daily.",
                0,
            )
            .unwrap();
        std::fs::write(repo.path().join("AGENTS.md"), "Run cargo fmt before PRs.").unwrap();

        let first = store
            .team_memory_seed_from_repo(repo.path(), "seed-1", false)
            .unwrap();
        assert!(first.seeded);
        assert!(!first.overwritten);
        assert_eq!(first.version, Some(2));
        assert_eq!(first.sources.len(), 1);
        assert_eq!(first.sources[0].path, "AGENTS.md");

        let v2 = store
            .team_memory_read(TEAM_MEMORY_INDEX, None)
            .unwrap()
            .content;
        assert!(v2.starts_with("# Custom Team Rules\nShip daily."));
        assert!(v2.contains("Run cargo fmt before PRs."));

        // Adding CLAUDE.md later appends only CLAUDE.md without duplicating AGENTS.md.
        std::fs::write(repo.path().join("CLAUDE.md"), "Use pnpm for web apps.").unwrap();
        let second = store
            .team_memory_seed_from_repo(repo.path(), "seed-2", false)
            .unwrap();
        assert!(second.seeded);
        assert_eq!(second.version, Some(3));
        assert_eq!(second.sources.len(), 1);
        assert_eq!(second.sources[0].path, "CLAUDE.md");
        assert!(
            second
                .skipped
                .iter()
                .any(|s| s.path == "AGENTS.md" && s.reason == "already_seeded")
        );

        let v3 = store
            .team_memory_read(TEAM_MEMORY_INDEX, None)
            .unwrap()
            .content;
        assert!(v3.contains("# Custom Team Rules\nShip daily."));
        assert_eq!(v3.matches(&seed_start_marker("AGENTS.md")).count(), 1);
        assert_eq!(v3.matches(&seed_start_marker("CLAUDE.md")).count(), 1);

        // Explicit overwrite replaces TEAM.md cleanly while keeping earlier versions in history.
        let replaced = store
            .team_memory_seed_from_repo(repo.path(), "seed-3", true)
            .unwrap();
        assert!(replaced.seeded);
        assert!(replaced.overwritten);
        assert_eq!(replaced.version, Some(4));
        assert_eq!(replaced.sources.len(), 2);

        let v4 = store
            .team_memory_read(TEAM_MEMORY_INDEX, None)
            .unwrap()
            .content;
        assert!(!v4.contains("# Custom Team Rules"));
        assert!(v4.contains("Run cargo fmt before PRs."));
        assert!(v4.contains("Use pnpm for web apps."));
        assert_eq!(
            store.team_memory_history(TEAM_MEMORY_INDEX).unwrap(),
            vec![4, 3, 2, 1]
        );
    }

    #[test]
    fn seed_from_repo_truncates_large_utf8_and_skips_binary_oversized_and_empty_files() {
        let dir = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();

        // AGENTS.md: valid UTF-8 with multi-byte chars exceeding MAX_SEED_EXCERPT_BYTES.
        let long_agents = "Deploy rule — café 🚀\n".repeat(400);
        assert!(long_agents.len() > MAX_SEED_EXCERPT_BYTES);
        std::fs::write(repo.path().join("AGENTS.md"), &long_agents).unwrap();

        // CLAUDE.md: binary content (contains NUL bytes).
        std::fs::write(repo.path().join("CLAUDE.md"), b"ELF\0\0\x01\x02binary").unwrap();

        // .cursorrules: oversized (> MAX_SEED_SOURCE_BYTES).
        let huge = "x".repeat(MAX_SEED_SOURCE_BYTES as usize + 64);
        std::fs::write(repo.path().join(".cursorrules"), huge).unwrap();

        // README.md: whitespace-only.
        std::fs::write(repo.path().join("README.md"), "   \n\t\n  ").unwrap();

        let report = store
            .team_memory_seed_from_repo(repo.path(), "seed-limits", false)
            .unwrap();
        assert!(report.seeded);
        assert_eq!(report.sources.len(), 1);
        assert_eq!(report.sources[0].path, "AGENTS.md");
        assert!(report.sources[0].truncated);
        assert!(report.sources[0].bytes <= MAX_SEED_EXCERPT_BYTES);

        let skipped_reason = |name: &str| {
            report
                .skipped
                .iter()
                .find(|s| s.path == name)
                .map(|s| s.reason.as_str())
        };
        assert_eq!(skipped_reason("CLAUDE.md"), Some("binary"));
        assert_eq!(skipped_reason(".cursorrules"), Some("oversized"));
        assert_eq!(skipped_reason("README.md"), Some("empty"));

        let saved = store.team_memory_read(TEAM_MEMORY_INDEX, None).unwrap();
        assert!(saved.content.len() <= MAX_TEAM_FILE_BYTES);
        assert!(saved.content.contains("… (truncated)"));
    }

    #[test]
    fn seed_from_repo_handles_empty_and_missing_repos_safely() {
        let dir = tempfile::tempdir().unwrap();
        let empty_repo = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();

        // Empty repo does not create TEAM.md.
        let report = store
            .team_memory_seed_from_repo(empty_repo.path(), "seed-empty", false)
            .unwrap();
        assert!(!report.seeded);
        assert!(!report.already_seeded);
        assert_eq!(report.version, None);
        assert!(report.sources.is_empty());
        assert!(store.team_memory_index().is_none());

        // Even with overwrite=true, an empty repo never wipes existing TEAM.md.
        store
            .team_memory_write("m1", TEAM_MEMORY_INDEX, "Keep me.", 0)
            .unwrap();
        let report2 = store
            .team_memory_seed_from_repo(empty_repo.path(), "seed-empty-overwrite", true)
            .unwrap();
        assert!(!report2.seeded);
        assert_eq!(report2.version, Some(1));
        assert_eq!(
            store
                .team_memory_read(TEAM_MEMORY_INDEX, None)
                .unwrap()
                .content,
            "Keep me."
        );

        // Non-existent repo path fails cleanly.
        let missing = empty_repo.path().join("does-not-exist");
        assert!(
            store
                .team_memory_seed_from_repo(&missing, "seed-missing", false)
                .is_err()
        );
    }

    #[test]
    fn seed_from_repo_respects_remaining_team_file_budget() {
        let dir = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();

        // Fill TEAM.md right up to MAX_TEAM_FILE_BYTES - 32 bytes.
        let near_full = "a".repeat(MAX_TEAM_FILE_BYTES - 32);
        store
            .team_memory_write("fill", TEAM_MEMORY_INDEX, &near_full, 0)
            .unwrap();
        std::fs::write(repo.path().join("AGENTS.md"), "Important repo guidance.").unwrap();

        let report = store
            .team_memory_seed_from_repo(repo.path(), "seed-full", false)
            .unwrap();
        assert!(!report.seeded);
        assert_eq!(report.version, Some(1));
        assert!(
            report
                .skipped
                .iter()
                .any(|s| s.path == "AGENTS.md" && s.reason == "budget_exceeded")
        );
    }
}
