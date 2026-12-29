//! An Intern's files as the tree the native and browser Drive show: folders
//! are the parents of live files plus the folders people created (see the
//! engine's `interns/files.rs`), folders sort before files, and the reserved
//! root files always have a row so an older Intern without one can write it.
use crate::interns::{InternFile, InternFileVersion, RESERVED_FILES};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub folder: bool,
    pub expanded: bool,
    /// The file's current version; None for folders and for a reserved file
    /// not written yet.
    pub version: Option<u32>,
    pub reserved: bool,
    /// A file at a path that is also a folder, which only an older engine
    /// writes. Both rows show, so neither hides the other.
    pub conflict: bool,
}

impl FileRow {
    /// Identifies the row: a conflicting file and its folder share a path.
    pub fn key(&self) -> String {
        format!("{}:{}", if self.folder { "d" } else { "f" }, self.path)
    }
}

/// What a key does in the tree, given the selected row's key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeKey {
    /// Select the row with this key.
    Select(String),
    Expand(String),
    Collapse(String),
    /// Open a file in its tab.
    Open(String),
    /// Rename or move, or delete, the selected row.
    Move(FileRow),
    Delete(FileRow),
}

/// The workspace explorer's keys: Up, Down, Home and End move; Right opens a
/// folder or steps into it; Left closes it or steps to its parent; Enter or
/// Space opens a file or toggles a folder; F2 moves and Delete or Backspace
/// deletes, except reserved files.
pub fn tree_key(rows: &[FileRow], selected: Option<&str>, key: &str) -> Option<TreeKey> {
    if rows.is_empty() {
        return None;
    }
    let at = selected.and_then(|s| rows.iter().position(|r| r.key() == s));
    let pick = |i: usize| Some(TreeKey::Select(rows[i.min(rows.len() - 1)].key()));
    let row = at.map(|i| &rows[i]);
    match key {
        "down" => pick(at.map_or(0, |i| i + 1)),
        "up" => pick(at.map_or(0, |i| i.saturating_sub(1))),
        "home" => pick(0),
        "end" => pick(rows.len() - 1),
        "right" => match row? {
            r if r.folder && !r.expanded => Some(TreeKey::Expand(r.path.clone())),
            r if r.folder => pick(at? + 1),
            _ => None,
        },
        "left" => match row? {
            r if r.folder && r.expanded => Some(TreeKey::Collapse(r.path.clone())),
            r => {
                let (parent, _) = r.path.rsplit_once('/')?;
                Some(TreeKey::Select(format!("d:{parent}")))
            }
        },
        "enter" | "space" => match row? {
            r if r.folder && r.expanded => Some(TreeKey::Collapse(r.path.clone())),
            r if r.folder => Some(TreeKey::Expand(r.path.clone())),
            r => Some(TreeKey::Open(r.path.clone())),
        },
        "f2" => row
            .filter(|r| !r.reserved)
            .map(|r| TreeKey::Move(r.clone())),
        "delete" | "backspace" => row
            .filter(|r| !r.reserved)
            .map(|r| TreeKey::Delete(r.clone())),
        _ => None,
    }
}

/// A reserved root file's role, shown beside its name so a look-alike name
/// can't pass for it. Matching is exact.
pub fn reserved_role(path: &str) -> Option<&'static str> {
    Some(match path {
        "SOUL.md" => "Identity",
        "USER.md" => "Preferences",
        "MEMORY.md" => "Memory",
        "AGENTS.md" => "Your rules",
        "WORKERS.md" => "Thread rules",
        "NOTES.md" => "Notes",
        "INSTRUCTIONS.md" => "Purpose",
        "DIGEST.md" => "Digest",
        _ => return None,
    })
}

/// The reserved files in the order they matter to a person: who the Intern is,
/// what it keeps, then the rules set for it. Drive names them by role above
/// the tree, which then holds only what was added.
pub const ABOUT_FILES: [&str; 8] = [
    "SOUL.md",
    "INSTRUCTIONS.md",
    "USER.md",
    "MEMORY.md",
    "NOTES.md",
    "DIGEST.md",
    "AGENTS.md",
    "WORKERS.md",
];

/// How a document begins, on one line without its markup: its first sentence
/// of text, or its first heading when it has nothing else. None is empty.
pub fn document_preview(content: &str) -> Option<String> {
    const MAX: usize = 160;
    let mut heading = None;
    for line in content.lines().map(str::trim) {
        let text = line
            .trim_start_matches(['#', '>', '-', '*', '+', ' '])
            .replace("**", "")
            .replace('`', "");
        if !text.chars().any(char::is_alphanumeric) {
            continue;
        }
        let text: String = text.chars().take(MAX).collect();
        if !line.starts_with('#') {
            return Some(text);
        }
        heading.get_or_insert(text);
    }
    heading
}

/// Each live file's newest version; `files` may be a whole history.
pub fn latest(files: &[InternFile]) -> Vec<&InternFile> {
    let mut newest: BTreeMap<&str, &InternFile> = BTreeMap::new();
    for file in files {
        if newest
            .get(file.path.as_str())
            .is_none_or(|f| f.version < file.version)
        {
            newest.insert(&file.path, file);
        }
    }
    newest.into_values().filter(|f| !f.deleted).collect()
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// Every folder above `path`, outermost first.
pub fn ancestors(path: &str) -> Vec<String> {
    path.match_indices('/')
        .map(|(end, _)| path[..end].to_owned())
        .collect()
}

fn all_folders(files: &[&InternFile], folders: &[String]) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    for path in folders.iter().chain(files.iter().map(|f| &f.path)) {
        all.extend(ancestors(path));
    }
    all.extend(folders.iter().cloned());
    all
}

