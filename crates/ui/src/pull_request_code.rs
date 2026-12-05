//! The Code tab: one continuous review stream that reads as a file list.
//! Every file is a row (fold toggle, status, path, counts, Viewed); a row
//! unfolds its diff inline beneath it, the current file's row stays pinned
//! while its body scrolls, and a picker finds a file by name.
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
/// Frosted pinned header: blur and veil strong enough to erase the text
/// scrolling under it, light enough to keep the header rows' tone.
const STICKY_BLUR: f32 = 32.0;
const STICKY_VEIL: f32 = 0.18;
fn stream_frame(theme: &Theme, content: impl IntoElement) -> impl IntoElement {
    // Hairline-separated, no card: the toolbar's rule is the only edge.
    div()
        .id("pr-code-viewport")
        .debug_selector(|| "pr-code-viewport".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .border_t_1()
        .border_color(theme.border)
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

/// Where a review thread sits: path, whether it's on the old side, line, thread index.
pub(super) type ThreadAnchor = (String, bool, u32, usize);

/// Current (not outdated) review threads with a line to sit under.
pub(super) fn thread_anchors(
    threads: &[zuse_protocol::ChangeRequestReviewThread],
) -> Vec<ThreadAnchor> {
    threads
        .iter()
        .enumerate()
        .filter(|(_, t)| !t.comments.is_empty() && !t.is_outdated)
        .filter_map(|(ix, t)| {
            let line = u32::try_from(t.line?).ok()?;
            Some((t.path.clone(), t.diff_side == "LEFT", line, ix))
        })
        .collect()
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
        if row.role != RowRole::Line {
            return vec![];
        }
        anchors
            .iter()
            .filter(|(p, old, line, _)| {
                p == path
                    && if *old {
                        row.old == Some(*line) && row.kind != crate::changes::LineKind::Add
                    } else {
                        row.new == Some(*line)
                    }
            })
            .map(|(.., ix)| StreamRow::Thread(*ix))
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

/// Height of the divider above a file header; the first file has none.
fn header_divider(file: usize) -> f32 {
    if file > 0 { 1.0 } else { 0.0 }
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
    for (index, (path, _)) in files.iter().enumerate() {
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
        let threads = thread_anchors(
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
        let threads = thread_anchors(
            self.detail
                .as_ref()
                .and_then(|d| d.review_threads.as_deref())
                .unwrap_or_default(),
        );
        if threads != self.review.anchors {
            self.rebuild_stream(cx);
        }
    }

    /// Whether a stream row shows a line inside the highlighted review finding.
    fn focused(&self, index: usize, row: StreamRow) -> bool {
        let (Some((path, start, end)), Some(diff)) = (&self.review.focus, &self.diff) else {
            return false;
        };
        let in_range = |r: Option<u32>| {
            r.and_then(|r| diff.rows.get(r as usize)).is_some_and(|r| {
                r.role == RowRole::Line && r.new.is_some_and(|n| (*start..=*end).contains(&n))
            })
        };
        let file = file_at(&self.review.ranges, index).and_then(|f| diff.files.get(f));
        file.is_some_and(|(p, _)| p == path)
            && match row {
                StreamRow::Row(ix) => in_range(Some(ix as u32)),
                StreamRow::Pair(f, pair) => diff
                    .pairs
                    .get(f)
                    .and_then(|pairs| pairs.get(pair))
                    .is_some_and(|(_, right)| in_range(*right)),
                _ => false,
            }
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
        // Bodies are parsed once per load, in `activity_comments` order.
        let first = detail.comments.len()
            + detail.reviews.len()
            + threads[..ix]
                .iter()
                .map(|t| t.comments.len())
                .sum::<usize>();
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
            .pl(px(if self.review.split {
                crate::changes::ACCENT_BAR_WIDTH + gutter + crate::changes::SPLIT_MARKER_WIDTH
            } else {
                crate::changes::compact_code_inset(gutter)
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

    /// Open `path` in the review stream and scroll to its new-side `line` (or its header).
    /// Returns false when the diff isn't loaded or doesn't contain the file.
    pub(super) fn jump_to_line(&mut self, path: &str, line: u32, cx: &mut Context<Self>) -> bool {
        let Some(file) = self
            .diff
            .as_ref()
            .and_then(|diff| diff.files.iter().position(|(p, _)| p == path))
        else {
            return false;
        };
        if self.review.collapsed.remove(&file) {
            self.rebuild_stream(cx);
        }
        let target = self.review.ranges.get(file).cloned().and_then(|range| {
            let diff = self.diff.as_ref()?;
            range.clone().find(|&ix| match self.review.stream.get(ix) {
                Some(StreamRow::Row(row)) => diff
                    .rows
                    .get(*row)
                    .is_some_and(|r| r.role == RowRole::Line && r.new == Some(line)),
                Some(StreamRow::Pair(f, pair)) => diff
                    .pairs
                    .get(*f)
                    .and_then(|pairs| pairs.get(*pair))
                    .and_then(|(_, right)| *right)
                    .and_then(|r| diff.rows.get(r as usize))
                    .is_some_and(|r| r.role == RowRole::Line && r.new == Some(line)),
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
        let meta = |row: &CodeRow, theme: &Theme| match row.role {
            RowRole::Hunk => Some(crate::changes::hunk_header_row(&row.text, theme)),
            RowRole::Notice => Some(crate::changes::notice_row(row.text.to_string(), theme)),
            RowRole::Line if row.kind == crate::changes::LineKind::Meta => Some(
                crate::changes::readonly_wrapped_diff_line(&diff_line(row), &[], theme, gutter),
            ),
            _ => None,
        };
        let rendered = match row {
            StreamRow::File(file) => self.file_header(file, false, &theme, cx),
            StreamRow::Row(ix) => {
                let row = &rows[ix];
                meta(row, &theme).unwrap_or_else(|| {
                    div()
                        .debug_selector(move || format!("pr-unified-row-{index}"))
                        .child(crate::changes::readonly_wrapped_diff_line(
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
                let first = &rows[left.or(right).unwrap_or_default() as usize];
                meta(first, &theme).unwrap_or_else(|| {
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
        let rendered = if self.focused(index, row) {
            div()
                .debug_selector(move || format!("pr-focus-row-{index}"))
                .bg(theme.warning.opacity(0.10))
                .child(rendered)
                .into_any_element()
        } else {
            rendered
        };
        if index + 1 == self.review.stream.len() {
            div()
                .pb(px(NAV_CLEARANCE))
                .child(rendered)
                .into_any_element()
        } else {
            rendered
        }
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
        let (rest, hover) = if sticky && !theme.is_frost() {
            (paint.rest_bg, paint.hover_bg)
        } else if collapsed {
            (theme.ink(0.0), theme.ink(0.04))
        } else {
            (theme.ink(0.025), theme.ink(0.05))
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
            .when(!sticky && file > 0, |el| {
                el.border_t_1().border_color(theme.border)
            })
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
            .child(status_badge(status, theme))
            .child(
                // The full path; a long one gives up its leading folders
                // first, so the file name stays readable.
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_start()
                    .text_size(crate::typography::text_sm())
                    .text_color(if viewed { theme.text_muted } else { theme.text })
                    .child(path.clone()),
            )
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
            div()
                .absolute()
                .top(px(crate::changes::sticky_header_push_offset(next)))
                .left_0()
                .w_full()
                .child(crate::frost::layered(crate::frost::frosted(
                    0.0,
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
        let toolbar = div()
            .id("pr-file-navigation")
            .debug_selector(|| "pr-file-navigation".into())
            .h(px(40.0))
            .flex_none()
            .min_w_0()
            .px(px(STREAM_PAD_X - 6.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .rounded(px(6.0))
                    .when(self.files_expanded, |el| {
                        el.flex_1().max_w(px(250.0)).bg(theme.glass_hover())
                    })
                    .child(
                        action("pr-files", "Find a changed file", theme)
                            .track_focus(&self.files_focus)
                            .aria_expanded(self.files_expanded)
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.toggle_files(cx);
                                if page.files_expanded {
                                    window.focus(&page.file_search.read(cx).focus_handle(cx), cx);
                                }
                            })),
                    )
                    .when(self.files_expanded, |el| {
                        el.child(
                            div()
                                .id("pr-file-search")
                                .debug_selector(|| "pr-file-search".into())
                                .flex_1()
                                .min_w_0()
                                .pr(px(8.0))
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
            .child(
                div()
                    .id("pr-file-position")
                    .debug_selector(|| "pr-file-position".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .px(px(4.0))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(if loading {
                        "Loading changes…".to_owned()
                    } else if file_count == 0 {
                        "No changed files".to_owned()
                    } else {
                        format!(
                            "{file_count} {} · {viewed} / {file_count} viewed",
                            if file_count == 1 { "file" } else { "files" }
                        )
                    }),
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
            );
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
            .child(stream_frame(theme, viewport))
            .when(self.files_expanded, |el| {
                el.child(
                    // Dismiss layer, then the picker anchored under the toolbar.
                    div()
                        .id("pr-file-picker-dismiss")
                        .absolute()
                        .top(px(40.0))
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
                        .top(px(40.0))
                        .left(px(STREAM_PAD_X - 6.0))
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
    fn pull_request_split_pairs_preserve_hunks_files_and_missing_newlines() {
        let patch = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,2 @@\n same\n-old\n-removed\n+new\n@@ -10 +9 @@\n-before\n\\ No newline at end of file\n+after\n\\ No newline at end of file\ndiff --git a/b.rs b/b.rs\n--- a/b.rs\n+++ b/b.rs\n@@ -0,0 +1 @@\n+added\n";
        let parsed = ParsedDiff::new(patch.into());
        let text = |side: Option<u32>| side.map(|i| parsed.rows[i as usize].text.as_ref());
        let first = parsed.pairs[0]
            .iter()
            .map(|(a, b)| (text(*a), text(*b)))
            .collect::<Vec<_>>();
        assert_eq!(
            first,
            vec![
                (Some("@@ -1,3 +1,2 @@"), Some("@@ -1,3 +1,2 @@")),
                (Some("same"), Some("same")),
                (Some("old"), Some("new")),
                (Some("removed"), None),
                (Some("@@ -10 +9 @@"), Some("@@ -10 +9 @@")),
                (Some("before"), Some("after")),
                (
                    Some("No newline at end of file"),
                    Some("No newline at end of file")
                ),
            ]
        );
        assert_eq!(parsed.pairs[1].len(), 2);
        assert_eq!(parsed.pairs[1][1].0, None);
        assert_eq!(text(parsed.pairs[1][1].1), Some("added"));
    }

    #[test]
    fn review_threads_sit_under_their_line_on_either_side() {
        let patch = ["a.rs", "b.rs"]
            .iter()
            .map(|name| format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -1 +1 @@\n-old\n+new\n"))
            .collect::<String>();
        let parsed = ParsedDiff::new(patch);
        let thread = |path: &str, side: &str, line: u64, outdated: bool| {
            zuse_protocol::ChangeRequestReviewThread {
                path: path.into(),
                diff_side: side.into(),
                line: Some(line),
                is_outdated: outdated,
                comments: vec![Default::default()],
                ..Default::default()
            }
        };
        let anchors = thread_anchors(&[
            thread("b.rs", "RIGHT", 1, false),
            thread("a.rs", "LEFT", 1, false),
            thread("a.rs", "RIGHT", 9, false),
            thread("a.rs", "RIGHT", 1, true),
        ]);
        assert_eq!(anchors.len(), 3, "outdated threads have no current line");
        let (rows, _) = stream(&parsed, false, &Default::default(), &anchors);
        let after = |thread: usize| {
            let at = rows.iter().position(|r| *r == StreamRow::Thread(thread))?;
            match rows[at - 1] {
                StreamRow::Row(ix) => Some(parsed.rows[ix].text.to_string()),
                _ => None,
            }
        };
        assert_eq!(after(0).as_deref(), Some("new"));
        assert_eq!(after(1).as_deref(), Some("old"));
        assert!(
            !rows.contains(&StreamRow::Thread(2)),
            "no row for that line"
        );
        let (split, _) = stream(&parsed, true, &Default::default(), &anchors);
        assert_eq!(
            split
                .iter()
                .filter(|r| matches!(r, StreamRow::Thread(_)))
                .count(),
            2
        );
    }

    #[test]
    fn pull_request_stream_keeps_every_file_and_folds_to_headers() {
        let patch = ["a.rs", "b.rs"]
            .iter()
            .map(|name| format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -1 +1 @@\n-old\n+new\n"))
            .collect::<String>();
        let parsed = ParsedDiff::new(patch);
        assert_eq!(parsed.stats, vec![(1, 1), (1, 1)]);
        let order = ["crates/ui/build.rs", "crates/ui/assets/a.svg", "Cargo.toml", "crates/ui/Cargo.toml"]
            .iter()
            .map(|name| format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -1 +1 @@\n-old\n+new\n"))
            .collect::<String>();
        let paths: Vec<_> = ParsedDiff::new(order)
            .files
            .iter()
            .map(|(path, _)| path.clone())
            .collect();
        assert_eq!(
            paths,
            [
                "Cargo.toml",
                "crates/ui/Cargo.toml",
                "crates/ui/build.rs",
                "crates/ui/assets/a.svg"
            ],
            "root files lead and each directory's files stay together"
        );
        let (rows, ranges) = stream(&parsed, false, &Default::default(), &[]);
        assert_eq!(ranges, vec![0..4, 4..8]);
        assert_eq!(rows[0], StreamRow::File(0));
        assert_eq!(rows[4], StreamRow::File(1));
        assert_eq!(file_at(&ranges, 6), Some(1));
        let (rows, ranges) = stream(&parsed, true, &[0].into_iter().collect(), &[]);
        assert_eq!(ranges, vec![0..1, 1..4]);
        assert_eq!(
            rows[1..],
            [
                StreamRow::File(1),
                StreamRow::Pair(1, 0),
                StreamRow::Pair(1, 1)
            ]
        );
    }

    #[test]
    fn pull_request_tree_groups_files_under_their_directory() {
        let files: Vec<(String, usize)> = [
            "Cargo.toml",
            "crates/ui/src/a.rs",
            "crates/ui/src/b.rs",
            "docs/c.md",
        ]
        .iter()
        .map(|path| (path.to_string(), 0))
        .collect();
        assert_eq!(
            tree(&files, ""),
            vec![
                TreeEntry::File {
                    index: 0,
                    name: "Cargo.toml",
                    depth: 0
                },
                TreeEntry::Directory {
                    path: "crates/ui/src",
                    depth: 0
                },
                TreeEntry::File {
                    index: 1,
                    name: "a.rs",
                    depth: 1
                },
                TreeEntry::File {
                    index: 2,
                    name: "b.rs",
                    depth: 1
                },
                TreeEntry::Directory {
                    path: "docs",
                    depth: 0
                },
                TreeEntry::File {
                    index: 3,
                    name: "c.md",
                    depth: 1
                },
            ]
        );
        assert_eq!(
            tree(&files, "b.rs"),
            vec![
                TreeEntry::Directory {
                    path: "crates/ui/src",
                    depth: 0
                },
                TreeEntry::File {
                    index: 2,
                    name: "b.rs",
                    depth: 1
                },
            ]
        );
    }
}
