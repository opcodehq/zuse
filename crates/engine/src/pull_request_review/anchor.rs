//! Where a comment sits in a diff, and where it belongs after the pull request
//! changed. A comment moves only to the same code in the same surroundings:
//! landing on a line that merely looks alike would be worse than not fitting.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use zuse_protocol::code_review::FindingSide;

/// Lines kept on each side of a comment to recognize its surroundings by.
const CONTEXT: usize = 3;
/// Commented lines that say enough by themselves when nothing around them does.
const TELLING_LINES: usize = 3;

/// A comment's lines, with what is needed to find them again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Anchor {
    pub path: String,
    /// The file's name on the base branch, when it was renamed.
    pub old_path: Option<String>,
    pub side: FindingSide,
    pub start: u32,
    pub line: u32,
    pub code: Vec<String>,
    before: Vec<String>,
    after: Vec<String>,
    /// Git's id of the file's content on `side`.
    blob: String,
}

#[derive(Debug, Default)]
struct File {
    path: String,
    old_path: Option<String>,
    old_blob: String,
    new_blob: String,
    hunks: Vec<Hunk>,
}

/// One hunk's lines as each side reads them.
#[derive(Debug, Default)]
struct Hunk {
    old: Vec<(u32, String)>,
    new: Vec<(u32, String)>,
}

impl Hunk {
    fn side(&self, side: FindingSide) -> &[(u32, String)] {
        match side {
            FindingSide::Old => &self.old,
            FindingSide::New => &self.new,
        }
    }
}

/// The files of a unified Git diff.
#[derive(Debug, Default)]
pub(super) struct Patch {
    files: Vec<File>,
}

impl Patch {
    pub fn parse(text: &str) -> Self {
        let mut files: Vec<File> = Vec::new();
        // What the current hunk still has to come, so code that looks like a
        // header isn't read as one.
        let (mut old_left, mut new_left) = (0u32, 0u32);
        let (mut old_no, mut new_no) = (0u32, 0u32);
        for raw in text.split('\n') {
            if old_left > 0 || new_left > 0 {
                let Some(hunk) = files.last_mut().and_then(|file| file.hunks.last_mut()) else {
                    break;
                };
                let marker = raw.chars().next().unwrap_or(' ');
                let code = raw.get(1..).unwrap_or_default();
                let code = code.strip_suffix('\r').unwrap_or(code);
                if matches!(marker, '-' | ' ') {
                    hunk.old.push((old_no, code.to_owned()));
                    old_no += 1;
                    old_left = old_left.saturating_sub(1);
                }
                if matches!(marker, '+' | ' ') {
                    hunk.new.push((new_no, code.to_owned()));
                    new_no += 1;
                    new_left = new_left.saturating_sub(1);
                }
                continue;
            }
            if raw.starts_with("diff --git ") {
                files.push(File::default());
                continue;
            }
            let Some(file) = files.last_mut() else {
                continue;
            };
            if let Some(ranges) = raw.strip_prefix("@@ -").and_then(hunk_ranges) {
                ((old_no, old_left), (new_no, new_left)) = ranges;
                file.hunks.push(Hunk::default());
            } else if let Some(blobs) = raw.strip_prefix("index ") {
                let blobs = blobs.split(' ').next().unwrap_or_default();
                if let Some((old, new)) = blobs.split_once("..") {
                    file.old_blob = old.to_owned();
                    file.new_blob = new.to_owned();
                }
            } else if let Some(path) = raw.strip_prefix("rename from ") {
                file.old_path = Some(unquoted(path));
            } else if let Some(path) = raw.strip_prefix("rename to ") {
                file.path = unquoted(path);
            } else if let Some(path) = raw.strip_prefix("--- ").and_then(side_path) {
                // A deleted file only has this one.
                if file.path.is_empty() {
                    file.path = path;
                }
            } else if let Some(path) = raw.strip_prefix("+++ ").and_then(side_path) {
                file.path = path;
            }
        }
        Self { files }
    }

    /// Note the code at these lines and around them. `None` when they aren't
    /// next to each other in the diff, where GitHub takes no comment either.
    pub fn anchor(&self, path: &str, side: FindingSide, start: u32, line: u32) -> Option<Anchor> {
        let file = self.files.iter().find(|file| file.path == path)?;
        file.hunks
            .iter()
            .find_map(|hunk| file.anchor_in(hunk.side(side), side, start, line))
    }

