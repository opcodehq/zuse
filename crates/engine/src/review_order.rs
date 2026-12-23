//! The order to read a change's files in: hand-written code first, then
//! tests, configuration and documentation, with lockfiles, generated files,
//! snapshots and vendored code last and collapsed. Within a group, larger and
//! more structural changes come first; files with open review feedback lead
//! the whole list. Both the Changes panel and the pull request pane sort by
//! what this decides.

use std::collections::{HashMap, HashSet};

use zuse_protocol::DiffFileSummary;
use zuse_protocol::review_order::{FileGroup, RankedFile, ReviewRank};

/// Lines at the top of a file where a "generated" notice counts.
const NOTICE_LINES: u32 = 12;
/// How much one added or removed definition weighs, in changed lines.
const DEFINITION_WEIGHT: u32 = 12;
/// Definitions past this add nothing: the file is already near the top.
const MAX_DEFINITIONS: u32 = 40;

/// What the patch says about one file beyond its line counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PatchFile {
    path: String,
    additions: u32,
    deletions: u32,
    /// Functions, types and other definitions on changed lines.
    definitions: u32,
    /// Its opening lines say a tool wrote it.
    generated: bool,
}

/// `files` with each one's rank filled in, in the order they came.
pub(crate) fn ranked(mut files: Vec<DiffFileSummary>, patch: &str) -> Vec<DiffFileSummary> {
    let read: HashMap<String, PatchFile> = scan(patch)
        .into_iter()
        .map(|file| (file.path.clone(), file))
        .collect();
    let facts: Vec<PatchFile> = files
        .iter()
        .map(|file| {
            let read = read.get(&file.path);
            PatchFile {
                path: file.path.clone(),
                additions: file.additions,
                deletions: file.deletions,
                definitions: read.map_or(0, |read| read.definitions),
                generated: read.is_some_and(|read| read.generated),
            }
        })
        .collect();
    for (file, rank) in files.iter_mut().zip(rank(&facts, &HashSet::new())) {
        file.review = Some(rank);
    }
    files
}

/// A patch's files, most important first. `open` names the files with
/// unresolved review feedback.
pub(crate) fn rank_patch(patch: &str, open: &HashSet<String>) -> Vec<RankedFile> {
    let files = scan(patch);
    let ranks = rank(&files, open);
    let mut ranked: Vec<RankedFile> = files
        .into_iter()
        .zip(ranks)
        .map(|(file, rank)| RankedFile {
            path: file.path,
            rank,
        })
        .collect();
    ranked.sort_by_key(|file| file.rank.position);
    ranked
}

/// One rank per file, in input order.
fn rank(files: &[PatchFile], open: &HashSet<String>) -> Vec<ReviewRank> {
    let mut ranks: Vec<ReviewRank> = files
        .iter()
        .map(|file| {
            let group = if file.generated {
                FileGroup::Generated
            } else {
                group_of(&file.path)
            };
            let open_feedback = open.contains(&file.path);
            ReviewRank {
                position: 0,
                group,
                collapsed: group == FileGroup::Generated && !open_feedback,
                open_feedback,
            }
        })
        .collect();
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by(|&a, &b| {
        let key = |ix: usize| {
            (
                !ranks[ix].open_feedback,
                ranks[ix].group,
                std::cmp::Reverse(weight(&files[ix])),
            )
        };
        key(a)
            .cmp(&key(b))
            .then_with(|| files[a].path.cmp(&files[b].path))
    });
    for (position, ix) in order.into_iter().enumerate() {
        ranks[ix].position = position as u32;
    }
    ranks
}

/// Removed lines need less reading than new ones.
fn weight(file: &PatchFile) -> u32 {
    file.additions
        .saturating_add(file.deletions / 3)
        .saturating_add(file.definitions.min(MAX_DEFINITIONS) * DEFINITION_WEIGHT)
}

