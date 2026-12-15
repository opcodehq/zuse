//! Safe resolution of agent-authored Markdown links into workspace files.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

const FILE_MENTION_SCHEME: &str = "zuse-file:";

/// Where a classified file link sits relative to a surface's ordered roots.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FileLinkResolution {
    /// `roots[index]` owns the target: the link opens in that root's file
    /// context and `link.path` stays workspace-relative.
    Owned {
        root: usize,
        link: WorkspaceFileLink,
    },
    /// An absolute path no known root owns: the linking chat reads it as a
    /// host file and the file surface keeps it read-only.
    Outside(WorkspaceFileLink),
}

/// The first root in `roots` that owns `target`. Roots are tried in order —
/// the linking chat's own checkout first — so the search only widens for a
/// target the own root cannot own: an absolute path inside the parent
/// chat's checkout, say. An absolute path every root declines is still a file
/// link: the linking chat reads it read-only as a host file
/// ([`FileLinkResolution::Outside`]). A relative target stays
/// inside-or-unresolved, as before.
pub(crate) fn first_root_owning<'a>(
    target: &str,
    roots: impl IntoIterator<Item = &'a str>,
) -> Option<FileLinkResolution> {
    let classified = classify_file_link(target)?;
    match classified.kind {
        ClassifiedKind::Relative => roots.into_iter().next().map(|_| FileLinkResolution::Owned {
            root: 0,
            link: classified.link,
        }),
        // Mentions resolve inside a root or not at all, exactly like before.
        ClassifiedKind::Mention => roots.into_iter().enumerate().find_map(|(ix, root)| {
            resolve_decoded_path(&classified.link.path, root).map(|path| {
                FileLinkResolution::Owned {
                    root: ix,
                    link: WorkspaceFileLink {
                        path,
                        ..classified.link.clone()
                    },
                }
            })
        }),
        ClassifiedKind::Absolute => {
            for (ix, root) in roots.into_iter().enumerate() {
                if let Some(path) = resolve_decoded_path(&classified.link.path, root) {
                    return Some(FileLinkResolution::Owned {
                        root: ix,
                        link: WorkspaceFileLink {
                            path,
                            ..classified.link.clone()
                        },
                    });
                }
            }
            Some(FileLinkResolution::Outside(WorkspaceFileLink {
                outside: true,
                ..classified.link
            }))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkspaceFileLink {
    /// Workspace-relative wire path for owned links; the absolute host path
    /// for outside ones.
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
    /// Outside every known root: read-only through the linking chat.
    pub outside: bool,
}

/// One checkout a file link may resolve against, in priority order: a chat's
/// working directory (its file context opens the match) or a bare project
/// root — project roots carry no chat, so their links open in the linking
/// chat's file context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileLinkRoot {
    pub chat: Option<String>,
    pub root: String,
    /// The owner lives on this device — the file is on this disk, so the
    /// link menu's system-level rows (default app, file manager) apply.
    pub local: bool,
}

impl FileLinkRoot {
    /// The on-disk path `link` names under this root — never built from the
    /// raw link text, always from the resolved root join.
    pub(crate) fn absolute(&self, link: &WorkspaceFileLink) -> PathBuf {
        Path::new(&self.root).join(&link.path)
    }
}

/// What one filesystem probe found at a candidate path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathKind {
    File,
    Directory,
    Missing,
}

const MAX_PATH_PROBES: usize = 4_096;

/// Memoized path probes behind inline-code file links: one `metadata` call
/// per path per link-roots revision, however many spans and frames ask.
#[derive(Default)]
pub(crate) struct PathProbes {
    kinds: HashMap<PathBuf, PathKind>,
}

impl PathProbes {
    pub(crate) fn kind(&mut self, path: &Path) -> PathKind {
        if let Some(kind) = self.kinds.get(path) {
            return *kind;
        }
        let kind = match std::fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => PathKind::File,
            Ok(metadata) if metadata.is_dir() => PathKind::Directory,
            _ => PathKind::Missing,
        };
        if self.kinds.len() >= MAX_PATH_PROBES {
            self.kinds.clear();
        }
        self.kinds.insert(path.to_path_buf(), kind);
        kind
    }
}

/// An inline code span that names something on this device.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InlineCodePath {
    /// An existing regular file: the `file://` target that opens it, its
    /// `:line`/`#L` anchor kept.
    File(String),
    /// An existing directory: a later span in the same text part may resolve
    /// a bare name against it.
    Directory(PathBuf),
}

