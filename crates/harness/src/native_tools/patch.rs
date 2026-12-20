//! Multi-file Codex-compatible `apply_patch` parser and atomic checkout applicator.
use super::{
    error,
    files::{CheckoutFiles, MAX_FILE, check, digest},
};
use crate::Error;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

const BEGIN_PATCH: &str = "*** Begin Patch";
const END_PATCH: &str = "*** End Patch";
const ADD_FILE: &str = "*** Add File: ";
const UPDATE_FILE: &str = "*** Update File: ";
const DELETE_FILE: &str = "*** Delete File: ";
const MOVE_TO: &str = "*** Move to: ";
const END_OF_FILE: &str = "*** End of File";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Op {
    Add {
        path: String,
        content: String,
    },
    Delete {
        path: String,
    },
    Update {
        path: String,
        move_to: Option<String>,
        hunks: Vec<Hunk>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Hunk {
    pub context: Option<String>,
    pub lines: Vec<HunkLine>,
    pub eof: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HunkLine {
    Context(String),
    Remove(String),
    Add(String),
}

/// Extract every raw path referenced by a patch before execution so permission
/// and sensitive-path checks cover all targets up front.
pub(super) fn referenced_paths(patch: &str) -> Result<Vec<String>, Error> {
    let ops = parse(patch)?;
    let mut paths = Vec::new();
    for op in ops {
        match op {
            Op::Add { path, .. } | Op::Delete { path } => paths.push(path),
            Op::Update { path, move_to, .. } => {
                paths.push(path);
                if let Some(dest) = move_to {
                    paths.push(dest);
                }
            }
        }
    }
    Ok(paths)
}

pub(super) fn parse(patch: &str) -> Result<Vec<Op>, Error> {
    parse_normalized(&patch.replace("\r\n", "\n"))
}

fn parse_normalized(normalized: &str) -> Result<Vec<Op>, Error> {
    let lines: Vec<&str> = normalized.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.trim() == BEGIN_PATCH)
        .ok_or_else(|| error("Patch must start with '*** Begin Patch'"))?;
    let end = lines[start + 1..]
        .iter()
        .position(|line| line.trim() == END_PATCH)
        .map(|offset| start + 1 + offset)
        .ok_or_else(|| error("Patch must end with '*** End Patch'"))?;

    let mut ops = Vec::new();
    let mut i = start + 1;
    while i < end {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        if let Some(path) = line.strip_prefix(ADD_FILE) {
            let path = clean_path(path)?;
            i += 1;
            let mut added = Vec::new();
            while i < end && !is_file_header(lines[i]) {
                let body = lines[i].strip_prefix('+').ok_or_else(|| {
                    error(&format!(
                        "Add File '{path}' lines must start with '+' (got: {:?})",
                        lines[i]
                    ))
                })?;
                added.push(body);
                i += 1;
            }
            let mut content = added.join("\n");
            if !added.is_empty() {
                content.push('\n');
            }
            ops.push(Op::Add { path, content });
        } else if let Some(path) = line.strip_prefix(DELETE_FILE) {
            let path = clean_path(path)?;
            i += 1;
            ops.push(Op::Delete { path });
        } else if let Some(path) = line.strip_prefix(UPDATE_FILE) {
            let path = clean_path(path)?;
            i += 1;
            let mut move_to = None;
            if i < end
                && let Some(dest) = lines[i].strip_prefix(MOVE_TO)
            {
                move_to = Some(clean_path(dest)?);
                i += 1;
            }
            let mut hunks = Vec::new();
            while i < end && !is_file_header(lines[i]) {
                let header = lines[i];
                if !header.starts_with("@@") {
                    return Err(error(&format!(
                        "Update File '{path}' expected '@@' hunk header (got: {header:?})"
                    )));
                }
                let context = header
                    .strip_prefix("@@")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                i += 1;
                let mut hunk_lines = Vec::new();
                let mut eof = false;
                while i < end && !is_file_header(lines[i]) && !lines[i].starts_with("@@") {
                    let current = lines[i];
                    if current.trim() == END_OF_FILE {
                        eof = true;
                        i += 1;
                        break;
                    }
                    if let Some(rest) = current.strip_prefix(' ') {
                        hunk_lines.push(HunkLine::Context(rest.to_owned()));
                    } else if let Some(rest) = current.strip_prefix('-') {
                        hunk_lines.push(HunkLine::Remove(rest.to_owned()));
                    } else if let Some(rest) = current.strip_prefix('+') {
                        hunk_lines.push(HunkLine::Add(rest.to_owned()));
                    } else if current.is_empty() {
                        hunk_lines.push(HunkLine::Context(String::new()));
                    } else {
                        return Err(error(&format!(
                            "Invalid hunk line in '{path}' (expected ' ', '-', or '+'): {current:?}"
                        )));
                    }
                    i += 1;
                }
                if hunk_lines.is_empty() {
                    return Err(error(&format!("Empty hunk in Update File '{path}'")));
                }
                hunks.push(Hunk {
                    context,
                    lines: hunk_lines,
                    eof,
                });
            }
            if hunks.is_empty() && move_to.is_none() {
                return Err(error(&format!(
                    "Update File '{path}' has no hunks and no Move to target"
                )));
            }
            ops.push(Op::Update {
                path,
                move_to,
                hunks,
            });
        } else {
            return Err(error(&format!("Unexpected patch directive: {line:?}")));
        }
    }
    if ops.is_empty() {
        return Err(error("Patch contains no file operations"));
    }
    Ok(ops)
}

fn is_file_header(line: &str) -> bool {
    line.starts_with(ADD_FILE) || line.starts_with(UPDATE_FILE) || line.starts_with(DELETE_FILE)
}

fn clean_path(raw: &str) -> Result<String, Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return Err(error("Invalid file path in patch"));
    }
    Ok(trimmed.to_owned())
}

