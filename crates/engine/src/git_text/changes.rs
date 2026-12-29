//! What a diff says, cut to a size a small model reads quickly. Changed files
//! are named, up to a limit. Lockfiles, generated and binary files are only named, and
//! files that hold secrets never leave this computer.
use std::collections::HashSet;
use std::path::Path;

use crate::EngineError;
use crate::git_workspace::git;

const PATCH_MAX: usize = 40_000;
const FILES_MAX: usize = 200;
/// Git takes the files to show as arguments, which Windows caps at 32 KiB.
const PATHS_MAX: usize = 16 * 1024;
/// Longer lines are minified code or data.
const LINE_MAX: usize = 400;

#[derive(Debug, Default)]
pub(super) struct Changes {
    /// One line per file, with its size.
    pub files: String,
    pub patch: String,
}

struct File {
    path: String,
    /// Where a renamed file was.
    old: Option<String>,
    /// Lines added and removed; `None` for a binary file.
    lines: Option<(u32, u32)>,
}

/// The changes `git diff <range>` shows, or `None` when there are none.
pub(super) async fn read(root: &Path, range: &[&str]) -> Result<Option<Changes>, EngineError> {
    let stat = ["diff", "--numstat", "-z", "--find-renames"];
    let stat = [&stat[..], range, &["--"]].concat();
    let (stat, _) = git(root, &stat, &[]).await?;
    let files = parse_numstat(&String::from_utf8_lossy(&stat));
    if files.is_empty() {
        return Ok(None);
    }
    let marked = marked_generated(root, &files).await;
    let mut list = String::new();
    let mut paths: Vec<&str> = Vec::new();
    let mut hidden: HashSet<&str> = HashSet::new();
    let mut room = PATHS_MAX;
    for (index, file) in files.iter().enumerate() {
        let left_out = left_out(file, &marked);
        if left_out.is_none() {
            let names = file.old.iter().chain([&file.path]);
            let size: usize = names.clone().map(|name| name.len() + 1).sum();
            if size <= room {
                room -= size;
                paths.extend(names.map(String::as_str));
            }
        } else {
            let names = file.old.iter().chain([&file.path]);
            hidden.extend(names.flat_map(|name| folders(name)));
        }
        if index < FILES_MAX {
            list.push_str(&file.line(left_out));
        }
    }
    // Git takes a path for the folder of that name too. Where a file became a
    // folder, asking for the file must not show what the folder hides.
    paths.retain(|path| !hidden.contains(path));
    if let Some(more) = files.len().checked_sub(FILES_MAX).filter(|more| *more > 0) {
        list.push_str(&format!("and {more} more files\n"));
    }
    let patch = if paths.is_empty() {
        String::new()
    } else {
        // Fixed prefixes and no drivers: the user's Git settings must not
        // change what is read, or run anything.
        let diff = [
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--submodule=short",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--find-renames",
            "--unified=3",
        ];
        let args = [&diff[..], range, &["--"], &paths].concat();
        let (patch, _) = git(root, &args, &[]).await?;
        fit(&String::from_utf8_lossy(&patch), PATCH_MAX)
    };
    Ok(Some(Changes { files: list, patch }))
}

impl File {
    fn line(&self, note: Option<&str>) -> String {
        let from = self.old.as_ref().map(|old| format!("{old} -> "));
        let lines = self
            .lines
            .map(|(added, removed)| format!(" +{added} -{removed}"));
        let note = note.map(|note| format!(" ({note})"));
        format!(
            "{}{}{}{}\n",
            from.unwrap_or_default(),
            self.path,
            lines.unwrap_or_default(),
            note.unwrap_or_default()
        )
    }
}

/// `added\tremoved\tpath\0`, or `added\tremoved\t\0old\0new\0` for a rename.
fn parse_numstat(output: &str) -> Vec<File> {
    let mut parts = output.split('\0');
    let mut files = Vec::new();
    while let Some(entry) = parts.next() {
        let mut fields = entry.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let (old, path) = if path.is_empty() {
            let old = parts.next().map(str::to_owned);
            let Some(new) = parts.next() else { break };
            (old, new)
        } else {
            (None, path)
        };
        files.push(File {
            path: path.to_owned(),
            old,
            lines: added.parse().ok().zip(removed.parse().ok()),
        });
    }
    files
}

/// Files the repository itself marks `linguist-generated`.
async fn marked_generated(root: &Path, files: &[File]) -> HashSet<String> {
    let input: Vec<u8> = files
        .iter()
        .flat_map(|file| file.path.bytes().chain([0]))
        .collect();
    let args = ["check-attr", "-z", "--stdin", "linguist-generated"];
    let Ok((output, _)) = git(root, &args, &input).await else {
        return HashSet::new();
    };
    let output = String::from_utf8_lossy(&output);
    let fields: Vec<&str> = output.split('\0').collect();
    fields
        .chunks_exact(3)
        .filter(|entry| matches!(entry[2], "set" | "true"))
        .map(|entry| entry[0].to_owned())
        .collect()
}

