//! The Code tab: one continuous review stream of file cards. Each card's
//! header (fold toggle, icon, name and folder, counts, Viewed) unfolds its
//! diff inline beneath it, the current file's header stays pinned while its
//! body scrolls, and the toolbar's Files and Commits menus find a file or
//! narrow the diff to one commit.
use super::placement::{self, Focus, LineNumbers, ThreadAnchor};
use super::*;
use crate::localization::message as tr;
use std::ops::Range;
use zuse_i18n::messages as msg;

/// The stream's and toolbar's inset from the pane edges.
const STREAM_PAD_X: f32 = 16.0;
const TREE_ROW_HEIGHT: f32 = 24.0;
const TREE_INDENT: f32 = 12.0;
const PICKER_WIDTH: f32 = 320.0;
const PICKER_HEIGHT: f32 = 320.0;
/// Each file is a card inset from the pane edges, level with the pane's
/// toolbar above. Folded files run together as one list, split by hairlines;
/// an unfolded file stands apart as its own card, a step from its neighbours.
const CARD_INSET_X: f32 = 8.0;
const CARD_RADIUS: f32 = 8.0;
const CARD_GAP: f32 = 8.0;
/// Room above the first card, below the toolbar.
const CARD_TOP: f32 = 6.0;
/// The Files/Commits bar over the stream, and its space from the pane's
/// toolbar; the Files picker opens just below it.
const TOOLBAR_HEIGHT: f32 = 36.0;
const TOOLBAR_TOP: f32 = 6.0;
const PICKER_TOP: f32 = TOOLBAR_TOP + TOOLBAR_HEIGHT + 4.0;

/// Frosted pinned header: blur and veil strong enough to erase the text
/// scrolling under it, light enough to keep the header rows' tone.
const STICKY_BLUR: f32 = 32.0;
const STICKY_VEIL: f32 = 0.18;
fn stream_frame(content: impl IntoElement) -> impl IntoElement {
    // Files are cards on the pane; the frame itself draws nothing.
    div()
        .id("pr-code-viewport")
        .debug_selector(|| "pr-code-viewport".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(content)
}

fn stream_viewport() -> gpui::Stateful<gpui::Div> {
    div()
        .id("pr-code-scroll")
        .debug_selector(|| "pr-code-scroll".into())
        .relative()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
}

/// One entry of the virtualized review stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StreamRow {
    /// A file's header (fold toggle, path, counts).
    File(usize),
    /// A unified notice, hunk header, or line: an index into the patch rows.
    Row(usize),
    /// A split row: a file and an index into its cached pairs.
    Pair(usize, usize),
    /// A review thread, shown under the line it's anchored to: an index into
    /// the pull request's review threads.
    Thread(usize),
}

/// A patch row's numbers in the base and head file; none for headers and notices.
fn line_numbers(row: &CodeRow) -> LineNumbers {
    match row.role {
        RowRole::Line => LineNumbers {
            old: row.old,
            new: row.new,
        },
        _ => LineNumbers::default(),
    }
}

/// What a focused stream row highlights: a whole unified row, or one column
/// of a split pair (the left one for the base, the right one for the head).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Highlight {
    Row,
    Column(zuse_protocol::code_review::FindingSide),
}

/// Whether stream `row` of `file` shows a focused line, and where.
fn highlight(diff: &ParsedDiff, file: usize, focus: &Focus, row: StreamRow) -> Option<Highlight> {
    let path = &diff.files.get(file)?.0;
    let covers = |ix: Option<u32>| {
        ix.and_then(|ix| diff.rows.get(ix as usize))
            .is_some_and(|row| focus.covers(path, line_numbers(row)))
    };
    match row {
        StreamRow::Row(ix) => covers(Some(ix as u32)).then_some(Highlight::Row),
        StreamRow::Pair(f, pair) => {
            let (left, right) = *diff.pairs.get(f)?.get(pair)?;
            let column = match focus.side {
                zuse_protocol::code_review::FindingSide::Old => left,
                zuse_protocol::code_review::FindingSide::New => right,
            };
            covers(column).then_some(Highlight::Column(focus.side))
        }
        _ => None,
    }
}

/// Flatten every file into stream rows plus each file's span. A folded
/// file contributes only its header.
pub(super) fn stream(
    diff: &ParsedDiff,
    split: bool,
    collapsed: &std::collections::HashSet<usize>,
    anchors: &[ThreadAnchor],
) -> (Vec<StreamRow>, Vec<Range<usize>>) {
    let mut rows = Vec::with_capacity(diff.rows.len() + anchors.len());
    let mut ranges = Vec::with_capacity(diff.files.len());
    // The threads under one patch row, matched on its file, side and line number.
    let threads_at = |path: &str, row: Option<u32>| -> Vec<StreamRow> {
        let Some(row) = row.and_then(|r| diff.rows.get(r as usize)) else {
            return vec![];
        };
        placement::threads_on(anchors, path, line_numbers(row))
            .map(StreamRow::Thread)
            .collect()
    };
    for (file, (path, start)) in diff.files.iter().enumerate() {
        let first = rows.len();
        rows.push(StreamRow::File(file));
        if !collapsed.contains(&file) {
            if split {
                for (pair, (left, right)) in diff.pairs.get(file).into_iter().flatten().enumerate()
                {
                    rows.push(StreamRow::Pair(file, pair));
                    rows.extend(threads_at(path, *right));
                    if left != right {
                        rows.extend(threads_at(path, *left));
                    }
                }
            } else {
                let end = diff
                    .files
                    .get(file + 1)
                    .map_or(diff.rows.len(), |(_, end)| *end);
                for ix in start + 1..end {
                    rows.push(StreamRow::Row(ix));
                    rows.extend(threads_at(path, Some(ix as u32)));
                }
            }
        }
        ranges.push(first..rows.len());
    }
    (rows, ranges)
}

/// Room above a file header inside its stream row: the first card's top
/// margin. Later cards are spaced by the gap below the previous one.
fn header_divider(file: usize) -> f32 {
    if file == 0 { CARD_TOP } else { 0.0 }
}