fn apply_hunks(original: &str, hunks: &[Hunk], path_label: &str) -> Result<String, Error> {
    let had_trailing_newline = original.ends_with('\n');
    let mut file_lines: Vec<String> = if original.is_empty() {
        Vec::new()
    } else {
        original
            .strip_suffix('\n')
            .unwrap_or(original)
            .split('\n')
            .map(str::to_owned)
            .collect()
    };

    let mut search_from = 0usize;
    for (hunk_idx, hunk) in hunks.iter().enumerate() {
        let old_pattern: Vec<&str> = hunk
            .lines
            .iter()
            .filter_map(|line| match line {
                HunkLine::Context(s) | HunkLine::Remove(s) => Some(s.as_str()),
                HunkLine::Add(_) => None,
            })
            .collect();
        let new_replacement: Vec<String> = hunk
            .lines
            .iter()
            .filter_map(|line| match line {
                HunkLine::Context(s) | HunkLine::Add(s) => Some(s.clone()),
                HunkLine::Remove(_) => None,
            })
            .collect();

        // Optional context anchor (e.g. `@@ fn foo()`) narrows the starting line.
        let anchor_start = if let Some(ctx) = &hunk.context {
            find_context_line(&file_lines, ctx, search_from).unwrap_or(search_from)
        } else {
            search_from
        };

        let pos = if old_pattern.is_empty() {
            if hunk.eof {
                file_lines.len()
            } else {
                anchor_start.min(file_lines.len())
            }
        } else {
            find_hunk_position(&file_lines, &old_pattern, anchor_start, hunk.eof).ok_or_else(
                || {
                    error(&format!(
                        "Hunk {} in '{path_label}' did not match file contents. Read the file and retry with exact context.",
                        hunk_idx + 1
                    ))
                },
            )?
        };

        let end = pos + old_pattern.len();
        file_lines.splice(pos..end, new_replacement.clone());
        search_from = pos + new_replacement.len();
    }

    let mut result = file_lines.join("\n");
    if (had_trailing_newline || !file_lines.is_empty()) && !result.is_empty() {
        result.push('\n');
    }
    Ok(result)
}

fn find_context_line(lines: &[String], context: &str, start: usize) -> Option<usize> {
    let trimmed = context.trim();
    lines
        .iter()
        .enumerate()
        .skip(start)
        .find(|(_, line)| line.trim() == trimmed || line.contains(trimmed))
        .map(|(idx, _)| idx)
}