/// Resolve one inline code span under the file-link grammar and report what
/// exists behind it: an absolute path (`~/` expanded to the home directory),
/// then each root in order, then each context directory an earlier span in
/// the same text part named. Only local roots are probed — a remote chat's
/// checkout is not on this disk. A path shape with nothing behind it stays
/// plain code.
pub(crate) fn resolve_inline_code_path(
    candidate: &str,
    roots: &[FileLinkRoot],
    context_dirs: &[PathBuf],
    probes: &mut PathProbes,
) -> Option<InlineCodePath> {
    // A file name is one token: wrapping whitespace or a newline means the
    // model wrote prose, and a URL shape means it wrote a link.
    if candidate.is_empty()
        || candidate.trim() != candidate
        || candidate.contains(['\n', '\r'])
        || candidate.contains("://")
        || candidate.starts_with("mailto:")
    {
        return None;
    }
    let (raw, fragment) = split_line_fragment(candidate)?;
    let (raw, suffix) = split_line_suffix(raw)?;
    let decoded: Cow<str> = if raw.contains('%') {
        match percent_decode_path(raw) {
            Some(decoded) => Cow::Owned(decoded),
            None => Cow::Borrowed(raw),
        }
    } else {
        Cow::Borrowed(raw)
    };
    // The trailing slash of a directory the text introduces ("all under
    // `dir/`:") is presentation, not part of the path.
    let decoded = decoded.trim_end_matches('/');
    if decoded.is_empty() || !clean_path(decoded) {
        return None;
    }
    // The anchor rides along on the link target, so opening it lands on the
    // line the author named.
    let anchor = match fragment.line.or(suffix.line) {
        Some(line) => match fragment.column.or(suffix.column) {
            Some(column) => format!(":{line}:{column}"),
            None => format!(":{line}"),
        },
        None => String::new(),
    };
    let file = |path: &Path| {
        // File links are POSIX-only: a drive path (Windows) would become a
        // target the link grammar rejects, turning the span into a dead link,
        // so it keeps its inline-code look instead.
        let path = path.to_string_lossy();
        path.starts_with('/')
            .then(|| InlineCodePath::File(format!("file://{}{anchor}", percent_encode_path(&path))))
    };
    if let Some(rest) = decoded.strip_prefix("~/") {
        let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
        return probe_path(&Path::new(&home).join(rest), probes, file);
    }
    if decoded.starts_with('~') {
        return None;
    }
    if Path::new(decoded).has_root() {
        return probe_path(Path::new(decoded), probes, file);
    }
    if has_url_scheme(decoded) {
        return None;
    }
    let relative = safe_relative_path(Path::new(decoded))?;
    for root in roots.iter().filter(|root| root.local) {
        let path = Path::new(&root.root).join(&relative);
        match probes.kind(&path) {
            PathKind::File => return file(&path),
            PathKind::Directory => return Some(InlineCodePath::Directory(path)),
            PathKind::Missing => {}
        }
    }
    for dir in context_dirs {
        let path = dir.join(&relative);
        if probes.kind(&path) == PathKind::File {
            return file(&path);
        }
    }
    None
}

/// Probe `path` once and describe what the caller asked for: a file becomes
/// its link target, a directory the context it provides.
fn probe_path(
    path: &Path,
    probes: &mut PathProbes,
    file: impl Fn(&Path) -> Option<InlineCodePath>,
) -> Option<InlineCodePath> {
    match probes.kind(path) {
        PathKind::File => file(path),
        PathKind::Directory => Some(InlineCodePath::Directory(path.to_path_buf())),
        PathKind::Missing => None,
    }
}

/// A file link's resolved match: the absolute path on the owning device, the
/// wire path its presentation shows, and whether that device is this one.
pub(crate) struct FileLink {
    pub absolute: PathBuf,
    /// The decoded path the hover card shows: workspace-relative for owned
    /// links, absolute for outside ones.
    pub path: String,
    pub local: bool,
}

/// A decoded path plus its line reference, tagged by shape so resolution can
/// apply each kind's own inside/outside rule.
struct ClassifiedLink {
    kind: ClassifiedKind,
    link: WorkspaceFileLink,
}

enum ClassifiedKind {
    /// `zuse-file:` mention — resolution stays inside-or-unresolved.
    Mention,
    /// Root-relative path.
    Relative,
    /// POSIX-absolute path — inside a root when one owns it, a host file
    /// read-only otherwise.
    Absolute,
}

