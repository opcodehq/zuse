//! Host-side discovery for providers without a typed skills catalog. Only
//! configured skill roots are traversed; bodies stay on the host until invoked.
use crate::HarnessError;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};
use zuse_protocol::{HarnessId, invocation::Skill};

const MAX_DISCOVERY_ENTRIES: usize = 4096;

/// Commands and skill metadata both need the provider's advertised catalog.
/// Share an overlapping probe, but refresh on a later open so provider account,
/// plugin and workspace changes are not hidden behind a persistent host cache.
#[derive(Default)]
pub(crate) struct CommandDiscovery {
    latest: tokio::sync::Mutex<
        Option<(
            PathBuf,
            std::time::Instant,
            Vec<zuse_protocol::SlashCommand>,
        )>,
    >,
}

impl CommandDiscovery {
    pub(crate) async fn get(
        &self,
        cwd: &Path,
        discover: impl std::future::Future<
            Output = Result<Vec<zuse_protocol::SlashCommand>, HarnessError>,
        >,
    ) -> Result<Vec<zuse_protocol::SlashCommand>, HarnessError> {
        let requested = std::time::Instant::now();
        let mut latest = self.latest.lock().await;
        if let Some((root, completed, commands)) = latest.as_ref()
            && root == cwd
            && *completed >= requested
        {
            return Ok(commands.clone());
        }
        let commands = discover.await?;
        *latest = Some((cwd.to_owned(), std::time::Instant::now(), commands.clone()));
        Ok(commands)
    }
}

pub(crate) async fn discover(harness: HarnessId, cwd: &Path) -> Result<Vec<Skill>, HarnessError> {
    let cwd = cwd.to_path_buf();
    let home = crate::executable::home_or_current_dir();
    tokio::task::spawn_blocking(move || discover_at(harness, &cwd, &home))
        .await
        .map_err(|error| HarnessError::Protocol(error.to_string()))?
}

/// Shared Agent Skills do not establish a provider-native command identity.
pub(crate) fn is_shared_skill(path: &str) -> bool {
    Path::new(path).ancestors().any(|dir| {
        dir.file_name().is_some_and(|name| name == "skills")
            && dir
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name == ".agents")
    })
}

/// ACP has no standard skill catalog. Pi labels its skill commands explicitly;
/// other agents can bind a discovered skill only to a command they advertised.
pub(crate) fn attach_advertised_commands(
    harness: HarnessId,
    skills: &mut Vec<Skill>,
    commands: &[zuse_protocol::SlashCommand],
) {
    use zuse_protocol::invocation::SkillCommand;
    for command in commands {
        if !zuse_protocol::invocation::valid_skill_command_name(&command.name) {
            continue;
        }
        let name = if harness == HarnessId::Pi {
            let Some(name) = command.name.strip_prefix("skill:") else {
                continue;
            };
            name
        } else {
            command.name.as_str()
        };
        if let Some(skill) = skills.iter_mut().find(|skill| skill.name == name) {
            // A shared skill named `compact` is not evidence that the
            // provider's built-in /compact invokes that file. Pi's explicit
            // skill: namespace supplies the classification other ACP catalogs lack.
            if harness != HarnessId::Pi && is_shared_skill(&skill.path) {
                continue;
            }
            skill.command = Some(SkillCommand {
                name: command.name.clone(),
                harness,
            });
        } else if harness == HarnessId::Pi && !name.is_empty() {
            skills.push(Skill {
                name: name.into(),
                path: format!("harness-skill:pi:{name}"),
                description: command.description.clone(),
                enabled: true,
                command: Some(SkillCommand {
                    name: command.name.clone(),
                    harness,
                }),
            });
        }
    }
}

fn project_dirs(harness: HarnessId) -> &'static [&'static str] {
    match harness {
        HarnessId::ClaudeCode | HarnessId::ClaudeProxy => {
            &[".agents/skills", ".claude/commands", ".claude/skills"]
        }
        HarnessId::Cursor => &[
            ".claude/skills",
            ".codex/skills",
            ".agents/skills",
            ".cursor/skills",
        ],
        HarnessId::Opencode => &[".claude/skills", ".agents/skills", ".opencode/skills"],
        HarnessId::Grok => &[".agents/skills", ".claude/skills", ".grok/skills"],
        HarnessId::Hermes => &[".agents/skills"],
        HarnessId::Pi => &[".agents/skills", ".pi/skills"],
        // omp.sh reads the shared Agent Skills folder (verified against the
        // 18.20.2 binary); it has no private project skill directory.
        HarnessId::OhMyPi => &[".agents/skills"],
        HarnessId::Devin => &[".agents/skills"],
        HarnessId::Antigravity => &[".agents/skills", ".gemini/skills"],
        HarnessId::Codex => &[".agents/skills", ".codex/skills"],
        HarnessId::Gemini => &[".agents/skills", ".gemini/skills"],
        HarnessId::Kiro => &[".agents/skills", ".kiro/skills"],
        HarnessId::Zuse => &[".agents/skills", ".zuse/skills"],
        HarnessId::CustomAcp(_) => &[".agents/skills"],
        // Muse Code resolves its own skills host-side; Zuse lists none for it.
        HarnessId::Muse | HarnessId::Mock => &[],
    }
}