fn find_hunk_position(
    lines: &[String],
    pattern: &[&str],
    start: usize,
    eof: bool,
) -> Option<usize> {
    if pattern.len() > lines.len() {
        return None;
    }
    if eof {
        let eof_pos = lines.len() - pattern.len();
        if matches_at(lines, pattern, eof_pos, false) || matches_at(lines, pattern, eof_pos, true) {
            return Some(eof_pos);
        }
    }
    // Pass 1: exact match from `start` forward, then full file.
    if let Some(pos) = find_unique_or_first(lines, pattern, start, false) {
        return Some(pos);
    }
    if start > 0
        && let Some(pos) = find_unique_or_first(lines, pattern, 0, false)
    {
        return Some(pos);
    }
    // Pass 2: trailing-whitespace / trim-tolerant fallback.
    if let Some(pos) = find_unique_or_first(lines, pattern, start, true) {
        return Some(pos);
    }
    if start > 0 {
        return find_unique_or_first(lines, pattern, 0, true);
    }
    None
}

fn find_unique_or_first(
    lines: &[String],
    pattern: &[&str],
    start: usize,
    trimmed: bool,
) -> Option<usize> {
    let limit = lines.len().saturating_sub(pattern.len());
    let mut matches = (start..=limit).filter(|&i| matches_at(lines, pattern, i, trimmed));
    let first = matches.next()?;
    // If there are multiple matches in the search window, refuse ambiguous patch
    // when searching from the beginning of the file without an anchor.
    if start == 0 && matches.next().is_some() {
        return None;
    }
    Some(first)
}

fn matches_at(lines: &[String], pattern: &[&str], pos: usize, trimmed: bool) -> bool {
    pattern.iter().enumerate().all(|(offset, expected)| {
        let actual = &lines[pos + offset];
        if trimmed {
            actual.trim_end() == expected.trim_end()
        } else {
            actual == expected
        }
    })
}

enum PlannedOp {
    Add {
        path: PathBuf,
        content: String,
    },
    Delete {
        path: PathBuf,
        expected_hash: String,
    },
    Update {
        path: PathBuf,
        move_to: Option<PathBuf>,
        expected_hash: String,
        next_content: String,
    },
}

pub(super) struct PatchOutcome {
    pub summary: Value,
    pub changed: Vec<(String, String)>,
}