    /// The same comment in this diff, on whatever lines its code has now.
    pub fn place(&self, anchor: &Anchor) -> Option<Anchor> {
        let file = self.file_of(anchor)?;
        if !anchor.blob.is_empty() && file.blob(anchor.side) == anchor.blob {
            let here = file.hunks.iter().find_map(|hunk| {
                file.anchor_in(
                    hunk.side(anchor.side),
                    anchor.side,
                    anchor.start,
                    anchor.line,
                )
            })?;
            return (here.code == anchor.code).then_some(here);
        }
        let mut best: Option<(usize, bool, Anchor)> = None;
        for hunk in &file.hunks {
            let lines = hunk.side(anchor.side);
            for at in 0..(lines.len() + 1).saturating_sub(anchor.code.len()) {
                if !lines[at..at + anchor.code.len()]
                    .iter()
                    .map(|(_, code)| code)
                    .eq(&anchor.code)
                {
                    continue;
                }
                let (start, line) = (lines[at].0, lines[at + anchor.code.len() - 1].0);
                let Some(here) = file.anchor_in(lines, anchor.side, start, line) else {
                    continue;
                };
                let score = anchor.shared_context(&here);
                match &mut best {
                    Some((most, tied, _)) if *most == score => *tied = true,
                    Some((most, _, _)) if *most > score => {}
                    _ => best = Some((score, false, here)),
                }
            }
        }
        let (score, tied, here) = best?;
        let telling = anchor.code.iter().filter(|code| telling(code)).count();
        let alone = anchor.before.is_empty() && anchor.after.is_empty();
        (!tied && (score > 0 || telling >= TELLING_LINES || (alone && telling > 0))).then_some(here)
    }

    fn file_of(&self, anchor: &Anchor) -> Option<&File> {
        // By the name it has on the base branch first: when it was renamed
        // since, another file may have taken the name it had.
        let base = anchor.old_path.as_deref().unwrap_or(&anchor.path);
        let named = |file: &&File| file.path == anchor.path;
        self.files
            .iter()
            .find(|file| file.old_path.as_deref() == Some(base))
            .or_else(|| self.files.iter().find(named))
    }
}

impl File {
    fn blob(&self, side: FindingSide) -> &str {
        match side {
            FindingSide::Old => &self.old_blob,
            FindingSide::New => &self.new_blob,
        }
    }

    fn anchor_in(
        &self,
        lines: &[(u32, String)],
        side: FindingSide,
        start: u32,
        line: u32,
    ) -> Option<Anchor> {
        let from = lines.iter().position(|(no, _)| *no == start)?;
        let to = lines.iter().position(|(no, _)| *no == line)?;
        if from > to {
            return None;
        }
        let text = |lines: &[(u32, String)]| -> Vec<String> {
            lines.iter().map(|(_, code)| code.clone()).collect()
        };
        Some(Anchor {
            path: self.path.clone(),
            old_path: self.old_path.clone(),
            side,
            start,
            line,
            code: text(&lines[from..=to]),
            before: text(&lines[from.saturating_sub(CONTEXT)..from]),
            after: text(&lines[to + 1..lines.len().min(to + 1 + CONTEXT)]),
            blob: self.blob(side).to_owned(),
        })
    }
}

impl Anchor {
    /// Lines whose code couldn't be read yet.
    pub fn unread(path: String, side: FindingSide, start: u32, line: u32) -> Self {
        Self {
            path,
            old_path: None,
            side,
            start,
            line,
            code: Vec::new(),
            before: Vec::new(),
            after: Vec::new(),
            blob: String::new(),
        }
    }

    pub fn is_unread(&self) -> bool {
        self.code.is_empty()
    }

    /// Telling lines directly around both places that are the same.
    fn shared_context(&self, other: &Self) -> usize {
        let run = |a: &mut dyn Iterator<Item = (&String, &String)>| {
            a.take_while(|(a, b)| a == b)
                .filter(|(a, _)| telling(a))
                .count()
        };
        run(&mut self.before.iter().rev().zip(other.before.iter().rev()))
            + run(&mut self.after.iter().zip(&other.after))
    }
}

/// Code found on so many lines that it doesn't identify one, like a brace.
fn telling(code: &str) -> bool {
    code.chars().filter(|c| c.is_alphanumeric()).count() >= 2
}

/// The first line and the number of lines of each side: `12,3 +14,5 @@ …`.
fn hunk_ranges(text: &str) -> Option<((u32, u32), (u32, u32))> {
    fn range(text: &str) -> Option<(u32, u32)> {
        match text.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((text.parse().ok()?, 1)),
        }
    }
    let mut parts = text.split(' ');
    let old = range(parts.next()?)?;
    let new = range(parts.next()?.strip_prefix('+')?)?;
    Some((old, new))
}

/// The path in a `---` or `+++` line, without its `a/` or `b/`.
fn side_path(text: &str) -> Option<String> {
    let path = unquoted(text.strip_suffix('\t').unwrap_or(text));
    (path != "/dev/null").then(|| {
        path.split_once('/')
            .map_or_else(String::new, |(_, path)| path.to_owned())
    })
}