/// What a `#`/`:` line suffix or fragment contributed: a valid first-line
/// anchor, nothing usable (plain `#anchor` fragments are dropped), or an
/// anchor that kills the whole target (line 0, reversed range).
enum LineAnchor {
    None,
    Line { line: u32, column: Option<u32> },
    Invalid,
}

pub(crate) fn resolve_workspace_file_link(
    target: &str,
    workspace_root: &str,
) -> Option<WorkspaceFileLink> {
    let classified = classify_file_link(target)?;
    match classified.kind {
        ClassifiedKind::Mention | ClassifiedKind::Relative => {
            let path = resolve_decoded_path(&classified.link.path, workspace_root)?;
            Some(WorkspaceFileLink {
                path,
                ..classified.link
            })
        }
        ClassifiedKind::Absolute => Some(
            match resolve_decoded_path(&classified.link.path, workspace_root) {
                Some(path) => WorkspaceFileLink {
                    path,
                    ..classified.link
                },
                None => WorkspaceFileLink {
                    outside: true,
                    ..classified.link
                },
            },
        ),
    }
}

/// Classify a link destination under the file-link grammar — without a root
/// to resolve against yet. Line references split on the raw target so an
/// escaped `#` or `:` stays inside the path; the path itself then decodes
/// exactly once and every safety check runs on the decoded string.
fn classify_file_link(target: &str) -> Option<ClassifiedLink> {
    let target = target.trim();
    if target.is_empty() {
        return None;
    }

    // `zuse-file:` mentions keep their strict canonical spelling: the whole
    // path decodes once and must re-encode to the identical string.
    if let Some(encoded) = target.strip_prefix(FILE_MENTION_SCHEME) {
        let decoded = percent_decode_path(encoded)?;
        if percent_encode_path(&decoded) != encoded
            || decoded.ends_with('/')
            || decoded.contains(':')
            || !clean_path(&decoded)
        {
            return None;
        }
        return Some(ClassifiedLink {
            kind: ClassifiedKind::Mention,
            link: WorkspaceFileLink {
                path: decoded,
                line: None,
                column: None,
                outside: false,
            },
        });
    }

    let file_url = target.starts_with("file://");
    let raw = if file_url {
        let rest = &target["file://".len()..];
        // Only an empty host keeps this a file path — `file://localhost/…`
        // and friends are ordinary URLs — and a `?query` is never a file.
        let host_end = rest.find('/').unwrap_or(rest.len());
        if !rest[..host_end].is_empty() || rest.contains('?') {
            return None;
        }
        &rest[host_end..]
    } else {
        if target.contains("://") || target.starts_with("mailto:") {
            return None;
        }
        target
    };

    let (raw, fragment) = split_line_fragment(raw)?;
    let (raw, suffix) = split_line_suffix(raw)?;
    let decoded: Cow<str> = if raw.contains('%') {
        match percent_decode_path(raw) {
            Some(decoded) => Cow::Owned(decoded),
            // Broken escapes keep the raw spelling — a literal `%` in a file
            // name still opens.
            None => Cow::Borrowed(raw),
        }
    } else {
        Cow::Borrowed(raw)
    };
    if decoded.is_empty() || !clean_path(&decoded) {
        return None;
    }
    let kind = if decoded.starts_with('/') {
        // Absolute POSIX path: one leading slash, not the root itself, and
        // no trailing slash. A plain absolute path also wants a `.` in its
        // file name (`/usr/bin/ls` stays plain text); `file://` is exempt.
        if decoded.len() == 1
            || decoded.starts_with("//")
            || decoded.ends_with('/')
            || (!file_url && !file_name(&decoded).contains('.'))
        {
            return None;
        }
        ClassifiedKind::Absolute
    } else {
        if file_url || decoded.starts_with('~') || has_url_scheme(&decoded) {
            return None;
        }
        if !file_name(&decoded).contains('.') {
            return None;
        }
        ClassifiedKind::Relative
    };
    Some(ClassifiedLink {
        kind,
        link: WorkspaceFileLink {
            path: decoded.into_owned(),
            line: fragment.line.or(suffix.line),
            column: fragment.column.or(suffix.column),
            outside: false,
        },
    })
}

/// `target` without its `#L12` fragment or `:12` line suffix: the path a
/// location link points into. A target that is not a location stays whole.
pub(crate) fn without_location(target: &str) -> &str {
    split_line_fragment(target)
        .and_then(|(path, _)| split_line_suffix(path))
        .map_or(target, |(path, _)| path)
}