/// Validate every file operation in the patch before mutating disk, then apply
/// each change through CheckoutFiles' locked atomic primitives.
pub(super) fn apply(
    files: &CheckoutFiles,
    patch: &str,
    cancel: &CancellationToken,
) -> Result<PatchOutcome, Error> {
    check(cancel)?;
    let ops = parse(patch)?;
    let mut seen_targets: HashSet<PathBuf> = HashSet::new();
    let mut planned = Vec::with_capacity(ops.len());

    // Phase 1: Preflight — resolve all paths, verify checkout ownership, read
    // current files and compute every transformed body before writing anything.
    for op in ops {
        check(cancel)?;
        match op {
            Op::Add { path, content } => {
                if content.len() > MAX_FILE {
                    return Err(error(&format!("Added file '{path}' exceeds 2 MiB")));
                }
                let resolved = files.resolve(&path)?;
                if !files.in_checkout(&resolved) {
                    return Err(error("Patch paths must stay inside the checkout"));
                }
                if !seen_targets.insert(resolved.clone()) {
                    return Err(error(&format!("Duplicate patch target: {path}")));
                }
                planned.push(PlannedOp::Add {
                    path: resolved,
                    content,
                });
            }
            Op::Delete { path } => {
                let resolved = files.resolve(&path)?;
                if !files.in_checkout(&resolved) {
                    return Err(error("Patch paths must stay inside the checkout"));
                }
                if !seen_targets.insert(resolved.clone()) {
                    return Err(error(&format!("Duplicate patch target: {path}")));
                }
                let bytes = files.read(&resolved, false)?;
                planned.push(PlannedOp::Delete {
                    path: resolved,
                    expected_hash: digest(&bytes),
                });
            }
            Op::Update {
                path,
                move_to,
                hunks,
            } => {
                let resolved = files.resolve(&path)?;
                if !files.in_checkout(&resolved) {
                    return Err(error("Patch paths must stay inside the checkout"));
                }
                if !seen_targets.insert(resolved.clone()) {
                    return Err(error(&format!("Duplicate patch target: {path}")));
                }
                let dest = match move_to {
                    Some(target) => {
                        let dest_resolved = files.resolve(&target)?;
                        if !files.in_checkout(&dest_resolved) {
                            return Err(error(
                                "Patch Move to target must stay inside the checkout",
                            ));
                        }
                        if dest_resolved != resolved && !seen_targets.insert(dest_resolved.clone())
                        {
                            return Err(error(&format!("Duplicate patch target: {target}")));
                        }
                        Some(dest_resolved)
                    }
                    None => None,
                };
                let bytes = files.read(&resolved, true)?;
                let expected_hash = digest(&bytes);
                let current = std::str::from_utf8(&bytes)
                    .map_err(|_| error(&format!("File '{path}' is not UTF-8 text")))?;
                let next_content = if hunks.is_empty() {
                    current.to_owned()
                } else {
                    apply_hunks(current, &hunks, &path)?
                };
                if next_content.len() > MAX_FILE {
                    return Err(error(&format!("Edited file '{path}' exceeds 2 MiB")));
                }
                planned.push(PlannedOp::Update {
                    path: resolved,
                    move_to: dest,
                    expected_hash,
                    next_content,
                });
            }
        }
    }

    // Phase 2: Commit each validated change using CheckoutFiles locks + CAS.
    let mut results = Vec::with_capacity(planned.len());
    let mut changed = Vec::new();
    for op in planned {
        check(cancel)?;
        match op {
            PlannedOp::Add { path, content } => {
                let outcome = files.change(&path, None, |_| Ok(content), cancel)?;
                if let (Some(p), Some(h)) = (outcome["path"].as_str(), outcome["hash"].as_str()) {
                    changed.push((p.to_owned(), h.to_owned()));
                }
                results.push(json!({
                    "action": "added",
                    "path": outcome["path"],
                    "hash": outcome["hash"],
                    "bytes": outcome["bytes"],
                }));
            }
            PlannedOp::Delete {
                path,
                expected_hash,
            } => {
                files.delete(&path, &expected_hash, cancel)?;
                results.push(json!({
                    "action": "deleted",
                    "path": path,
                }));
            }
            PlannedOp::Update {
                path,
                move_to,
                expected_hash,
                next_content,
            } => match move_to {
                Some(dest) if dest != path => {
                    let outcome = files.change(&dest, None, |_| Ok(next_content), cancel)?;
                    files.delete(&path, &expected_hash, cancel)?;
                    if let (Some(p), Some(h)) = (outcome["path"].as_str(), outcome["hash"].as_str())
                    {
                        changed.push((p.to_owned(), h.to_owned()));
                    }
                    results.push(json!({
                        "action": "moved",
                        "from": path,
                        "path": outcome["path"],
                        "hash": outcome["hash"],
                        "bytes": outcome["bytes"],
                    }));
                }
                _ => {
                    let outcome =
                        files.change(&path, Some(&expected_hash), |_| Ok(next_content), cancel)?;
                    if let (Some(p), Some(h)) = (outcome["path"].as_str(), outcome["hash"].as_str())
                    {
                        changed.push((p.to_owned(), h.to_owned()));
                    }
                    results.push(json!({
                        "action": "updated",
                        "path": outcome["path"],
                        "hash": outcome["hash"],
                        "bytes": outcome["bytes"],
                    }));
                }
            },
        }
    }

    Ok(PatchOutcome {
        summary: json!({"applied": results.len(), "files": results}),
        changed,
    })
}

/// Check if any path referenced in a patch matches `permission::sensitive`.
pub(super) fn touches_sensitive(patch: &str) -> Result<bool, Error> {
    let paths = referenced_paths(patch)?;
    Ok(paths
        .iter()
        .any(|p| super::permission::sensitive(Path::new(p))))
}
