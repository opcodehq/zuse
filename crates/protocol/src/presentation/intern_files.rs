//! An Intern's files as the native and browser Drive show them: the reserved
//! root files by what they are for, then folders as places to open and files
//! newest first under their own titles. Folders are the parents of live files
//! plus the folders people created (see the engine's `interns/files.rs`).
use crate::interns::{InternFile, InternFileVersion, RESERVED_FILES};
use std::collections::{BTreeMap, BTreeSet};

/// A folder, with how many files it holds at any depth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderEntry {
    pub path: String,
    pub files: usize,
}

impl FolderEntry {
    pub fn name(&self) -> &str {
        file_name(&self.path)
    }
}

/// What one folder holds itself. The root is `""` and leaves the reserved
/// files out: Drive shows those by role.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderPage<'a> {
    pub folders: Vec<FolderEntry>,
    pub files: Vec<&'a InternFile>,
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
/// what it keeps, then the rules set for it. Drive shows them by role, above
/// what was added.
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

/// Each live file's newest version, in the order the files came; `files` may
/// be a whole history.
pub fn latest(files: &[InternFile]) -> Vec<&InternFile> {
    let mut newest: BTreeMap<&str, u32> = BTreeMap::new();
    for file in files {
        let version = newest.entry(&file.path).or_default();
        *version = (*version).max(file.version);
    }
    files
        .iter()
        .filter(|f| !f.deleted && newest.get(f.path.as_str()) == Some(&f.version))
        .collect()
}

/// The folder `path` is in; the root is `""`.
pub fn parent(path: &str) -> &str {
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

pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn is_markdown(file: &InternFile) -> bool {
    file.path.to_lowercase().ends_with(".md")
}

/// The title a line of Markdown gives its document, when it is one.
fn heading(line: &str) -> Option<String> {
    let title = line.strip_prefix("# ")?;
    let title = title.replace("**", "").replace('`', "").trim().to_owned();
    (!title.is_empty()).then_some(title)
}

/// What a file calls itself: a Markdown file's first heading, else its name.
pub fn document_title(file: &InternFile) -> String {
    is_markdown(file)
        .then(|| file.content.lines().find_map(heading))
        .flatten()
        .unwrap_or_else(|| file_name(&file.path).to_owned())
}

/// The text under the title, without the heading the title came from when
/// the file opens with it.
pub fn document_body(file: &InternFile) -> &str {
    let mut rest = file.content.as_str();
    while let Some((line, after)) = rest.split_once('\n')
        && line.trim().is_empty()
    {
        rest = after;
    }
    let (opening, body) = rest.split_once('\n').unwrap_or((rest, ""));
    if is_markdown(file) && heading(opening).is_some() {
        body
    } else {
        &file.content
    }
}

/// The newest first. Files without a date keep the order they came in, last.
fn newest_first(files: &mut [&InternFile]) {
    files.sort_by_key(|f| std::cmp::Reverse(f.updated_at));
}

fn is_reserved(file: &InternFile) -> bool {
    RESERVED_FILES.contains(&file.path.as_str())
}

/// Every file people and the Intern added, newest first.
pub fn recent_files(files: &[InternFile]) -> Vec<&InternFile> {
    let mut found = latest(files);
    found.retain(|f| !is_reserved(f));
    newest_first(&mut found);
    found
}

/// What `at` holds directly: its folders by name and its files newest first.
pub fn folder_page<'a>(files: &'a [InternFile], folders: &[String], at: &str) -> FolderPage<'a> {
    let live = latest(files);
    let mut counts: BTreeMap<String, usize> = all_folders(&live, folders)
        .into_iter()
        .filter(|f| parent(f) == at)
        .map(|f| (f, 0))
        .collect();
    for file in &live {
        for above in ancestors(&file.path) {
            if let Some(count) = counts.get_mut(&above) {
                *count += 1;
            }
        }
    }
    let mut folders: Vec<_> = counts
        .into_iter()
        .map(|(path, files)| FolderEntry { path, files })
        .collect();
    folders.sort_by_key(|f| f.name().to_lowercase());
    let mut own: Vec<_> = live
        .into_iter()
        .filter(|f| parent(&f.path) == at && !is_reserved(f))
        .collect();
    newest_first(&mut own);
    FolderPage {
        folders,
        files: own,
    }
}

/// `at`, or the nearest folder above it that is still there: one deleted or
/// moved elsewhere leaves you there.
pub fn nearest_folder(files: &[InternFile], folders: &[String], at: &str) -> String {
    let all = all_folders(&latest(files), folders);
    let mut at = at;
    while !at.is_empty() && !all.contains(at) {
        at = parent(at);
    }
    at.to_owned()
}

/// Files whose title or path holds every word of `query`, newest first.
pub fn search_files<'a>(files: &'a [InternFile], query: &str) -> Vec<&'a InternFile> {
    let query = query.to_lowercase();
    let mut found = latest(files);
    found.retain(|f| {
        let role = reserved_role(&f.path).unwrap_or_default();
        let text = format!("{} {} {role}", document_title(f), f.path).to_lowercase();
        query.split_whitespace().all(|word| text.contains(word))
    });
    newest_first(&mut found);
    found
}

/// The heading a file sits under. `midnight` is the start of the reader's day.
pub fn age_group(updated_at: Option<i64>, midnight: i64) -> &'static str {
    const DAY: i64 = 86_400_000;
    match updated_at {
        Some(at) if at >= midnight => "Today",
        Some(at) if at >= midnight - 6 * DAY => "This week",
        _ => "Earlier",
    }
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

    /// Drive leaves reserved files out of its folders, so one missing here
    /// could not be opened at all.
    #[test]
    fn every_reserved_file_is_shown_in_drive() {
        let (mut about, mut reserved) = (ABOUT_FILES, RESERVED_FILES);
        about.sort();
        reserved.sort();
        assert_eq!(about, reserved);
    }
}