/// A line reference merged across `#` fragment and `:` suffix: the fragment
/// wins each field it provides.
#[derive(Default)]
struct ParsedAnchor {
    line: Option<u32>,
    column: Option<u32>,
}

/// A `#L12`-style fragment (GitHub line anchors, ranges included, all
/// opening at the first line). A non-empty fragment without `/` that is not
/// one of these drops away, leaving the file path; `0` and reversed ranges
/// make the whole target not a file link.
fn split_line_fragment(target: &str) -> Option<(&str, ParsedAnchor)> {
    let Some((path, fragment)) = target.rsplit_once('#') else {
        return Some((target, ParsedAnchor::default()));
    };
    if fragment.is_empty() {
        return Some((path, ParsedAnchor::default()));
    }
    if fragment.contains('/') {
        // The `#` is inside the path, not an anchor.
        return Some((target, ParsedAnchor::default()));
    }
    match parse_anchor(fragment) {
        LineAnchor::Invalid => None,
        LineAnchor::None => Some((path, ParsedAnchor::default())),
        LineAnchor::Line { line, column } => Some((
            path,
            ParsedAnchor {
                line: Some(line),
                column,
            },
        )),
    }
}

/// `path:12`, `path:12:5` and `path:12-20` line suffixes. As with fragments,
/// a zero line or a backwards range makes the whole target not a file link.
fn split_line_suffix(target: &str) -> Option<(&str, ParsedAnchor)> {
    let Some(colon) = target.rfind(':') else {
        return Some((target, ParsedAnchor::default()));
    };
    let last = &target[colon + 1..];
    if let Some((start, end)) = last.split_once('-') {
        let (Ok(start), Ok(end)) = (start.parse::<u32>(), end.parse::<u32>()) else {
            return Some((target, ParsedAnchor::default()));
        };
        return if start == 0 || end < start {
            None
        } else {
            Some((
                &target[..colon],
                ParsedAnchor {
                    line: Some(start),
                    column: None,
                },
            ))
        };
    }
    if last.parse::<u32>().is_ok_and(|number| number == 0) {
        return None;
    }
    let Some(last_number) = positive_number(last) else {
        return Some((target, ParsedAnchor::default()));
    };
    let before = &target[..colon];
    let anchor = match before.rfind(':') {
        Some(colon2) => match positive_number(&before[colon2 + 1..]) {
            Some(line) => (
                &before[..colon2],
                ParsedAnchor {
                    line: Some(line),
                    column: Some(last_number),
                },
            ),
            // `a:0:5` rejects like `a:0`; `a:x:5` keeps `a:x` as the path —
            // the `:` it carries rejects it as a scheme-shaped target anyway.
            None if before[colon2 + 1..].parse::<u32>() == Ok(0) => return None,
            None => (
                before,
                ParsedAnchor {
                    line: Some(last_number),
                    column: None,
                },
            ),
        },
        None => (
            before,
            ParsedAnchor {
                line: Some(last_number),
                column: None,
            },
        ),
    };
    Some(anchor)
}

/// `#L12`, `#L12C5`, `#L12-L20`, `#L12-20` or `#L12C1-L20C3` — the parsed
/// first line plus its column when present.
fn parse_anchor(fragment: &str) -> LineAnchor {
    let Some(rest) = fragment.strip_prefix('L') else {
        return LineAnchor::None;
    };
    let (start_part, end_part) = match rest.split_once('-') {
        Some((start, end)) => (start, Some(end.strip_prefix('L').unwrap_or(end))),
        None => (rest, None),
    };
    let Some((line, column)) = parse_line_column(start_part) else {
        return LineAnchor::None;
    };
    if line == 0 || column == Some(0) {
        return LineAnchor::Invalid;
    }
    if let Some(end_part) = end_part {
        let Some((end, end_column)) = parse_line_column(end_part) else {
            return LineAnchor::None;
        };
        if end < line || end_column == Some(0) {
            return LineAnchor::Invalid;
        }
    }
    LineAnchor::Line { line, column }
}

/// `12` or `12C5` — the line number plus an optional column.
fn parse_line_column(value: &str) -> Option<(u32, Option<u32>)> {
    let (line, column) = match value.split_once('C') {
        Some((line, column)) => (line, Some(column)),
        None => (value, None),
    };
    let line = line.parse::<u32>().ok()?;
    let column = match column {
        Some(column) => Some(column.parse::<u32>().ok()?),
        None => None,
    };
    Some((line, column))
}

