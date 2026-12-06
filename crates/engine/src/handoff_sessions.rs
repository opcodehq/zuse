//! Agent CLI session logs that move with a chat between computers.
//!
//! Claude Code and Codex resume a session only from their own store, and
//! Claude Code finds it by working folder. A handoff copies the log into the
//! destination's store with every recorded working folder rewritten, so the
//! same CLI resumes it there. Other agents start fresh, seeded from our
//! transcript.
use std::{
    fs,
    path::{Path, PathBuf},
};
use zuse_protocol::agent::HarnessId;

/// Logs larger than this move as transcript only.
pub const MAX_LOG_BYTES: u64 = 64 * 1024 * 1024;

/// Where Claude Code and Codex keep their logs on this computer.
#[derive(Debug, Clone)]
pub struct Stores {
    pub claude_projects: PathBuf,
    pub codex_sessions: PathBuf,
}

impl Stores {
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let claude = std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".claude"));
        let codex = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"));
        Self {
            claude_projects: claude.join("projects"),
            codex_sessions: codex.join("sessions"),
        }
    }
}

pub fn supported(harness: HarnessId) -> bool {
    matches!(harness, HarnessId::ClaudeCode | HarnessId::Codex)
}

/// Claude Code's folder name for a working folder: every character other
/// than an ASCII letter or digit becomes `-`.
pub fn claude_folder(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn safe_id(session: &str) -> bool {
    !session.is_empty()
        && session.len() <= 200
        && session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn find_suffix(root: &Path, suffix: &str, depth: usize) -> Option<PathBuf> {
    let entries = fs::read_dir(root).ok()?;
    let mut folders = Vec::new();
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_file() && entry.file_name().to_string_lossy().ends_with(suffix) {
            return Some(entry.path());
        }
        if kind.is_dir() && depth > 0 {
            folders.push(entry.path());
        }
    }
    folders
        .into_iter()
        .find_map(|folder| find_suffix(&folder, suffix, depth - 1))
}

/// The log of `session` recorded under `cwd`, if this computer has it.
pub fn locate(stores: &Stores, harness: HarnessId, session: &str, cwd: &str) -> Option<PathBuf> {
    if !safe_id(session) {
        return None;
    }
    let found = match harness {
        HarnessId::ClaudeCode => {
            let exact = stores
                .claude_projects
                .join(claude_folder(cwd))
                .join(format!("{session}.jsonl"));
            if exact.is_file() {
                Some(exact)
            } else {
                find_suffix(&stores.claude_projects, &format!("{session}.jsonl"), 1)
            }
        }
        HarnessId::Codex => find_suffix(&stores.codex_sessions, &format!("-{session}.jsonl"), 4),
        _ => None,
    }?;
    let metadata = fs::symlink_metadata(&found).ok()?;
    (metadata.is_file() && metadata.len() <= MAX_LOG_BYTES).then_some(found)
}

/// Replace `from` with `to` wherever it appears as a JSON string or a
/// string's leading path, so recorded working folders and file paths follow.
pub fn rewrite(log: &[u8], from: &str, to: &str) -> Vec<u8> {
    if from.is_empty() || from == to {
        return log.to_vec();
    }
    let escape = |value: &str| {
        let quoted = serde_json::to_string(value).unwrap_or_default();
        quoted[1..quoted.len() - 1].to_owned()
    };
    let (from, to) = (escape(from), escape(to));
    let text = String::from_utf8_lossy(log);
    let mut out = String::with_capacity(text.len());
    let mut rest: &str = &text;
    while let Some(index) = rest.find(&from) {
        let (before, after) = rest.split_at(index);
        let tail = &after[from.len()..];
        out.push_str(before);
        // Only whole path prefixes: `/repo` must not rewrite `/repository`.
        let boundary = tail
            .chars()
            .next()
            .is_none_or(|c| matches!(c, '"' | '/' | '\\' | '\'' | ' ' | ':' | '`' | ')' | '\n'));
        out.push_str(if boundary { &to } else { &from });
        rest = tail;
    }
    out.push_str(rest);
    out.into_bytes()
}

/// Write a moved log into this computer's store under the new working
/// folder. Never replaces a log that is already there.
pub fn install(
    stores: &Stores,
    harness: HarnessId,
    session: &str,
    file_name: &str,
    log: &[u8],
    from_cwd: &str,
    to_cwd: &str,
) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(safe_id(session), "Invalid agent session id");
    anyhow::ensure!(
        !file_name.is_empty()
            && !file_name.contains(['/', '\\'])
            && file_name.ends_with(".jsonl")
            && file_name != ".jsonl",
        "Invalid agent session file"
    );
    anyhow::ensure!(
        log.len() as u64 <= MAX_LOG_BYTES,
        "Agent session log is too large"
    );
    let folder = match harness {
        HarnessId::ClaudeCode => stores.claude_projects.join(claude_folder(to_cwd)),
        HarnessId::Codex => {
            let now = chrono::Utc::now();
            stores
                .codex_sessions
                .join(now.format("%Y").to_string())
                .join(now.format("%m").to_string())
                .join(now.format("%d").to_string())
        }
        _ => anyhow::bail!("This agent's sessions do not move between computers"),
    };
    let name = match harness {
        HarnessId::ClaudeCode => format!("{session}.jsonl"),
        _ => file_name.to_owned(),
    };
    fs::create_dir_all(&folder)?;
    let target = folder.join(name);
    anyhow::ensure!(
        fs::symlink_metadata(&target).is_err(),
        "An agent session with this id already exists here"
    );
    let rewritten = rewrite(log, from_cwd, to_cwd);
    let temporary = folder.join(format!(".{session}.handoff"));
    fs::write(&temporary, rewritten)?;
    fs::rename(&temporary, &target)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stores(root: &Path) -> Stores {
        Stores {
            claude_projects: root.join("claude/projects"),
            codex_sessions: root.join("codex/sessions"),
        }
    }

    #[test]
    fn claude_logs_move_to_the_folder_for_the_new_working_folder() {
        let dir = tempfile::tempdir().unwrap();
        let stores = stores(dir.path());
        let source = "/home/zuse/workspace";
        let folder = stores.claude_projects.join(claude_folder(source));
        fs::create_dir_all(&folder).unwrap();
        let log = format!(
            "{{\"sessionId\":\"abc-1\",\"cwd\":\"{source}\"}}\n{{\"tool\":\"Read\",\"file\":\"{source}/src/main.rs\",\"other\":\"{source}-old\"}}\n"
        );
        fs::write(folder.join("abc-1.jsonl"), &log).unwrap();
        assert_eq!(claude_folder(source), "-home-zuse-workspace");
        let found = locate(&stores, HarnessId::ClaudeCode, "abc-1", source).unwrap();
        // A Linux destination and a macOS one alike.
        for destination in [
            "/home/me/zuse/cloud/handoff/acme-app/abc12345",
            "/Users/me/zuse/cloud/handoff/acme-app/abc12345",
        ] {
            let other = tempfile::tempdir().unwrap();
            let target_stores = super::tests::stores(other.path());
            let installed = install(
                &target_stores,
                HarnessId::ClaudeCode,
                "abc-1",
                "abc-1.jsonl",
                &fs::read(&found).unwrap(),
                source,
                destination,
            )
            .unwrap();
            assert_eq!(
                installed,
                target_stores
                    .claude_projects
                    .join(claude_folder(destination))
                    .join("abc-1.jsonl")
            );
            let text = fs::read_to_string(&installed).unwrap();
            assert!(text.contains(&format!("\"cwd\":\"{destination}\"")));
            assert!(text.contains(&format!("{destination}/src/main.rs")));
            assert!(text.contains(&format!("{source}-old")), "{text}");
            assert!(locate(&target_stores, HarnessId::ClaudeCode, "abc-1", destination).is_some());
            // Never replaces a log that is already there.
            assert!(
                install(
                    &target_stores,
                    HarnessId::ClaudeCode,
                    "abc-1",
                    "abc-1.jsonl",
                    b"{}",
                    source,
                    destination
                )
                .is_err()
            );
        }
    }

    #[test]
    fn codex_rollouts_are_found_by_session_id_and_keep_their_name() {
        let dir = tempfile::tempdir().unwrap();
        let stores = stores(dir.path());
        let day = stores.codex_sessions.join("2026/12/01");
        fs::create_dir_all(&day).unwrap();
        let name = "rollout-2026-12-01T10-00-00-0199-thread.jsonl";
        fs::write(
            day.join(name),
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"0199-thread\",\"cwd\":\"/home/zuse/workspace\"}}\n",
        )
        .unwrap();
        let found = locate(&stores, HarnessId::Codex, "0199-thread", "/ignored").unwrap();
        assert!(found.ends_with(name));
        let other = tempfile::tempdir().unwrap();
        let target = super::tests::stores(other.path());
        let installed = install(
            &target,
            HarnessId::Codex,
            "0199-thread",
            name,
            &fs::read(found).unwrap(),
            "/home/zuse/workspace",
            "/home/me/zuse/cloud/handoff/x/y",
        )
        .unwrap();
        assert!(installed.ends_with(name));
        assert!(
            fs::read_to_string(installed)
                .unwrap()
                .contains("/home/me/zuse/cloud/handoff/x/y")
        );
        assert!(locate(&target, HarnessId::Codex, "0199-thread", "").is_some());
    }

    #[test]
    fn unsafe_ids_and_other_agents_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let stores = stores(dir.path());
        assert!(locate(&stores, HarnessId::ClaudeCode, "../x", "/a").is_none());
        assert!(install(&stores, HarnessId::Cursor, "a", "a.jsonl", b"", "/a", "/b").is_err());
        assert!(
            install(
                &stores,
                HarnessId::Codex,
                "a",
                "../a.jsonl",
                b"",
                "/a",
                "/b"
            )
            .is_err()
        );
    }

    #[test]
    fn rewriting_respects_path_boundaries_and_json_escapes() {
        let log = br#"{"cwd":"/repo","f":"/repo/a","g":"/repository","w":"C:\\repo\\x"}"#;
        let out = String::from_utf8(rewrite(log, "/repo", "/new")).unwrap();
        assert_eq!(
            out,
            r#"{"cwd":"/new","f":"/new/a","g":"/repository","w":"C:\\repo\\x"}"#
        );
    }
}
