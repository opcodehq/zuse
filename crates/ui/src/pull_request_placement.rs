//! Where review threads and an opened Zuse Review finding sit in a pull
//! request's diff. The one place that turns GitHub's `diffSide` / `line`
//! fields and a finding's side and range into "this diff line": the Code tab's
//! stream, its highlight, its jump target and the Activity tab's location
//! labels all ask here.
use zuse_protocol::{ChangeRequestReviewThread, code_review::FindingSide};

/// A diff line as placement sees it: its number in the base (old) file and in
/// the head (new) file. A deletion has only `old`, an addition only `new`,
/// context both; hunk headers and notices have neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct LineNumbers {
    pub old: Option<u32>,
    pub new: Option<u32>,
}

impl LineNumbers {
    /// The line's number in one version of the file.
    pub(super) fn on(self, side: FindingSide) -> Option<u32> {
        match side {
            FindingSide::Old => self.old,
            FindingSide::New => self.new,
        }
    }
}

/// GitHub's `diffSide`: `LEFT` is the base file, anything else the head.
pub(super) fn thread_side(diff_side: &str) -> FindingSide {
    if diff_side == "LEFT" {
        FindingSide::Old
    } else {
        FindingSide::New
    }
}

/// What sits under a line of the diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Card {
    /// Index into the pull request's review threads.
    Thread(usize),
    /// Index into the comments being written.
    Draft(usize),
}

/// Where a card sits: under the line numbered `line` on `side` of `path`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Anchor {
    pub path: String,
    pub side: FindingSide,
    pub line: u32,
    pub card: Card,
}

impl Anchor {
    pub(super) fn sits_on(&self, path: &str, line: LineNumbers) -> bool {
        self.path == path && line.on(self.side) == Some(self.line)
    }
}

/// Threads with a current line to sit under. Outdated threads (their line is
/// gone from this diff), threads without a line, and threads without comments
/// are left out.
pub(super) fn thread_anchors(threads: &[ChangeRequestReviewThread]) -> Vec<Anchor> {
    threads
        .iter()
        .enumerate()
        .filter(|(_, t)| !t.comments.is_empty() && !t.is_outdated)
        .filter_map(|(thread, t)| {
            Some(Anchor {
                path: t.path.clone(),
                side: thread_side(&t.diff_side),
                line: u32::try_from(t.line?).ok()?,
                card: Card::Thread(thread),
            })
        })
        .collect()
}

/// The cards under one diff line of `path`, in the order given.
pub(super) fn cards_on<'a>(
    anchors: &'a [Anchor],
    path: &'a str,
    line: LineNumbers,
) -> impl Iterator<Item = Card> + 'a {
    anchors
        .iter()
        .filter(move |anchor| anchor.sits_on(path, line))
        .map(|anchor| anchor.card)
}

/// The first and last line a thread was left on, for labels: its current
/// lines, or the original ones once it's outdated.
pub(super) fn thread_lines(thread: &ChangeRequestReviewThread) -> Option<(u64, u64)> {
    let (start, end) = match thread.line {
        Some(end) => (thread.start_line, end),
        None => (thread.original_start_line, thread.original_line?),
    };
    Some((start.unwrap_or(end).min(end), end))
}

/// The lines highlighted after opening a finding: `start..=end` on one side of `path`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Focus {
    pub path: String,
    pub side: FindingSide,
    pub start: u32,
    pub end: u32,
}

impl Focus {
    pub(super) fn new(path: String, side: FindingSide, start: u32, end: u32) -> Self {
        Self {
            path,
            side,
            start,
            end: end.max(start),
        }
    }

    /// Whether a diff line of `path` is one of the focused lines: its number
    /// on the focus's side is in range. A base-side finding never lights an
    /// addition, a head-side one never lights a deletion.
    pub(super) fn covers(&self, path: &str, line: LineNumbers) -> bool {
        self.path == path
            && line
                .on(self.side)
                .is_some_and(|n| (self.start..=self.end).contains(&n))
    }

    /// Whether a diff line is the one to scroll to: the focus's first line.
    pub(super) fn starts_at(&self, path: &str, line: LineNumbers) -> bool {
        self.path == path && line.on(self.side) == Some(self.start)
    }
}