pub(crate) fn group_of(path: &str) -> FileGroup {
    let lower = path.to_ascii_lowercase();
    let mut parts: Vec<&str> = lower.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    let within = |dirs: &[&str]| parts.iter().any(|part| dirs.contains(part));
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    let ends = |suffixes: &[&str]| suffixes.iter().any(|suffix| name.ends_with(suffix));

    let lockfile = extension == "lock"
        || matches!(
            name,
            "package-lock.json"
                | "npm-shrinkwrap.json"
                | "pnpm-lock.yaml"
                | "bun.lockb"
                | "go.sum"
                | "package.resolved"
                | "gradle.lockfile"
        );
    if lockfile
        || within(&[
            "node_modules",
            "vendor",
            "vendored",
            "third_party",
            "dist",
            "generated",
            "__generated__",
            "__snapshots__",
            "pods",
        ])
        || ends(&[
            ".snap",
            ".snap.new",
            ".map",
            ".min.js",
            ".min.css",
            ".pb.go",
            "_pb2.py",
            "_pb.ts",
            "_pb.js",
            ".g.dart",
            ".designer.cs",
        ])
        || name.contains(".generated.")
        || name.contains(".gen.")
    {
        return FileGroup::Generated;
    }

    let stem = name.split('.').next().unwrap_or_default();
    // Java, Kotlin, Swift and C# name test files in capitals, which keeps
    // "latest.swift" out.
    let capital_test = path
        .rsplit('/')
        .next()
        .and_then(|name| name.split('.').next())
        .is_some_and(|stem| stem.ends_with("Test") || stem.ends_with("Tests"));
    if within(&[
        "test",
        "tests",
        "__tests__",
        "spec",
        "specs",
        "e2e",
        "fixtures",
        "testdata",
        "__mocks__",
    ]) || name.contains(".test.")
        || name.contains(".spec.")
        || stem.starts_with("test_")
        || ["_test", "_tests", "_spec"]
            .iter()
            .any(|suffix| stem.ends_with(suffix))
        || matches!(stem, "test" | "tests" | "conftest")
        || capital_test
    {
        return FileGroup::Tests;
    }

    // Build and dependency files that end in `.txt`.
    if name == "cmakelists.txt"
        || extension == "txt"
            && ["requirements", "constraints"]
                .iter()
                .any(|s| stem.starts_with(s))
    {
        return FileGroup::Configuration;
    }

    if matches!(
        extension,
        "md" | "mdx"
            | "rst"
            | "adoc"
            | "txt"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "svg"
            | "ico"
            | "pdf"
            | "woff"
            | "woff2"
            | "ttf"
            | "otf"
            | "mp3"
            | "mp4"
            | "wav"
    ) || matches!(stem, "license" | "notice" | "authors" | "codeowners")
    {
        return FileGroup::Documentation;
    }

    if matches!(
        extension,
        "json"
            | "jsonc"
            | "json5"
            | "toml"
            | "yaml"
            | "yml"
            | "ini"
            | "cfg"
            | "conf"
            | "env"
            | "properties"
            | "plist"
            | "xml"
            | "ftl"
            | "po"
            | "strings"
            | "gradle"
    ) || matches!(
        name,
        "dockerfile" | "makefile" | "justfile" | "procfile" | "gemfile"
    ) || name.contains(".config.")
        || name.starts_with('.')
        || within(&[".github", ".circleci", ".vscode"])
    {
        return FileGroup::Configuration;
    }
    FileGroup::Source
}