/// "14 unmodified lines" for the gap a hunk header skips: the lines before
/// it that no earlier hunk of the file covers. `None` when nothing's skipped
/// or the header can't be read.
fn unmodified_before(header: &str, previous: Option<&str>) -> Option<u32> {
    // "@@ -12,7 +12,8 @@ context": the old side's start and length.
    fn old_range(header: &str) -> Option<(u32, u32)> {
        let old = header.strip_prefix("@@ -")?.split_whitespace().next()?;
        let mut parts = old.splitn(2, ',');
        let start = parts.next()?.parse().ok()?;
        let len = parts.next().map_or(Some(1), |n| n.parse().ok())?;
        Some((start, len))
    }
    let (start, _) = old_range(header)?;
    let covered = match previous {
        Some(previous) => {
            let (prev_start, prev_len) = old_range(previous)?;
            prev_start + prev_len
        }
        None => 1,
    };
    start.checked_sub(covered).filter(|gap| *gap > 0)
}

/// A quiet rule across the card for the lines a hunk skips; just a little
/// air when it skips none (a file's first hunk at its first line).
fn unmodified_separator(lines: Option<u32>, theme: &Theme) -> AnyElement {
    let Some(lines) = lines else {
        return div().h(px(6.0)).w_full().flex_none().into_any_element();
    };
    let rule = || div().flex_1().h(px(1.0)).bg(theme.hairline(0.06));
    div()
        .h(px(28.0))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(Theme::SPACE_LG))
        .text_size(crate::typography::text_xs())
        .text_color(theme.text_faint)
        .child(rule())
        .child(div().flex_none().child(format!(
            "{lines} unmodified {}",
            if lines == 1 { "line" } else { "lines" }
        )))
        .child(rule())
        .into_any_element()
}

/// The file whose span holds stream row `row`.
fn file_at(ranges: &[Range<usize>], row: usize) -> Option<usize> {
    ranges
        .partition_point(|range| range.start <= row)
        .checked_sub(1)
}

pub(super) fn code_gutter(rows: &[CodeRow]) -> f32 {
    let digits = rows
        .iter()
        .flat_map(|row| [row.old, row.new])
        .flatten()
        .map(|number| number.checked_ilog10().unwrap_or(0) as usize + 1)
        .max()
        .unwrap_or(1);
    (digits as f32 * 6.6 + 14.0).max(crate::changes::GUTTER_WIDTH)
}

fn diff_line(row: &CodeRow) -> crate::changes::DiffLine {
    crate::changes::DiffLine {
        kind: row.kind,
        old_no: row.old,
        new_no: row.new,
        text: row.text.to_string(),
    }
}

/// Cache index pairs once per patch, using the Changes pane's hunk pairing.
pub(super) fn split_files(
    rows: &[CodeRow],
    files: &[(String, usize)],
) -> Vec<Vec<crate::changes::LinePair>> {
    files
        .iter()
        .enumerate()
        .map(|(file, (_, start))| {
            let end = files.get(file + 1).map_or(rows.len(), |(_, start)| *start);
            let mut cursor = start + 1; // The path is the file's header row.
            let mut pairs = Vec::new();
            while cursor < end {
                if rows[cursor].role != RowRole::Line {
                    pairs.push((Some(cursor as u32), Some(cursor as u32)));
                    cursor += 1;
                    continue;
                }
                let first = cursor;
                while cursor < end && rows[cursor].role == RowRole::Line {
                    cursor += 1;
                }
                let lines = rows[first..cursor]
                    .iter()
                    .map(diff_line)
                    .collect::<Vec<_>>();
                pairs.extend(crate::changes::split_pairs(&lines).into_iter().map(
                    |(left, right)| {
                        (
                            left.map(|i| i + first as u32),
                            right.map(|i| i + first as u32),
                        )
                    },
                ));
            }
            pairs
        })
        .collect()
}

/// Directory rows and file rows of the tree, in patch order. A directory
/// row names the whole path segment it stands for, so single-child chains
/// (`crates/ui/src`) stay one row, as in GitHub's file tree.
#[derive(Debug, PartialEq, Eq)]
enum TreeEntry<'a> {
    Directory {
        path: &'a str,
        depth: usize,
    },
    File {
        index: usize,
        name: &'a str,
        depth: usize,
    },
}

fn tree<'a>(files: &'a [(String, usize)], query: &str) -> Vec<TreeEntry<'a>> {
    let mut entries = Vec::new();
    let mut current: Option<&str> = None;
    // The stream may be in review order; the tree is always by folder, so
    // each one has a single heading.
    let mut files: Vec<(usize, &(String, usize))> = files.iter().enumerate().collect();
    files.sort_by(|(_, a), (_, b)| super::folder_order(&a.0).cmp(&super::folder_order(&b.0)));
    for (index, (path, _)) in files {
        if !query.is_empty() && !path.to_lowercase().contains(query) {
            continue;
        }
        let (directory, name) = match path.rsplit_once('/') {
            Some((directory, name)) => (Some(directory), name),
            None => (None, path.as_str()),
        };
        if directory != current {
            if let Some(path) = directory {
                entries.push(TreeEntry::Directory { path, depth: 0 });
            }
            current = directory;
        }
        entries.push(TreeEntry::File {
            index,
            name,
            depth: usize::from(directory.is_some()),
        });
    }
    entries
}

pub(super) fn counts(additions: u64, deletions: u64, size: f32, theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .gap(px(6.0))
        .font_family(theme.font_mono.clone())
        .text_size(px(size))
        .when(additions > 0, |el| {
            el.child(
                div()
                    .text_color(crate::changes::add_color(theme))
                    .child(format!("+{additions}")),
            )
        })
        .when(deletions > 0, |el| {
            el.child(
                div()
                    .text_color(crate::changes::del_color(theme))
                    .child(format!("−{deletions}")),
            )
        })
}