/// Git quotes paths with unusual characters, with octal escapes for bytes.
fn unquoted(text: &str) -> String {
    let Some(quoted) = text
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
    else {
        return text.to_owned();
    };
    let escapes: HashMap<u8, u8> = [
        (b'a', 0x07),
        (b'b', 0x08),
        (b'f', 0x0c),
        (b'v', 0x0b),
        (b'n', b'\n'),
        (b't', b'\t'),
        (b'r', b'\r'),
        (b'"', b'"'),
        (b'\\', b'\\'),
    ]
    .into();
    let (mut bytes, mut rest) = (Vec::new(), quoted.as_bytes());
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        let octal = rest
            .get(..3)
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        if let Some(byte) = octal {
            bytes.push(byte);
            rest = &rest[3..];
        } else if let Some((&escape, tail)) = rest.split_first() {
            bytes.push(escapes.get(&escape).copied().unwrap_or(escape));
            rest = tail;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use FindingSide::{New, Old};

    /// A diff of one file from numbered hunks: `(old start, new start, lines)`.
    fn diff(blobs: &str, hunks: &[(u32, u32, &[&str])]) -> Patch {
        let mut text = format!(
            "diff --git a/src/app.rs b/src/app.rs\nindex {blobs} 100644\n--- a/src/app.rs\n+++ b/src/app.rs\n"
        );
        for (old, new, lines) in hunks {
            let count = |skip: &str| lines.iter().filter(|line| !line.starts_with(skip)).count();
            text += &format!("@@ -{old},{} +{new},{} @@ fn\n", count("+"), count("-"));
            text += &lines.join("\n");
            text += "\n";
        }
        Patch::parse(&text)
    }

    const BODY: &[&str] = &[
        " fn total(items: &[u32]) -> u32 {",
        "-    0",
        "+    let mut sum = 0;",
        "+    for item in items {",
        "+        sum += item;",
        "+    }",
        "+    sum",
        " }",
    ];

    #[test]
    fn a_comment_follows_its_code_when_lines_are_added_above() {
        let before = diff("1..2", &[(10, 10, BODY)]);
        let anchor = before.anchor("src/app.rs", New, 13, 13).unwrap();
        assert_eq!(anchor.code, ["        sum += item;"]);

        let after = diff(
            "1..3",
            &[(1, 1, &["+use std::fmt;", " mod a;"]), (10, 11, BODY)],
        );
        let moved = after.place(&anchor).unwrap();
        assert_eq!((moved.start, moved.line), (14, 14));
        // From there it can follow again.
        let later = diff("1..4", &[(10, 20, BODY)]);
        assert_eq!(later.place(&moved).unwrap().line, 23);
    }

    #[test]
    fn a_range_and_the_old_side_are_followed_too() {
        let before = diff("1..2", &[(10, 10, BODY)]);
        let range = before.anchor("src/app.rs", New, 12, 14).unwrap();
        let old = before.anchor("src/app.rs", Old, 11, 11).unwrap();
        assert_eq!(old.code, ["    0"]);
        let after = diff("9..3", &[(30, 40, BODY)]);
        let range = after.place(&range).unwrap();
        assert_eq!((range.start, range.line), (42, 44));
        assert_eq!(after.place(&old).unwrap().line, 31);
    }

    #[test]
    fn changed_code_no_longer_fits_and_fits_again_when_it_returns() {
        let before = diff("1..2", &[(10, 10, BODY)]);
        let anchor = before.anchor("src/app.rs", New, 13, 13).unwrap();
        let changed: Vec<&str> = BODY
            .iter()
            .map(|line| match *line {
                "+        sum += item;" => "+        sum = sum.saturating_add(*item);",
                line => line,
            })
            .collect();
        assert_eq!(diff("1..3", &[(10, 10, &changed)]).place(&anchor), None);
        assert_eq!(
            diff("1..4", &[(10, 12, BODY)]).place(&anchor).unwrap().line,
            15
        );
    }

    #[test]
    fn code_that_appears_twice_is_told_apart_by_what_surrounds_it() {
        let before = diff(
            "1..2",
            &[(
                1,
                1,
                &["+first();", "+    close();", "+second();", "+    close();"],
            )],
        );
        let second = before.anchor("src/app.rs", New, 4, 4).unwrap();
        let after = diff(
            "1..3",
            &[(
                1,
                1,
                &[
                    "+zero();",
                    "+first();",
                    "+    close();",
                    "+second();",
                    "+    close();",
                ],
            )],
        );
        assert_eq!(after.place(&second).unwrap().line, 5);
    }

    #[test]
    fn code_that_cannot_be_told_apart_does_not_fit() {
        let before = diff(
            "1..2",
            &[(1, 1, &["+start();", "+    close();", "+end();"])],
        );
        let anchor = before.anchor("src/app.rs", New, 2, 2).unwrap();
        let twice: &[&str] = &["+start();", "+    close();", "+end();"];
        assert_eq!(
            diff("1..3", &[(1, 1, twice), (40, 43, twice)]).place(&anchor),
            None
        );
        // A brace alone, with other code around it, is anyone's.
        let brace = diff("1..2", &[(10, 10, BODY)])
            .anchor("src/app.rs", New, 14, 14)
            .unwrap();
        let elsewhere = diff("1..3", &[(1, 1, &["+    if x {", "+    }", "+    y();"])]);
        assert_eq!(elsewhere.place(&brace), None);
    }

    #[test]
    fn an_unchanged_file_keeps_its_lines_even_with_repeated_code() {
        let lines: &[&str] = &["+x();", "+x();", "+x();"];
        let before = diff("1..2", &[(1, 1, lines)]);
        let anchor = before.anchor("src/app.rs", New, 2, 2).unwrap();
        assert_eq!(
            diff("1..2", &[(1, 1, lines)]).place(&anchor).unwrap().line,
            2
        );
    }

    #[test]
    fn a_comment_needs_lines_that_are_together_in_the_diff() {
        let patch = diff("1..2", &[(1, 1, &["+a();"]), (50, 51, &["+b();"])]);
        assert!(patch.anchor("src/app.rs", New, 1, 51).is_none());
        assert!(patch.anchor("src/app.rs", New, 7, 7).is_none());
        assert!(patch.anchor("src/other.rs", New, 1, 1).is_none());
        assert!(patch.anchor("src/app.rs", Old, 1, 1).is_none());
    }

    #[test]
    fn code_that_looks_like_a_header_stays_code() {
        let patch = Patch::parse(concat!(
            "diff --git a/q.sql b/q.sql\nindex 1..2 100644\n--- a/q.sql\n+++ b/q.sql\n",
            "@@ -1,2 +1,2 @@\n--- drop it\n+++ keep it\n same\n",
            "\\ No newline at end of file\n",
            "diff --git a/gone.rs b/gone.rs\ndeleted file mode 100644\nindex 3..0\n",
            "--- a/gone.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n-old();\n",
        ));
        assert_eq!(
            patch.anchor("q.sql", Old, 1, 1).unwrap().code,
            ["-- drop it"]
        );
        assert_eq!(
            patch.anchor("q.sql", New, 1, 1).unwrap().code,
            ["++ keep it"]
        );
        assert_eq!(patch.anchor("gone.rs", Old, 1, 1).unwrap().code, ["old();"]);
    }

    #[test]
    fn a_renamed_file_keeps_its_comments() {
        let patch = |name: &str, blob: &str| {
            Patch::parse(&format!(
                "diff --git a/old.rs b/{name}\nrename from old.rs\nrename to {name}\nindex 1..{blob} 100644\n--- a/old.rs\n+++ b/{name}\n@@ -1,2 +1,3 @@\n first();\n+second();\n third();\n"
            ))
        };
        let anchor = patch("middle.rs", "2")
            .anchor("middle.rs", New, 2, 2)
            .unwrap();
        let moved = patch("new.rs", "2").place(&anchor).unwrap();
        assert_eq!((moved.path.as_str(), moved.line), ("new.rs", 2));
    }

    #[test]
    fn a_new_file_with_the_old_name_does_not_get_the_comments() {
        let renamed = |name: &str| {
            format!(
                "diff --git a/old.rs b/{name}\nrename from old.rs\nrename to {name}\nindex 1..2 100644\n--- a/old.rs\n+++ b/{name}\n@@ -1,2 +1,3 @@\n first();\n+second();\n third();\n"
            )
        };
        let anchor = Patch::parse(&renamed("app.rs"))
            .anchor("app.rs", New, 2, 2)
            .unwrap();
        let taken = "diff --git a/app.rs b/app.rs\nnew file mode 100644\nindex 0..9\n--- /dev/null\n+++ b/app.rs\n@@ -0,0 +1,3 @@\n+first();\n+second();\n+third();\n";
        let after = Patch::parse(&format!("{taken}{}", renamed("core.rs")));
        assert_eq!(after.place(&anchor).unwrap().path, "core.rs");
    }

    #[test]
    fn quoted_paths_are_read_as_written() {
        assert_eq!(
            unquoted("\"a/caf\\303\\251 \\\"x\\\".rs\""),
            "a/café \"x\".rs"
        );
        assert_eq!(side_path("b/with space.rs\t").unwrap(), "with space.rs");
        assert_eq!(
            unquoted(r#""a/\a\b\t\n\v\f\r.rs""#),
            "a/\x07\x08\t\n\x0b\x0c\r.rs"
        );
    }
}