/// Read a unified git patch once, keeping only what the order needs.
fn scan(patch: &str) -> Vec<PatchFile> {
    let mut files: Vec<PatchFile> = Vec::new();
    // The next new-side line number while inside a hunk.
    let mut line: Option<u32> = None;
    for raw in patch.lines() {
        if let Some(rest) = raw.strip_prefix("diff --git ") {
            files.push(PatchFile {
                path: new_path(rest),
                ..PatchFile::default()
            });
            line = None;
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if raw.starts_with("@@ ") {
            line = hunk_start(raw);
            continue;
        }
        let Some(at) = line.as_mut() else {
            if let Some(path) = raw.strip_prefix("rename to ") {
                file.path = unquote(path);
            } else if let Some(path) = raw.strip_prefix("+++ ")
                && path.trim_end() != "/dev/null"
            {
                // Git ends a header path that holds a space with a tab.
                let path = unquote(path.trim_end_matches('\t'));
                file.path = path.strip_prefix("b/").unwrap_or(&path).to_owned();
            }
            continue;
        };
        let (added, text) = match raw.as_bytes().first() {
            Some(b'+') => (Some(true), &raw[1..]),
            Some(b'-') => (Some(false), &raw[1..]),
            Some(b' ') => (None, &raw[1..]),
            _ => continue,
        };
        match added {
            Some(true) => file.additions += 1,
            Some(false) => file.deletions += 1,
            None => {}
        }
        if added.is_some() && is_definition(text) {
            file.definitions += 1;
        }
        if added != Some(false) {
            if *at <= NOTICE_LINES && is_generated_notice(text) {
                file.generated = true;
            }
            *at += 1;
        }
    }
    files
}

/// The new path of a `diff --git a/x b/x` header. `+++` and `rename to`
/// correct it; only a file without either (binary, mode change) keeps it.
fn new_path(rest: &str) -> String {
    if rest.ends_with('"')
        && let Some(at) = rest[..rest.len() - 1].rfind(" \"")
    {
        let path = unquote(&rest[at + 1..]);
        return path.strip_prefix("b/").unwrap_or(&path).to_owned();
    }
    // Both halves name the same file, so the split is at the middle.
    let half = rest.len() / 2;
    if rest.as_bytes().get(half) == Some(&b' ')
        && let Some(path) = rest[half + 1..].strip_prefix("b/")
    {
        return path.to_owned();
    }
    rest.rsplit_once(" b/")
        .map_or(rest, |(_, path)| path)
        .to_owned()
}

/// Git quotes paths with unusual bytes, writing them as octal escapes.
fn unquote(path: &str) -> String {
    let Some(inner) = path
        .strip_prefix('"')
        .and_then(|path| path.strip_suffix('"'))
    else {
        return path.to_owned();
    };
    let mut out = Vec::with_capacity(inner.len());
    let mut bytes = inner.bytes().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        match bytes.next() {
            Some(first @ b'0'..=b'7') => {
                let mut value = u32::from(first - b'0');
                for _ in 0..2 {
                    if let Some(digit @ b'0'..=b'7') = bytes.peek().copied() {
                        value = value * 8 + u32::from(digit - b'0');
                        bytes.next();
                    }
                }
                out.push(value as u8);
            }
            Some(b't') => out.push(b'\t'),
            Some(b'n') => out.push(b'\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `@@ -1,2 +3,4 @@` → 3.
fn hunk_start(header: &str) -> Option<u32> {
    let new = header.split(' ').find_map(|part| part.strip_prefix('+'))?;
    new.split(',').next()?.parse().ok()
}

fn is_generated_notice(text: &str) -> bool {
    let text = text.trim();
    // A notice is a comment; code that handles generated files is not one.
    if !["//", "#", "/*", "*", "--", "<!--", ";", "\"\"\""]
        .iter()
        .any(|start| text.starts_with(start))
    {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    [
        "@generated",
        "do not edit",
        "code generated by",
        "automatically generated",
        "autogenerated",
        "auto-generated",
    ]
    .iter()
    .any(|notice| lower.contains(notice))
}

/// Whether a line opens a definition in one of the common languages.
fn is_definition(text: &str) -> bool {
    let mut words = text.split_whitespace();
    let mut exported = false;
    for word in words.by_ref().take(5) {
        match word {
            "export" => exported = true,
            "pub" | "public" | "private" | "protected" | "internal" | "static" | "async"
            | "default" | "final" | "abstract" | "unsafe" | "override" | "open" | "sealed"
            | "declare" => {}
            _ if word.starts_with("pub(") => {}
            "fn" | "struct" | "enum" | "trait" | "impl" | "mod" | "class" | "interface"
            | "type" | "func" | "def" | "function" | "module" | "protocol" | "extension"
            | "record" | "object" | "fun" | "namespace" => return true,
            "const" | "let" | "var" => return exported,
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, additions: u32, deletions: u32) -> DiffFileSummary {
        DiffFileSummary {
            path: path.into(),
            old_path: None,
            status: "modified".into(),
            additions,
            deletions,
            binary: false,
            review: None,
        }
    }

    fn ordered(files: Vec<DiffFileSummary>, patch: &str) -> Vec<(String, ReviewRank)> {
        let mut files: Vec<_> = ranked(files, patch)
            .into_iter()
            .map(|file| (file.path, file.review.unwrap()))
            .collect();
        files.sort_by_key(|(_, rank)| rank.position);
        files
    }

    fn paths(files: &[(String, ReviewRank)]) -> Vec<&str> {
        files.iter().map(|(path, _)| path.as_str()).collect()
    }

    #[test]
    fn a_rust_change_reads_code_then_tests_then_configuration_then_the_lockfile() {
        let files = ordered(
            vec![
                file("CHANGELOG.md", 4, 0),
                file("Cargo.lock", 412, 96),
                file("Cargo.toml", 2, 1),
                file("crates/engine/src/rpc.rs", 18, 2),
                file("crates/engine/src/uploads.rs", 160, 40),
                file("crates/engine/src/uploads/tests.rs", 220, 0),
                file("crates/engine/tests/fixtures/upload.json", 60, 0),
                file("crates/engine/tests/uploads.rs", 90, 3),
            ],
            "",
        );
        assert_eq!(
            paths(&files),
            [
                "crates/engine/src/uploads.rs",
                "crates/engine/src/rpc.rs",
                "crates/engine/src/uploads/tests.rs",
                "crates/engine/tests/uploads.rs",
                "crates/engine/tests/fixtures/upload.json",
                "Cargo.toml",
                "CHANGELOG.md",
                "Cargo.lock",
            ]
        );
        let collapsed: Vec<_> = files.iter().filter(|(_, rank)| rank.collapsed).collect();
        assert_eq!(collapsed.len(), 1);
        assert_eq!(collapsed[0].0, "Cargo.lock");
    }

    #[test]
    fn a_web_change_keeps_snapshots_bundles_and_vendored_code_last() {
        let files = ordered(
            vec![
                file("package.json", 1, 1),
                file("pnpm-lock.yaml", 900, 300),
                file("src/__snapshots__/Cart.test.tsx.snap", 300, 200),
                file("src/api/client.gen.ts", 700, 10),
                file("src/cart/Cart.tsx", 40, 12),
                file("src/cart/Cart.test.tsx", 80, 0),
                file("vite.config.ts", 6, 0),
                file("vendor/date-lib/index.js", 1500, 0),
                file("public/app.min.js", 1, 1),
                file(".github/workflows/ci.yml", 12, 0),
            ],
            "",
        );
        assert_eq!(
            paths(&files)[..5],
            [
                "src/cart/Cart.tsx",
                "src/cart/Cart.test.tsx",
                ".github/workflows/ci.yml",
                "vite.config.ts",
                "package.json",
            ]
        );
        assert!(files[5..].iter().all(|(_, rank)| rank.collapsed));
        assert!(files[..5].iter().all(|(_, rank)| !rank.collapsed));
    }

    #[test]
    fn names_that_only_resemble_tests_or_generated_files_stay_code() {
        for path in [
            "src/latest.rs",
            "src/contest.ts",
            "src/Latest.swift",
            "src/generator.rs",
            "src/snapshot.go",
            "src/lockfile.ts",
            "src/distance.py",
        ] {
            assert_eq!(group_of(path), FileGroup::Source, "{path}");
        }
        for path in [
            "pkg/store/store_test.go",
            "app/test_models.py",
            "app/src/main/CartTest.kt",
            "Tests/CartTests.swift",
            "spec/models/cart_spec.rb",
        ] {
            assert_eq!(group_of(path), FileGroup::Tests, "{path}");
        }
        for path in [
            "CMakeLists.txt",
            "src/CMakeLists.txt",
            "requirements.txt",
            "requirements-dev.txt",
            "constraints.txt",
        ] {
            assert_eq!(group_of(path), FileGroup::Configuration, "{path}");
        }
        assert_eq!(group_of("notes.txt"), FileGroup::Documentation);
    }

    const PATCH: &str = "\
diff --git a/src/api.ts b/src/api.ts
index 1..2 100644
--- a/src/api.ts
+++ b/src/api.ts
@@ -1,2 +1,5 @@
+// Code generated by openapi. DO NOT EDIT.
+export interface A {}
+export interface B {}
 const a = 1;
diff --git a/src/copy.ts b/src/copy.ts
index 1..2 100644
--- a/src/copy.ts
+++ b/src/copy.ts
@@ -10,2 +10,22 @@
+one
+two
+three
+four
+five
+six
+seven
+eight
diff --git a/src/session.ts b/src/session.ts
index 1..2 100644
--- a/src/session.ts
+++ b/src/session.ts
@@ -40,3 +40,5 @@ export function open() {
+export async function close(id: string) {
+  return id;
-function stop() {
diff --git a/old name.md b/new name.md
similarity index 100%
rename from old name.md
rename to new name.md
diff --git a/src/removed.ts b/src/removed.ts
deleted file mode 100644
--- a/src/removed.ts
+++ /dev/null
@@ -1,2 +0,0 @@
-// DO NOT EDIT this comment
-const gone = 1;
";

    #[test]
    fn a_structural_change_outranks_a_longer_one_and_a_generated_notice_goes_last() {
        let files = rank_patch(PATCH, &HashSet::new());
        let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "src/session.ts",
                "src/copy.ts",
                "src/removed.ts",
                "new name.md",
                "src/api.ts",
            ]
        );
        assert!(files[4].rank.collapsed);
        assert_eq!(files[2].rank.group, FileGroup::Source);
    }

    #[test]
    fn open_feedback_leads_and_is_never_collapsed() {
        let open = HashSet::from(["src/api.ts".to_owned()]);
        let files = rank_patch(PATCH, &open);
        assert_eq!(files[0].path, "src/api.ts");
        assert!(files[0].rank.open_feedback);
        assert!(!files[0].rank.collapsed);
    }

    #[test]
    fn a_file_missing_from_a_cut_patch_is_ranked_by_its_counts() {
        let files = ordered(
            vec![file("src/a.ts", 500, 0), file("src/session.ts", 2, 1)],
            PATCH,
        );
        assert_eq!(paths(&files), ["src/a.ts", "src/session.ts"]);
    }

    #[test]
    fn quoted_and_binary_paths_are_read() {
        let patch = "diff --git \"a/caf\\303\\251.rs\" \"b/caf\\303\\251.rs\"\nBinary files differ\ndiff --git a/a b.png b/a b.png\nBinary files differ\n";
        let files = scan(patch);
        assert_eq!(files[0].path, "café.rs");
        assert_eq!(files[1].path, "a b.png");
    }
}