/// Why a file is named but not shown.
fn left_out(file: &File, marked: &HashSet<String>) -> Option<&'static str> {
    if holds_secrets(&file.path) || file.old.as_deref().is_some_and(holds_secrets) {
        Some("private, not shown")
    } else if file.lines.is_none() {
        Some("binary")
    } else if is_lockfile(&file.path) {
        Some("lockfile")
    } else if marked.contains(&file.path) || is_generated(&file.path) {
        Some("generated")
    } else {
        None
    }
}

/// `a/b` and `a` for `a/b/c`.
fn folders(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(end, _)| &path[..end])
}

fn split(path: &str) -> (String, String) {
    let path = path.to_ascii_lowercase();
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
    (format!("/{folder}/"), name.to_owned())
}

fn holds_secrets(path: &str) -> bool {
    let (folder, name) = split(path);
    let example = [".example", ".sample", ".template", ".dist"];
    if example.iter().any(|end| name.ends_with(end)) {
        return false;
    }
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    let stem = name.split('.').next().unwrap_or_default();
    ["/.ssh/", "/.aws/", "/.gnupg/", "/.kube/"]
        .iter()
        .any(|private| folder.contains(private))
        || name.starts_with(".env")
        || matches!(
            extension,
            "env"
                | "pem"
                | "key"
                | "p12"
                | "pfx"
                | "p8"
                | "jks"
                | "keystore"
                | "ppk"
                | "kdbx"
                | "tfvars"
                | "tfstate"
        )
        || matches!(
            name.as_str(),
            ".npmrc"
                | ".pypirc"
                | ".netrc"
                | "_netrc"
                | ".pgpass"
                | ".htpasswd"
                | ".dockercfg"
                | ".git-credentials"
                | "kubeconfig"
        )
        || matches!(stem, "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519")
        || (matches!(stem, "secret" | "secrets" | "credential" | "credentials")
            || name.starts_with("service-account"))
            && matches!(
                extension,
                "" | "json"
                    | "yml"
                    | "yaml"
                    | "toml"
                    | "ini"
                    | "txt"
                    | "xml"
                    | "properties"
                    | "credentials"
                    | "secrets"
                    | "enc"
            )
}

fn is_lockfile(path: &str) -> bool {
    let (_, name) = split(path);
    name.ends_with(".lock")
        || matches!(
            name.as_str(),
            "package-lock.json"
                | "npm-shrinkwrap.json"
                | "pnpm-lock.yaml"
                | "bun.lockb"
                | "go.sum"
                | "packages.lock.json"
                | "package.resolved"
                | "gradle.lockfile"
                | ".terraform.lock.hcl"
        )
}

fn is_generated(path: &str) -> bool {
    let (folder, name) = split(path);
    [
        "/node_modules/",
        "/vendor/",
        "/dist/",
        "/__generated__/",
        "/__snapshots__/",
    ]
    .iter()
    .any(|generated| folder.contains(generated))
        || [
            ".min.js", ".min.css", ".map", ".snap", ".pb.go", "_pb2.py", ".g.dart",
        ]
        .iter()
        .any(|end| name.ends_with(end))
        || name.contains(".generated.")
}

/// A patch in at most about `max` characters. Small files stay whole and big
/// ones share what is left, so one large file never hides the others.
fn fit(patch: &str, max: usize) -> String {
    let files: Vec<String> = split_files(patch)
        .into_iter()
        .filter(|file| !(file.contains("-----BEGIN") && file.contains("PRIVATE KEY")))
        .map(|file| {
            file.lines()
                .map(|line| match line.char_indices().nth(LINE_MAX) {
                    Some((end, _)) => format!("{}…\n", &line[..end]),
                    None => format!("{line}\n"),
                })
                .collect()
        })
        .collect();
    let share = share(files.iter().map(String::len).collect(), max);
    let fitted: String = files.iter().map(|file| head(file, share)).collect();
    zuse_providers::redact::redact_keys(&fitted)
}

/// The text of each file. Every line of a patch's content starts with a
/// marker, so this header can't be faked by what a file contains.
fn split_files(patch: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = patch
        .match_indices("\ndiff --git ")
        .map(|(at, _)| at + 1)
        .collect();
    if patch.starts_with("diff --git ") {
        starts.insert(0, 0);
    }
    let ends = starts.iter().skip(1).copied().chain([patch.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(start, end)| &patch[*start..end])
        .collect()
}

/// How much each text may keep so that all of them fit `max` together.
fn share(mut sizes: Vec<usize>, max: usize) -> usize {
    sizes.sort_unstable();
    let mut left = max;
    for (index, size) in sizes.iter().enumerate() {
        let fair = left / (sizes.len() - index);
        if *size > fair {
            return fair;
        }
        left -= size;
    }
    max
}

/// The first whole lines of `text` within `max`, saying how many are missing.
fn head(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut kept = 0;
    let mut dropped = 0;
    for line in text.split_inclusive('\n') {
        if dropped == 0 && kept + line.len() <= max {
            kept += line.len();
        } else {
            dropped += 1;
        }
    }
    format!("{}[{dropped} more lines]\n", &text[..kept])
}

#[cfg(test)]
mod tests;