/// A file's change as a small outlined square: plus for added, a dot for
/// modified, a bar for deleted, an arrow for renamed.
pub(crate) fn status_badge(
    status: crate::changes::FileStatus,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    use crate::changes::FileStatus;
    let (label, color) = match status {
        FileStatus::Added => ("Added", theme.success),
        FileStatus::Modified => ("Modified", theme.warning),
        FileStatus::Deleted => ("Deleted", theme.danger),
        FileStatus::Renamed => ("Renamed", theme.text_muted),
    };
    let mark = match status {
        FileStatus::Added => crate::icons::icon(crate::icons::PLUS)
            .size(px(10.0))
            .text_color(color)
            .into_any_element(),
        FileStatus::Renamed => crate::icons::icon(crate::icons::ARROW_RIGHT)
            .size(px(10.0))
            .text_color(color)
            .into_any_element(),
        FileStatus::Modified => div()
            .size(px(5.0))
            .rounded_full()
            .bg(color)
            .into_any_element(),
        FileStatus::Deleted => div()
            .w(px(6.0))
            .h(px(1.5))
            .rounded_full()
            .bg(color)
            .into_any_element(),
    };
    div()
        .id(SharedString::from(format!("pr-file-status-{label}")))
        .size(px(14.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .border_1()
        .border_color(color.opacity(0.85))
        .tip(label)
        .child(mark)
}

impl PullRequestDetailPage {
    /// Rebuild the stream after the patch, layout, or folds change, keeping
    /// the file at the top of the viewport in place.
    pub(super) fn rebuild_stream(&mut self, cx: &mut Context<Self>) {
        let Some(diff) = &self.diff else {
            return;
        };
        let anchor = self.active_file();
        let threads = placement::thread_anchors(
            self.detail
                .as_ref()
                .and_then(|d| d.review_threads.as_deref())
                .unwrap_or_default(),
        );
        let (rows, ranges) = stream(diff, self.review.split, &self.review.collapsed, &threads);
        self.review.anchors = threads;
        self.review.list.reset(rows.len());
        self.review.stream = Rc::new(rows);
        self.review.ranges = ranges;
        self.review.horizontal.set_offset(gpui::Point::default());
        if let Some(file) = anchor.filter(|file| *file > 0) {
            self.scroll_to_file(file);
        }
        cx.notify();
    }

    /// Rebuild the stream when review threads were added, resolved away, or moved.
    pub(super) fn sync_review_threads(&mut self, cx: &mut Context<Self>) {
        if self.diff.is_none() {
            return;
        }
        let threads = placement::thread_anchors(
            self.detail
                .as_ref()
                .and_then(|d| d.review_threads.as_deref())
                .unwrap_or_default(),
        );
        if threads != self.review.anchors {
            self.rebuild_stream(cx);
        }
    }

    /// Whether a stream row shows a line inside the highlighted review finding, and where.
    fn focused(&self, index: usize, row: StreamRow) -> Option<Highlight> {
        let (Some(focus), Some(diff)) = (&self.review.focus, &self.diff) else {
            return None;
        };
        highlight(diff, file_at(&self.review.ranges, index)?, focus, row)
    }

    /// A review thread under its line: each comment's author, time and body, as
    /// in the Activity tab, in a card aligned with the code column.
    fn diff_thread(
        &self,
        ix: usize,
        gutter: f32,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(detail) = &self.detail else {
            return div().into_any_element();
        };
        let threads = detail.review_threads.as_deref().unwrap_or_default();
        let Some(thread) = threads.get(ix) else {
            return div().into_any_element();
        };
        let first = thread_base(detail, ix);
        let mut card = div()
            .id(("pr-diff-thread", ix))
            .debug_selector(move || format!("pr-diff-thread-{ix}"))
            .flex()
            .flex_col()
            .border_1()
            .border_color(theme.border)
            .rounded(px(8.0))
            .bg(theme.glass())
            .overflow_hidden();
        for (k, comment) in thread.comments.iter().enumerate() {
            let body = match self.activity_bodies.get(first + k) {
                Some(tree) => rich_text(
                    tree,
                    format!("{}diff-thread-{ix}-{k}", self.selection_prefix),
                    &self.url,
                    theme,
                    window,
                    self.diagrams.clone(),
                    cx.weak_entity(),
                    false,
                ),
                None => div()
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text)
                    .child(comment.body.clone())
                    .into_any_element(),
            };
            card = card.child(
                div()
                    .when(k > 0, |el| el.border_t_1().border_color(theme.border))
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(crate::typography::text_xs())
                            .child(
                                div()
                                    .text_color(theme.text)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(comment.author.login.clone()),
                            )
                            .child(
                                div()
                                    .text_color(theme.text_faint)
                                    .child(activity_time(&comment.created_at)),
                            )
                            .when(k == 0 && thread.is_resolved, |el| {
                                el.child(div().text_color(theme.text_faint).child("Resolved"))
                            }),
                    )
                    .child(body),
            );
        }
        div()
            .w_full()
            // Level with the code, past the line number.
            .pl(px(crate::changes::ACCENT_BAR_WIDTH
                + gutter
                + if self.review.split {
                    crate::changes::SPLIT_MARKER_WIDTH
                } else {
                    8.0
                }))
            .pr(px(12.0))
            .py(px(8.0))
            .when(thread.is_resolved, |el| el.opacity(0.6))
            .child(card)
            .into_any_element()
    }

    /// The file under the top of the viewport, or the one just jumped to
    /// (the last files may be too short to reach the top).
    pub(super) fn active_file(&self) -> Option<usize> {
        if self.review.ranges.is_empty() {
            return None;
        }
        self.review
            .jumped
            .or_else(|| {
                file_at(
                    &self.review.ranges,
                    self.review.list.logical_scroll_top().item_ix,
                )
            })
            .map(|file| file.min(self.review.ranges.len() - 1))
    }

    fn scroll_to_file(&self, file: usize) {
        if let Some(range) = self.review.ranges.get(file) {
            // Land just below the divider every header after the first
            // carries, so it never doubles the stream card's own border.
            self.review.list.scroll_to(gpui::ListOffset {
                item_ix: range.start,
                offset_in_item: px(header_divider(file)),
            });
        }
    }

    /// Arrow keys in the file tree: the previous or next file it shows.
    fn step_tree(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let files: Vec<usize> = tree(&self.parsed_diff().files, &self.file_query)
            .into_iter()
            .filter_map(|entry| match entry {
                TreeEntry::File { index, .. } => Some(index),
                TreeEntry::Directory { .. } => None,
            })
            .collect();
        let current = self
            .active_file()
            .and_then(|file| files.iter().position(|index| *index == file));
        let next = match (key, current) {
            ("down", Some(at)) => (at + 1).min(files.len().saturating_sub(1)),
            ("up", Some(at)) => at.saturating_sub(1),
            ("down" | "up" | "home", None) | ("home", _) => 0,
            ("end", _) => files.len().saturating_sub(1),
            _ => return false,
        };
        if let Some(index) = files.get(next) {
            self.select_code_file(*index, cx);
        }
        true
    }

    pub(super) fn select_code_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.review.ranges.len() {
            return;
        }
        // Picking a file opens its diff in place.
        if self.review.collapsed.remove(&index) {
            self.review.jumped = None;
            self.rebuild_stream(cx);
        }
        self.scroll_to_file(index);
        self.review.jumped = Some(index);
        cx.notify();
    }

    /// Open the focused finding's file in the review stream and scroll to its
    /// first line on the finding's side (or the file's header). Returns false
    /// when nothing is focused, the diff isn't loaded or doesn't contain the file.
    pub(super) fn jump_to_focus(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(focus) = self.review.focus.clone() else {
            return false;
        };
        let Some(file) = self
            .diff
            .as_ref()
            .and_then(|diff| diff.files.iter().position(|(p, _)| *p == focus.path))
        else {
            return false;
        };
        if self.review.collapsed.remove(&file) {
            self.rebuild_stream(cx);
        }
        let target = self.review.ranges.get(file).cloned().and_then(|range| {
            let diff = self.diff.as_ref()?;
            let starts = |ix: Option<u32>| {
                ix.and_then(|ix| diff.rows.get(ix as usize))
                    .is_some_and(|row| focus.starts_at(&focus.path, line_numbers(row)))
            };
            range.clone().find(|&ix| match self.review.stream.get(ix) {
                Some(StreamRow::Row(row)) => starts(Some(*row as u32)),
                Some(StreamRow::Pair(f, pair)) => diff
                    .pairs
                    .get(*f)
                    .and_then(|pairs| pairs.get(*pair))
                    .is_some_and(|(left, right)| starts(*left) || starts(*right)),
                _ => false,
            })
        });
        match target {
            Some(ix) => self.review.list.scroll_to(gpui::ListOffset {
                item_ix: ix.saturating_sub(4),
                offset_in_item: px(0.0),
            }),
            None => self.scroll_to_file(file),
        }
        self.review.jumped = Some(file);
        cx.notify();
        true
    }

    fn toggle_fold(&mut self, file: usize, cx: &mut Context<Self>) {
        if !self.review.collapsed.remove(&file) {
            self.review.collapsed.insert(file);
        }
        // Keep the toggled header where the reader is looking.
        let anchor = self.active_file();
        self.review.jumped = None;
        self.rebuild_stream(cx);
        if anchor == Some(file) {
            self.scroll_to_file(file);
        }
    }

    /// Mark a file viewed (folding it away, as a reviewer moves on) or not.
    fn toggle_viewed(&mut self, file: usize, cx: &mut Context<Self>) {
        let Some(path) = self
            .parsed_diff()
            .files
            .get(file)
            .map(|(path, _)| path.clone())
        else {
            return;
        };
        let viewed = !self.review.viewed.remove(&path);
        if viewed {
            self.review.viewed.insert(path);
        }
        self.cache.borrow_mut().viewed.insert(
            (self.target.clone(), self.url.clone()),
            self.review.viewed.clone(),
        );
        if viewed && !self.review.collapsed.contains(&file) {
            self.toggle_fold(file, cx);
        } else {
            cx.notify();
        }
    }

    fn toggle_all_folds(&mut self, cx: &mut Context<Self>) {
        if self.review.collapsed.len() == self.review.ranges.len() {
            self.review.collapsed.clear();
        } else {
            self.review.collapsed = (0..self.review.ranges.len()).collect();
        }
        self.review.jumped = None;
        self.rebuild_stream(cx);
    }

    /// A stream row. The list owns virtualization; rows are pure functions
    /// of the cached patch.
    pub(super) fn render_code_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let Some(row) = self.review.stream.get(index).copied() else {
            return div().into_any_element();
        };
        let Some(diff) = &self.diff else {
            return div().into_any_element();
        };
        let text_width = self.code_text_width(&theme, window);
        let gutter = diff.gutter;
        let rows = &diff.rows;
        // The hunk header before `ix` in the same file, for the gap it skips.
        let previous_hunk = |ix: usize| -> Option<&str> {
            rows[..ix]
                .iter()
                .rev()
                .take_while(|row| row.role != RowRole::File)
                .find(|row| row.role == RowRole::Hunk)
                .map(|row| row.text.as_ref())
        };
        let meta = |row: &CodeRow, ix: usize, theme: &Theme| match row.role {
            RowRole::Hunk => Some(unmodified_separator(
                unmodified_before(&row.text, previous_hunk(ix)),
                theme,
            )),
            RowRole::Notice => Some(crate::changes::notice_row(row.text.to_string(), theme)),
            RowRole::Line if row.kind == crate::changes::LineKind::Meta => Some(
                crate::changes::readonly_diff_line(&diff_line(row), &[], theme, gutter),
            ),
            _ => None,
        };
        let rendered = match row {
            StreamRow::File(file) => self.file_header(file, false, &theme, cx),
            StreamRow::Row(ix) => {
                let row = &rows[ix];
                meta(row, ix, &theme).unwrap_or_else(|| {
                    div()
                        .debug_selector(move || format!("pr-unified-row-{index}"))
                        .child(crate::changes::readonly_single_gutter_line(
                            &diff_line(row),
                            &row.spans,
                            &theme,
                            gutter,
                        ))
                        .into_any_element()
                })
            }
            StreamRow::Pair(file, pair) => {
                let (left, right) = diff.pairs[file][pair];
                let first_ix = left.or(right).unwrap_or_default() as usize;
                let first = &rows[first_ix];
                meta(first, first_ix, &theme).unwrap_or_else(|| {
                    let left_row = left.map(|i| &rows[i as usize]);
                    let right_row = right.map(|i| &rows[i as usize]);
                    let left_line = left_row.map(diff_line);
                    let right_line = right_row.map(diff_line);
                    crate::changes::readonly_split_line(
                        left_line
                            .as_ref()
                            .zip(left_row)
                            .map(|(line, row)| (line, row.spans.as_slice())),
                        right_line
                            .as_ref()
                            .zip(right_row)
                            .map(|(line, row)| (line, row.spans.as_slice())),
                        &theme,
                        gutter,
                        text_width,
                        &self.review.horizontal,
                        index,
                    )
                })
            }
            StreamRow::Thread(ix) => self.diff_thread(ix, gutter, &theme, window, cx),
        };
        let tint = theme.warning.opacity(0.10);
        let rendered = match self.focused(index, row) {
            Some(Highlight::Row) => div()
                .debug_selector(move || format!("pr-focus-row-{index}"))
                .bg(tint)
                .child(rendered)
                .into_any_element(),
            // A split pair tints only the column the finding is in: base on the left, head on the right.
            Some(Highlight::Column(side)) => div()
                .debug_selector(move || format!("pr-focus-row-{index}"))
                .relative()
                .child(rendered)
                .child(
                    div()
                        .debug_selector(move || format!("pr-focus-column-{index}-{side:?}"))
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(gpui::relative(0.5))
                        .map(|el| match side {
                            zuse_protocol::code_review::FindingSide::Old => el.left_0(),
                            zuse_protocol::code_review::FindingSide::New => el.right_0(),
                        })
                        .bg(tint),
                )
                .into_any_element(),
            None => rendered,
        };
        // Every row is a slice of its file's card: the header rounds the
        // top, the last row the bottom, and a gap follows.
        let file = file_at(&self.review.ranges, index).unwrap_or(0);
        let range = self
            .review
            .ranges
            .get(file)
            .cloned()
            .unwrap_or(index..index + 1);
        let (first, last) = (index == range.start, index + 1 == range.end);
        // A folded file joins the folded files beside it in one card; an
        // unfolded one is a card of its own.
        let folded = |file: usize| self.review.collapsed.contains(&file);
        let file_count = self.review.ranges.len();
        let opens_card = file == 0 || !folded(file) || !folded(file - 1);
        let closes_card = file + 1 >= file_count || !folded(file) || !folded(file + 1);
        let (top, bottom) = (first && opens_card, last && closes_card);
        let card = div()
            .bg(theme.card_bg())
            .overflow_hidden()
            .when(top, |el| el.rounded_t(px(CARD_RADIUS)))
            .when(bottom, |el| el.rounded_b(px(CARD_RADIUS)))
            .when(first && !opens_card, |el| {
                el.child(
                    div()
                        .mx(px(STREAM_PAD_X - 4.0))
                        .h(px(1.0))
                        .bg(theme.card_divider()),
                )
            })
            .child(rendered);
        div()
            .px(px(CARD_INSET_X))
            .when(first, |el| el.pt(px(header_divider(file))))
            .when(bottom, |el| el.pb(px(CARD_GAP)))
            .when(index + 1 == self.review.stream.len(), |el| {
                el.pb(px(PAGE_END_PAD))
            })
            .child(card)
            .into_any_element()
    }

    /// The shared horizontal extent of every code plane in the stream.
    fn code_text_width(&self, theme: &Theme, window: &Window) -> f32 {
        let mono = gpui::font(theme.font_mono.clone());
        let size = px(crate::changes::diff_text_size(theme));
        let text = window.text_system();
        let advance = text
            .ch_advance(text.resolve_font(&mono), size)
            .map(|advance| advance.as_f32())
            .unwrap_or(size.as_f32() * 0.6);
        // Slack covers ligatures and wide glyphs the column count misses.
        self.parsed_diff().columns as f32 * advance * 1.05
    }

    fn file_header(
        &self,
        file: usize,
        sticky: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = self
            .parsed_diff()
            .files
            .get(file)
            .map(|(path, _)| path.clone())
            .unwrap_or_default();
        let collapsed = self.review.collapsed.contains(&file);
        let viewed = self.review.viewed.contains(&path);
        let (additions, deletions) = self
            .parsed_diff()
            .stats
            .get(file)
            .copied()
            .unwrap_or_default();
        let status = self
            .parsed_diff()
            .statuses
            .get(file)
            .copied()
            .unwrap_or(crate::changes::FileStatus::Modified);
        let paint = crate::changes::sticky_file_header_paint(theme);
        // Frosted: the pinned copy blurs what scrolls beneath it and keeps the
        // rows' own translucent wash, so both read as one header. Opaque
        // surfaces need the solid equivalent to hide the rows. A folded row
        // rests on the page itself, like a list item.
        // In the stream the header is the top of its card, which supplies
        // the fill.
        let (rest, hover) = if sticky && !theme.is_frost() {
            (paint.rest_bg, paint.hover_bg)
        } else {
            (theme.ink(0.0), theme.ink(0.03))
        };
        let prefix = if sticky {
            "pr-sticky-file"
        } else {
            "pr-file-header"
        };
        let copy_path = path.clone();
        div()
            .id(SharedString::from(format!("{prefix}-{file}")))
            .debug_selector(move || format!("{prefix}-{file}"))
            .role(gpui::Role::Button)
            .aria_label(format!(
                "{path}, {}",
                if collapsed { "collapsed" } else { "expanded" }
            ))
            .aria_expanded(!collapsed)
            .tab_index(0)
            .w_full()
            .h(px(crate::changes::FILE_HEADER_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pl(px(STREAM_PAD_X - 4.0))
            .pr(px(STREAM_PAD_X - 6.0))
            .bg(rest)
            .when(sticky, |el| {
                el.border_b_1()
                    .border_color(paint.border)
                    .block_mouse_except_scroll()
            })
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .focus_visible(|style| style.border_2().border_color(theme.accent))
            .on_click(cx.listener(move |page, _, _, cx| page.toggle_fold(file, cx)))
            .child(
                crate::icons::icon(if collapsed {
                    crate::icons::ALT_ARROW_RIGHT
                } else {
                    crate::icons::ALT_ARROW_DOWN
                })
                .size(px(13.0))
                .flex_none()
                .text_color(theme.text_muted.opacity(0.8)),
            )
            .child(
                crate::file_icons::icon(
                    crate::file_icons::FileIconIdentity::file(&path),
                    theme.appearance,
                )
                .size(px(14.0))
                .flex_none(),
            )
            .child({
                // The file name leads; its folder follows quietly and gives
                // up its leading folders first when space runs out.
                let (folder, name) = match path.rsplit_once('/') {
                    Some((folder, name)) => (format!("{folder}/"), name.to_owned()),
                    None => (String::new(), path.clone()),
                };
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .flex_none()
                            .max_w(gpui::relative(0.7))
                            .truncate()
                            .text_size(crate::typography::text_sm())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if viewed { theme.text_muted } else { theme.text })
                            .child(name),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis_start()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(folder),
                    )
            })
            .when(status != crate::changes::FileStatus::Modified, |el| {
                el.child(
                    div()
                        .flex_none()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(match status {
                            crate::changes::FileStatus::Added => "added",
                            crate::changes::FileStatus::Deleted => "deleted",
                            crate::changes::FileStatus::Renamed => "renamed",
                            crate::changes::FileStatus::Modified => "",
                        }),
                )
            })
            // Unfolded, the row heads a diff and offers its path.
            .when(!collapsed, |el| {
                el.child(
                    action("pr-copy-path", "Copy path", theme).on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_path.clone()));
                    }),
                )
            })
            .child(counts(additions, deletions, 12.0, theme))
            .child(
                div()
                    .id(SharedString::from(format!("{prefix}-viewed-{file}")))
                    .debug_selector(move || format!("{prefix}-viewed-{file}"))
                    .role(gpui::Role::CheckBox)
                    .aria_label(format!("Mark {path} as viewed"))
                    .aria_toggled(if viewed {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .tab_index(0)
                    .flex_none()
                    .h(px(24.0))
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(5.0))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .hover(|style| style.text_color(theme.text))
                    .child(
                        div()
                            .size(px(14.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(3.0))
                            .border_1()
                            .border_color(theme.border_strong)
                            .when(viewed, |el| {
                                el.bg(theme.accent).border_color(theme.accent).child(
                                    crate::icons::icon(crate::icons::CHECK)
                                        .size(px(11.0))
                                        .text_color(theme.on_accent),
                                )
                            }),
                    )
                    .child(tr(cx, msg::chat::changes_review_viewed))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.toggle_viewed(file, cx);
                    })),
            )
            .into_any_element()
    }

    /// The current file's header, pinned over the stream while its body
    /// scrolls and pushed up by the next file's header.
    fn sticky_header(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let top = self.review.list.logical_scroll_top();
        let file = file_at(&self.review.ranges, top.item_ix)?;
        let range = self.review.ranges.get(file)?;
        if !range.contains(&top.item_ix)
            || (top.item_ix == range.start && top.offset_in_item <= px(header_divider(file)))
        {
            return None;
        }
        let next = self.review.ranges.get(file + 1).and_then(|next| {
            let bounds = self.review.list.bounds_for_item(next.start)?;
            Some((bounds.origin.y - self.review.list.viewport_bounds().origin.y).as_f32())
        });
        let header = self.file_header(file, true, theme, cx);
        // A faint veil of the content plane melts the blurred glyphs beneath
        // without lifting the header above the rows' own tone.
        let header = if theme.is_frost() {
            div()
                .w_full()
                .bg(theme.bg.opacity(STICKY_VEIL))
                .child(header)
                .into_any_element()
        } else {
            header
        };
        Some(
            // Inset like the cards, so the pinned header sits on its own.
            div()
                .absolute()
                .top(px(crate::changes::sticky_header_push_offset(next)))
                .left(px(CARD_INSET_X))
                .right(px(CARD_INSET_X))
                .rounded_t(px(CARD_RADIUS))
                .overflow_hidden()
                .child(crate::frost::layered(crate::frost::frosted(
                    CARD_RADIUS,
                    STICKY_BLUR,
                    header,
                )))
                .into_any_element(),
        )
    }

    fn file_tree(
        &self,
        active: Option<usize>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entries = tree(&self.parsed_diff().files, &self.file_query);
        let mut list = div()
            .id("pr-file-list")
            .debug_selector(|| "pr-file-list".into())
            .role(gpui::Role::Tree)
            .aria_label(tr(cx, msg::projects::diff_pane_changed_files))
            .track_focus(&self.tree_focus)
            .rounded(px(6.0))
            // A resting transparent ring, so focusing never shifts the rows.
            .border_2()
            .border_color(gpui::transparent_black())
            .focus_visible(|style| style.border_color(theme.accent))
            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                if page.step_tree(&event.keystroke.key, cx) {
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.review.tree_scroll)
            .flex()
            .flex_col()
            .pt(px(2.0))
            .pb(px(4.0));
        let loading = self.diff.is_none();
        if loading {
            list = list.child(crate::pull_request_skeleton::tree(
                cx.entity_id(),
                theme,
                cx,
            ));
        } else if entries.is_empty() {
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(tr(cx, msg::projects::diff_pane_no_matching_files)),
            );
        }
        for entry in entries {
            list = list.child(match entry {
                TreeEntry::Directory { path, depth } => div()
                    .h(px(TREE_ROW_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(8.0 + depth as f32 * TREE_INDENT))
                    .pr(px(8.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(
                        crate::file_icons::icon(
                            crate::file_icons::FileIconIdentity::directory(path, true),
                            theme.appearance,
                        )
                        .size(px(14.0))
                        .flex_none(),
                    )
                    .child(div().min_w_0().truncate().child(path.to_owned()))
                    .into_any_element(),
                TreeEntry::File { index, name, depth } => {
                    let selected = active == Some(index);
                    let (additions, deletions) = self
                        .parsed_diff()
                        .stats
                        .get(index)
                        .copied()
                        .unwrap_or_default();
                    let path = &self.parsed_diff().files[index].0;
                    div()
                        .id(SharedString::from(format!("pr-file-{index}")))
                        .debug_selector(move || format!("pr-file-{index}"))
                        .role(gpui::Role::TreeItem)
                        .aria_label(format!("Open diff for {path}"))
                        .aria_selected(selected)
                        .h(px(TREE_ROW_HEIGHT))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .pl(px(8.0 + depth as f32 * TREE_INDENT))
                        .pr(px(8.0))
                        .rounded(px(6.0))
                        .text_size(px(12.0))
                        .text_color(if selected { theme.text } else { theme.text_dim })
                        .when(selected, |el| el.bg(theme.glass_hover()))
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.glass_hover()))
                        .child(
                            crate::file_icons::icon(
                                crate::file_icons::FileIconIdentity::file(path),
                                theme.appearance,
                            )
                            .size(px(14.0))
                            .flex_none(),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
                        .child(counts(additions, deletions, 10.0, theme))
                        .on_click(cx.listener(move |page, _, window, cx| {
                            page.select_code_file(index, cx);
                            page.files_expanded = false;
                            window.focus(&page.files_focus, cx);
                        }))
                        .into_any_element()
                }
            });
        }
        // The PR detail already knows the totals while the patch loads.
        let (file_count, additions, deletions) = match (&self.detail, loading) {
            (Some(detail), true) => (detail.files.len(), detail.additions, detail.deletions),
            _ => self.parsed_diff().stats.iter().fold(
                (self.parsed_diff().files.len(), 0, 0),
                |(files, a, d), (add, del)| (files, a + add, d + del),
            ),
        };
        div()
            .id("pr-file-browser")
            .debug_selector(|| "pr-file-browser".into())
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .h(px(crate::surface_chrome::CONTROL_SIZE))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .text_size(px(12.0))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(tr(cx, msg::projects::diff_pane_files)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_color(theme.text_muted)
                            .child(file_count.to_string()),
                    )
                    .child(counts(additions, deletions, 11.0, theme)),
            )
            .child(
                div().flex_1().min_h_0().relative().child(
                    crate::edge_fade::edge_faded(16.0, true, true, list)
                        .fade_overflow_y(&self.review.tree_scroll),
                ),
            )
            .into_any_element()
    }

    pub(super) fn code_workspace(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        let loading = self.diff.is_none();
        let active = self.active_file();
        let file_count = self.parsed_diff().files.len();
        let viewed = self
            .parsed_diff()
            .files
            .iter()
            .filter(|(path, _)| self.review.viewed.contains(path))
            .count();
        let all_folded = file_count > 0 && self.review.collapsed.len() == file_count;
        let diff = self.diff.clone();
        let commits: Vec<(String, String)> = self
            .detail
            .as_ref()
            .and_then(|detail| detail.commits.as_ref())
            .map(|commits| {
                commits
                    .iter()
                    .map(|commit| (commit.oid.clone(), commit.message_headline.clone()))
                    .collect()
            })
            .unwrap_or_default();
        // A labelled toolbar menu: "Files 21 ⌄".
        let menu_button = |id: &'static str,
                           label: &'static str,
                           count: Option<usize>,
                           open: bool| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .role(gpui::Role::Button)
                .aria_label(label)
                .aria_expanded(open)
                .tab_index(0)
                .flex_none()
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .text_size(crate::typography::text_sm())
                .text_color(theme.text)
                // The open Files button sits inside its search field, which
                // already carries the fill.
                .when(open && id != "pr-files", |el| el.bg(theme.glass_hover()))
                .hover(|style| style.bg(theme.glass_hover()))
                .child(label)
                .children(
                    count.map(|count| div().text_color(theme.text_muted).child(count.to_string())),
                )
                .child(
                    crate::icons::icon(crate::icons::ALT_ARROW_DOWN)
                        .size(px(11.0))
                        .text_color(theme.text_muted),
                )
        };
        let toolbar = div()
            .id("pr-file-navigation")
            .debug_selector(|| "pr-file-navigation".into())
            .relative()
            .h(px(TOOLBAR_HEIGHT))
            .flex_none()
            .min_w_0()
            .mx(px(CARD_INSET_X))
            .mt(px(TOOLBAR_TOP))
            .px(px(4.0))
            .rounded(px(CARD_RADIUS))
            .bg(theme.card_bg())
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .rounded(px(6.0))
                    .when(self.files_expanded, |el| {
                        // Searching, the button and its query read as one
                        // field with room to type in.
                        el.flex_1()
                            .min_w(px(200.0))
                            .max_w(px(PICKER_WIDTH))
                            .gap(px(2.0))
                            .bg(theme.glass_hover())
                    })
                    .child(
                        menu_button(
                            "pr-files",
                            "Files",
                            (!loading).then_some(file_count),
                            self.files_expanded,
                        )
                        .track_focus(&self.files_focus)
                        .on_click(cx.listener(
                            move |page, _, window, cx| {
                                page.commits_open = false;
                                page.toggle_files(cx);
                                if page.files_expanded {
                                    window.focus(&page.file_search.read(cx).focus_handle(cx), cx);
                                }
                            },
                        )),
                    )
                    .when(self.files_expanded, |el| {
                        el.child(
                            div()
                                .id("pr-file-search")
                                .debug_selector(|| "pr-file-search".into())
                                .flex_1()
                                .min_w_0()
                                .h(px(26.0))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .pl(px(6.0))
                                .pr(px(8.0))
                                .border_l_1()
                                .border_color(theme.separator())
                                .text_size(crate::typography::text_sm())
                                .child(
                                    crate::icons::icon(crate::icons::MAGNIFER)
                                        .size(px(12.0))
                                        .flex_none()
                                        .text_color(theme.text_muted),
                                )
                                .child(div().flex_1().min_w_0().child(self.file_search.clone()))
                                .on_key_down(cx.listener(
                                    |page, event: &gpui::KeyDownEvent, window, cx| {
                                        if event.keystroke.key == "escape" {
                                            page.files_expanded = false;
                                            window.focus(&page.files_focus, cx);
                                            cx.stop_propagation();
                                            cx.notify();
                                        }
                                    },
                                )),
                        )
                    }),
            )
            .when(!commits.is_empty() && !self.files_expanded, |el| {
                el.child(
                    menu_button(
                        "pr-commits",
                        "Commits",
                        Some(commits.len()),
                        self.commits_open,
                    )
                    .on_click(cx.listener(
                        |page, event: &gpui::ClickEvent, _, cx| {
                            page.files_expanded = false;
                            // The menu's outside press runs first and closes it;
                            // that same press on the button means "close",
                            // wherever on the button it's released.
                            let pressed_at = match event {
                                gpui::ClickEvent::Mouse(click) => click.down.position,
                                _ => event.position(),
                            };
                            let closed_by_this_press = page
                                .commits_closed_at
                                .take()
                                .is_some_and(|at| at == pressed_at);
                            if !closed_by_this_press {
                                page.commits_open = !page.commits_open;
                            }
                            cx.notify();
                        },
                    )),
                )
            })
            .child(
                div()
                    .id("pr-file-position")
                    .debug_selector(|| "pr-file-position".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .px(px(6.0))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(if loading {
                        "Loading changes…".to_owned()
                    } else if file_count == 0 {
                        "No changed files".to_owned()
                    } else {
                        format!("{viewed} / {file_count} viewed")
                    }),
            )
            .when(
                self.diff.as_ref().is_some_and(|diff| diff.ranks.len() > 1),
                |el| {
                    el.child(
                        action("pr-file-order", "Most important first", theme)
                            .when(!crate::settings::diff_by_path(cx), |el| {
                                el.bg(crate::theme::wash(0.11))
                            })
                            .on_click(cx.listener(|_, _, _, cx| {
                                crate::settings::toggle_diff_order(cx);
                            })),
                    )
                },
            )
            .child(
                action(
                    "pr-fold-all",
                    if all_folded {
                        "Expand all files"
                    } else {
                        "Collapse all files"
                    },
                    theme,
                )
                .on_click(cx.listener(|page, _, _, cx| page.toggle_all_folds(cx))),
            )
            .child(
                action("pr-copy-patch", "Copy diff", theme).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                        diff.as_ref()
                            .map_or_else(String::new, |diff| diff.patch.clone()),
                    ));
                }),
            )
            .when(self.commits_open && !commits.is_empty(), |el| {
                let selected = self.selected_commit.clone();
                let row = |id: SharedString, title: String, oid: Option<String>, active: bool| {
                    let short = oid
                        .as_deref()
                        .map(|oid| oid.chars().take(7).collect::<String>());
                    let picked = oid.clone();
                    crate::popover::menu_row(theme, active, id.clone())
                        .id(id.clone())
                        .debug_selector(move || id.to_string())
                        .role(gpui::Role::MenuItem)
                        // Reachable by Tab, chosen with Enter or Space.
                        .tab_index(0)
                        .focus_visible(|style| style.bg(theme.glass_hover()))
                        .on_key_down(cx.listener(move |page, event: &gpui::KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                cx.stop_propagation();
                                page.commits_open = false;
                                page.select_commit(picked.clone(), cx);
                            }
                        }))
                        // Compact: short one-line rows, small text.
                        .py(px(4.0))
                        .gap(px(8.0))
                        .text_size(crate::typography::text_xs())
                        .child(div().flex_1().min_w_0().truncate().child(title))
                        .children(short.map(|short| {
                            div()
                                .flex_none()
                                .font_family(theme.font_mono.clone())
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .child(short)
                        }))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.commits_open = false;
                            page.select_commit(oid.clone(), cx);
                        }))
                };
                el.child(gpui::deferred(
                    crate::popover::popover_card(theme)
                        .id("pr-commits-menu")
                        .debug_selector(|| "pr-commits-menu".into())
                        .absolute()
                        .top_full()
                        .left(px(4.0))
                        .mt(px(4.0))
                        // Hugs its longest commit, so each hash sits close
                        // after its title; long titles truncate.
                        .min_w(px(180.0))
                        .max_w(px(300.0))
                        .max_h(px(260.0))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .bg(crate::popover::surface_bg(theme))
                        .occlude()
                        .on_mouse_down_out(cx.listener(
                            |page, event: &gpui::MouseDownEvent, _, cx| {
                                page.commits_open = false;
                                page.commits_closed_at = Some(event.position);
                                cx.notify();
                            },
                        ))
                        .child(row(
                            "pr-commit-all".into(),
                            "All changes".into(),
                            None,
                            selected.is_none(),
                        ))
                        .child(crate::popover::menu_separator())
                        .children(commits.iter().enumerate().map(|(ix, (oid, title))| {
                            row(
                                format!("pr-commit-{ix}").into(),
                                title.clone(),
                                Some(oid.clone()),
                                selected.as_deref() == Some(oid.as_str()),
                            )
                        })),
                ))
            });
        let viewport = stream_viewport().map(|el| {
            if loading {
                el.child(crate::pull_request_skeleton::diff(
                    self.review.split,
                    cx.entity_id(),
                    theme,
                    cx,
                ))
            } else {
                el.child(
                    gpui::list(
                        self.review.list.clone(),
                        cx.processor(Self::render_code_row),
                    )
                    .size_full()
                    .with_sizing_behavior(gpui::ListSizingBehavior::Auto),
                )
                .children(self.sticky_header(theme, cx))
            }
        });
        div()
            .id("pr-code-workspace")
            .debug_selector(|| "pr-code-workspace".into())
            .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                if page.files_expanded {
                    page.files_expanded = false;
                    cx.notify();
                }
            }))
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(stream_frame(viewport))
            .when(self.files_expanded, |el| {
                el.child(
                    // Dismiss layer, then the picker anchored under the toolbar.
                    div()
                        .id("pr-file-picker-dismiss")
                        .absolute()
                        .top(px(PICKER_TOP))
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .occlude()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|page, _, _, cx| {
                                page.files_expanded = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .id("pr-file-picker")
                        .debug_selector(|| "pr-file-picker".into())
                        .absolute()
                        .top(px(PICKER_TOP))
                        .left(px(CARD_INSET_X + 4.0))
                        .w(px(PICKER_WIDTH))
                        .max_w(gpui::relative(0.9))
                        .h(px(PICKER_HEIGHT))
                        .max_h(gpui::relative(0.9))
                        .p(px(6.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_raised)
                        .shadow_lg()
                        .occlude()
                        .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                page.files_expanded = false;
                                window.focus(&page.files_focus, cx);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .child(self.file_tree(active, theme, cx)),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_names_each_folder_once_whatever_order_the_files_come_in() {
        let files: Vec<(String, usize)> =
            ["src/cart.rs", "tests/cart.rs", "Cargo.toml", "src/money.rs"]
                .map(|path| (path.to_owned(), 0))
                .into();
        let rows: Vec<_> = tree(&files, "")
            .into_iter()
            .map(|entry| match entry {
                TreeEntry::Directory { path, .. } => (path, None),
                TreeEntry::File { name, index, .. } => (name, Some(index)),
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("Cargo.toml", Some(2)),
                ("src", None),
                ("cart.rs", Some(0)),
                ("money.rs", Some(3)),
                ("tests", None),
                ("cart.rs", Some(1)),
            ]
        );
    }
}