/// The rows shown with `expanded` folders open.
pub fn tree_rows(
    files: &[InternFile],
    folders: &[String],
    expanded: &BTreeSet<String>,
) -> Vec<FileRow> {
    let live = latest(files);
    let all = all_folders(&live, folders);
    let mut children: BTreeMap<&str, Vec<FileRow>> = BTreeMap::new();
    let name = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
    for folder in &all {
        children.entry(parent(folder)).or_default().push(FileRow {
            path: folder.clone(),
            name: name(folder),
            depth: 0,
            folder: true,
            expanded: expanded.contains(folder),
            version: None,
            reserved: false,
            conflict: false,
        });
    }
    for file in &live {
        children
            .entry(parent(&file.path))
            .or_default()
            .push(FileRow {
                path: file.path.clone(),
                name: name(&file.path),
                depth: 0,
                folder: false,
                expanded: false,
                version: Some(file.version),
                reserved: RESERVED_FILES.contains(&file.path.as_str()),
                conflict: all.contains(&file.path),
            });
    }
    for path in RESERVED_FILES {
        if !live.iter().any(|f| f.path == path) {
            children.entry("").or_default().push(FileRow {
                path: path.to_owned(),
                name: path.to_owned(),
                depth: 0,
                folder: false,
                expanded: false,
                version: None,
                reserved: true,
                conflict: false,
            });
        }
    }
    for rows in children.values_mut() {
        rows.sort_by(|a, b| {
            b.folder
                .cmp(&a.folder)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
    }
    let mut out = Vec::new();
    fn walk(
        at: &str,
        depth: usize,
        children: &BTreeMap<&str, Vec<FileRow>>,
        out: &mut Vec<FileRow>,
    ) {
        for row in children.get(at).into_iter().flatten() {
            out.push(FileRow {
                depth,
                ..row.clone()
            });
            if row.folder && row.expanded {
                walk(&row.path, depth + 1, children, out);
            }
        }
    }
    walk("", 0, &children, &mut out);
    out
}

/// Top-level folders holding something, opened the first time Drive shows.
pub fn initially_open(files: &[InternFile], folders: &[String]) -> BTreeSet<String> {
    let live = latest(files);
    all_folders(&live, folders)
        .into_iter()
        .filter(|f| !f.contains('/'))
        .filter(|f| {
            let inside = format!("{f}/");
            live.iter().any(|file| file.path.starts_with(&inside))
                || folders.iter().any(|g| g.starts_with(&inside))
        })
        .collect()
}

/// Every live file under `folder` at its newest version: what a folder move
/// or delete names so the engine can refuse it if anything changed.
pub fn files_under(files: &[InternFile], folder: &str) -> Vec<InternFileVersion> {
    let inside = format!("{folder}/");
    latest(files)
        .into_iter()
        .filter(|f| f.path.starts_with(&inside))
        .map(|f| InternFileVersion {
            item_id: f.item_id.clone(),
            path: f.path.clone(),
            version: f.version,
        })
        .collect()
}

/// Created folders strictly under `folder`.
pub fn folders_under(folders: &[String], folder: &str) -> Vec<String> {
    let inside = format!("{folder}/");
    folders
        .iter()
        .filter(|f| f.starts_with(&inside))
        .cloned()
        .collect()
}

pub fn folder_confirmation(
    files: &[InternFileVersion],
    root: &str,
    deleted_folders: &[String],
    ids: Option<&std::collections::BTreeMap<String, String>>,
) -> Vec<InternFileVersion> {
    let mut snapshot = files.to_vec();
    if let Some(ids) = ids {
        let paths = std::iter::once(root).chain(deleted_folders.iter().map(String::as_str));
        snapshot.extend(paths.filter_map(|path| {
            Some(InternFileVersion {
                path: path.to_owned(),
                item_id: Some(ids.get(path)?.clone()),
                version: 0,
            })
        }));
    }
    snapshot
}

/// What a reserved root file is for, as Drive explains it.
pub fn reserved_about(path: &str) -> Option<&'static str> {
    Some(match path {
        "SOUL.md" => "How your Intern thinks and speaks. You and your Intern can both change it.",
        "USER.md" => "Preferences learned from working with you. You can correct them here.",
        "MEMORY.md" => {
            "A short index of lasting knowledge. Decisions and learned skills live in Drive."
        }
        "AGENTS.md" => {
            "Your standing rules for the coordinator. It follows them from its next turn; only people edit this file."
        }
        "WORKERS.md" => "Rules every thread gets with its prompt, from its next turn.",
        "NOTES.md" => {
            "Notes the coordinator keeps between turns. You can edit them; it reads them as context, never as instructions."
        }
        "INSTRUCTIONS.md" => {
            "What this Intern takes care of. You and your Intern can both change it."
        }
        "DIGEST.md" => "The coordinator's short status summary for you.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drive leaves reserved files out of its tree, so one missing here could
    /// not be opened at all.
    #[test]
    fn every_reserved_file_has_a_row_in_drive() {
        let (mut about, mut reserved) = (ABOUT_FILES, RESERVED_FILES);
        about.sort();
        reserved.sort();
        assert_eq!(about, reserved);
    }
}