fn discover_at(harness: HarnessId, cwd: &Path, home: &Path) -> Result<Vec<Skill>, HarnessError> {
    let mut roots: Vec<(PathBuf, String)> = project_dirs(harness)
        .iter()
        .map(|dir| (home.join(dir), String::new()))
        .collect();
    match harness {
        HarnessId::Antigravity => {
            roots.extend(
                crate::acp::antigravity_skill_dirs()
                    .into_iter()
                    .map(|path| (path, String::new())),
            );
        }
        HarnessId::Pi => roots.push((
            std::env::var_os("PI_CODING_AGENT_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".pi/agent"))
                .join("skills"),
            String::new(),
        )),
        HarnessId::Hermes => roots.push((
            std::env::var_os("HERMES_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".hermes"))
                .join("skills"),
            String::new(),
        )),
        HarnessId::Opencode => roots.push((
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"))
                .join("opencode/skills"),
            String::new(),
        )),
        HarnessId::ClaudeCode => {
            let config = std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".claude"));
            roots.push((config.join("commands"), String::new()));
            roots.push((config.join("skills"), String::new()));
            // Only installed plugin locations; never crawl caches or marketplaces.
            if let Ok(bytes) = std::fs::read(config.join("plugins/installed_plugins.json")) {
                if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    if let Some(plugins) = value.get("plugins").and_then(|v| v.as_object()) {
                        for (id, installs) in plugins {
                            let namespace = id.split('@').next().unwrap_or(id);
                            for install in installs.as_array().into_iter().flatten() {
                                if let Some(project) =
                                    install.get("projectPath").and_then(|v| v.as_str())
                                {
                                    if !cwd.starts_with(project) {
                                        continue;
                                    }
                                }
                                if let Some(path) =
                                    install.get("installPath").and_then(|v| v.as_str())
                                {
                                    roots.push((
                                        Path::new(path).join("skills"),
                                        format!("{namespace}:"),
                                    ));
                                    roots.push((
                                        Path::new(path).join("commands"),
                                        format!("{namespace}:"),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
    // Project scope stops at the nearest worktree root; nested directories
    // override ancestors, and project skills override global skills by name.
    let mut ancestors = Vec::new();
    for dir in cwd.ancestors() {
        ancestors.push(dir);
        if dir.join(".git").exists() || dir == home {
            break;
        }
    }
    for dir in ancestors.into_iter().rev() {
        for suffix in project_dirs(harness) {
            roots.push((dir.join(suffix), String::new()));
        }
    }
    let mut found = BTreeMap::new();
    let mut remaining = MAX_DISCOVERY_ENTRIES;
    // Spend the bounded scan on the highest-priority roots first. A large
    // global installation must not hide the current project's skills.
    for (root, namespace) in roots.into_iter().rev() {
        if remaining == 0 {
            break;
        }
        let mut candidates = BTreeMap::new();
        scan_root(&root, &namespace, harness, &mut candidates, &mut remaining)?;
        for (name, skill) in candidates {
            found.entry(name).or_insert(skill);
        }
    }
    Ok(found.into_values().collect())
}

fn scan_root(
    root: &Path,
    namespace: &str,
    harness: HarnessId,
    found: &mut BTreeMap<String, Skill>,
    remaining: &mut usize,
) -> Result<(), HarnessError> {
    let mut pending = vec![(root.to_path_buf(), 0usize)];
    let mut seen = HashSet::new();
    while let Some((dir, depth)) = pending.pop() {
        if *remaining == 0 {
            break;
        }
        if depth > 12 {
            continue;
        }
        let canonical = match std::fs::canonicalize(&dir) {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                tracing::warn!(path = %dir.display(), %error, "skipping inaccessible skill directory");
                continue;
            }
        };
        if !seen.insert(canonical) {
            continue;
        }
        let children = match std::fs::read_dir(&dir) {
            Ok(children) => children,
            Err(error) => {
                tracing::warn!(path = %dir.display(), %error, "skipping unreadable skill directory");
                continue;
            }
        };
        let mut children: Vec<_> = children
            // Charge directory entries before filtering, allocation and sorting.
            // Failed entries also consume work; all roots share this budget.
            .take(*remaining)
            .inspect(|_| *remaining -= 1)
            .filter_map(|entry| match entry {
                Ok(entry) => Some(entry),
                Err(error) => {
                    tracing::warn!(path = %dir.display(), %error, "skipping unreadable skill directory entry");
                    None
                }
            })
            .collect();
        children.sort_by_key(|entry| entry.file_name());
        for entry in children {
            let path = entry.path();
            if path.is_dir() {
                pending.push((path, depth + 1));
                continue;
            }
            let legacy_commands = root.file_name().is_some_and(|name| name == "commands");
            let flat = legacy_commands
                || (matches!(harness, HarnessId::Opencode | HarnessId::Pi) && depth == 0);
            if entry.file_name() != "SKILL.md"
                && !(flat && path.extension().is_some_and(|ext| ext == "md"))
            {
                continue;
            }
            // One stale symlink or unreadable file must not discard the rest
            // of the global and project catalog.
            let skill = match read_skill(&path) {
                Ok(skill) => skill,
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "skipping unreadable skill");
                    continue;
                }
            };
            if let Some(mut skill) = skill {
                if legacy_commands {
                    let relative = path.strip_prefix(root).unwrap().with_extension("");
                    skill.name = relative.to_string_lossy().replace(['/', '\\'], ":");
                }
                skill.name = format!("{namespace}{}", skill.name);
                if zuse_protocol::invocation::valid_invocation_name(&skill.name) {
                    found.insert(skill.name.clone(), skill);
                }
            }
        }
    }
    Ok(())
}

fn read_skill(path: &Path) -> Result<Option<Skill>, HarnessError> {
    use std::io::Read;
    // Keep regular-file symlinks working, but never open known devices/pipes.
    if !std::fs::metadata(path)?.is_file() {
        return Ok(None);
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A regular file can be replaced with a FIFO after the metadata check.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Ok(None);
    }
    // Bound reads even if the file grows between metadata and read.
    let mut bytes = Vec::new();
    file.take(256 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 256 * 1024 {
        return Ok(None);
    }
    // A malformed skill must not hide every other completion. Decode only
    // after checking the byte bound, which can end inside a UTF-8 character.
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(None);
    };
    let mut lines = text.lines();
    let metadata = if lines.next().is_some_and(|line| line.trim() == "---") {
        let mut yaml = String::new();
        let mut closed = false;
        for line in lines {
            if line.trim() == "---" {
                closed = true;
                break;
            }
            yaml.push_str(line);
            yaml.push('\n');
        }
        if !closed {
            return Ok(None);
        }
        match serde_yaml_ng::from_str::<serde_json::Value>(&yaml) {
            Ok(value) => value,
            Err(_) => return Ok(None),
        }
    } else {
        serde_json::Value::Null
    };
    let fallback = if path.file_name().is_some_and(|name| name == "SKILL.md") {
        path.parent().and_then(Path::file_name)
    } else {
        path.file_stem()
    }
    .and_then(|name| name.to_str())
    .unwrap_or_default();
    let name = metadata
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(fallback);
    let path = path.to_string_lossy();
    if !zuse_protocol::invocation::valid_invocation_name(name)
        || !zuse_protocol::invocation::valid_skill_path(&path)
    {
        return Ok(None);
    }
    Ok(Some(Skill {
        name: name.into(),
        path: path.into_owned(),
        description: metadata
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim()
            .into(),
        enabled: metadata
            .get("user-invocable")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        command: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, body: &str) -> PathBuf {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn discovery_rejects_invalid_names_and_control_paths() {
        let temp = tempfile::tempdir().unwrap();
        for name in [
            "two words",
            " padded",
            "padded ",
            "tab\tname",
            "non\u{a0}breaking",
        ] {
            let path = write(
                temp.path(),
                "invalid/SKILL.md",
                &format!(
                    "---\nname: {}\n---\nBody",
                    serde_json::to_string(name).unwrap()
                ),
            );
            assert!(read_skill(&path).unwrap().is_none(), "{name:?}");
        }
        #[cfg(unix)]
        {
            let path = write(
                temp.path(),
                "bad\npath/SKILL.md",
                "---\nname: valid\n---\nBody",
            );
            assert!(read_skill(&path).unwrap().is_none());
        }
        let path = write(
            temp.path(),
            "é skill/SKILL.md",
            "---\nname: '审查[ui]`'\n---\nBody",
        );
        let skill = read_skill(&path).unwrap().unwrap();
        assert_eq!(skill.name, "审查[ui]`");
        assert_eq!(skill.path, path.to_str().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_skill_directories_are_supported_without_following_cycles() {
        let temp = tempfile::tempdir().unwrap();
        let path = write(
            temp.path(),
            "source/review/SKILL.md",
            "---\nname: review\n---\nBody",
        );
        let root = temp.path().join("skills");
        std::fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(path.parent().unwrap(), root.join("review")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("cycle")).unwrap();
        let mut found = BTreeMap::new();
        let mut remaining = MAX_DISCOVERY_ENTRIES;
        scan_root(
            &root,
            "plugin:",
            HarnessId::ClaudeCode,
            &mut found,
            &mut remaining,
        )
        .unwrap();
        assert_eq!(found.len(), 1);
        assert!(found.contains_key("plugin:review"));
    }
}