/// The resolved link's inside-the-root tail: an absolute decoded path keeps
/// only its workspace-relative remainder, anything else must already be a
/// clean relative path. Returns `None` when the path escapes the root.
fn resolve_decoded_path(target: &str, root: &str) -> Option<String> {
    let root = Path::new(root);
    // A remote engine may supply POSIX paths to a Windows viewport. A leading
    // slash has a root on Windows, but is_absolute() also requires a drive;
    // classify the link by its root instead of the viewer's absolute-path rules.
    let relative = if Path::new(target).has_root() {
        Path::new(target).strip_prefix(root).ok()?
    } else {
        Path::new(target)
    };
    safe_relative_path(relative)
}

fn safe_relative_path(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?),
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The path-safety checks every classified link passes, on the decoded path:
/// no backslashes, no `?`, no control characters, no `.`/`..`/empty segments.
/// A single leading `/` segment is allowed — it marks an absolute path.
fn clean_path(path: &str) -> bool {
    !path.contains(['\\', '?'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .enumerate()
            .all(|(index, part)| !(part.is_empty() && index != 0) && !matches!(part, "." | ".."))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `scheme:` at the start of a relative path means it is a URL, not a file.
fn has_url_scheme(path: &str) -> bool {
    let mut chars = path.chars();
    if !chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
    {
        return false;
    }
    for character in chars {
        match character {
            ':' => return true,
            character
                if character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.') => {}
            _ => return false,
        }
    }
    false
}

fn positive_number(value: &str) -> Option<u32> {
    value.parse::<u32>().ok().filter(|number| *number > 0)
}

fn percent_decode_path(encoded: &str) -> Option<String> {
    let raw = encoded.as_bytes();
    let mut bytes = Vec::with_capacity(raw.len());
    let mut at = 0;
    while at < raw.len() {
        if raw[at] == b'%' {
            let hex = std::str::from_utf8(raw.get(at + 1..at + 3)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            bytes.push(raw[at]);
            at += 1;
        }
    }
    String::from_utf8(bytes).ok()
}

pub(crate) fn percent_encode_path(path: &str) -> String {
    let mut out = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(path: &str, line: Option<u32>, column: Option<u32>) -> WorkspaceFileLink {
        WorkspaceFileLink {
            path: path.into(),
            line,
            column,
            outside: false,
        }
    }

    fn outside_link(path: &str) -> WorkspaceFileLink {
        WorkspaceFileLink {
            path: path.into(),
            line: None,
            column: None,
            outside: true,
        }
    }

    #[test]
    fn relative_paths_follow_the_strict_shape() {
        let root = "/work/zuse";
        for target in [
            "~/notes.md",
            "#section",
            "?query.md",
            "src/Makefile",
            "Makefile",
            "a:b/file.md",
            "C:\\dir\\file.md",
            "C:/dir/file.md",
            "https://example.com/file.rs",
            "mailto:dev@example.com",
            "../secret.rs",
            "src/../../secret.rs",
            "src/./lib.rs",
            "src//lib.rs",
        ] {
            assert!(
                resolve_workspace_file_link(target, root).is_none(),
                "{target}"
            );
        }
        // A sibling directory sharing the root's prefix is outside it, so it
        // resolves as a host file rather than into the workspace.
        assert_eq!(
            resolve_workspace_file_link("/work/zuse-other/src/lib.rs", root),
            Some(outside_link("/work/zuse-other/src/lib.rs"))
        );
        // Leading-dot relative names are files; mid-path dots do not count.
        assert_eq!(
            resolve_workspace_file_link(".env", root),
            Some(link(".env", None, None))
        );
        assert_eq!(
            resolve_workspace_file_link("docs/.env", root),
            Some(link("docs/.env", None, None))
        );
        assert!(resolve_workspace_file_link("docs.v2/readme", root).is_none());
    }

    #[test]
    fn file_scheme_requires_an_empty_host() {
        let root = "/work/zuse";
        for target in [
            "file://localhost/work/zuse/a.md",
            "file://host/work/zuse/a.md",
            "file:///work/zuse/a.md?query",
            "file://a.md",
        ] {
            assert!(
                resolve_workspace_file_link(target, root).is_none(),
                "{target}"
            );
        }
        assert_eq!(
            resolve_workspace_file_link("file:///work/zuse/a%20b.md", root),
            Some(link("a b.md", None, None))
        );
    }
}
