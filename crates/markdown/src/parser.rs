//! Block-level markdown parsing over pulldown-cmark.
//!
//! Full parses build a [`BlockTree`] — a list of top-level blocks with their
//! byte ranges in the source. The streaming path ([`IncrementalParser`]) reparses
//! only from the last stable top-level block boundary: text before the start of
//! the last top-level block cannot be affected by an append, so each streamed
//! delta costs roughly O(delta + last block) instead of O(document).
//!
//! Soundness guard: link-reference definitions (`[label]: url`) have non-local
//! effects (a definition anywhere resolves references anywhere), so a source
//! containing one drops to full reparses. The parity unit tests stream corpora
//! through both paths and assert equality.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag};

// ---------------------------------------------------------------------------
// Tree model
// ---------------------------------------------------------------------------

/// Inline styling flags threaded through nested emphasis/links.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub math: bool,
    /// Never set by the parser: Markdown has no underline, but documents do.
    pub underline: bool,
    pub strikethrough: bool,
    /// Destination URL when inside a link.
    pub link: Option<String>,
    /// The label to show instead of `text` for a file link whose text is the
    /// path itself (an inline-code span) rather than a label the author
    /// wrote. Never set by the parser; `None` shows `text`. When set, copy
    /// and selection still map back to `text`.
    pub file_label: Option<String>,
    pub image: Option<InlineImage>,
    pub task: Option<TaskMarker>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskMarker {
    pub checked: bool,
    /// Byte range of `[ ]`, `[x]` or `[X]` in the original document.
    pub range: Range<usize>,
}

/// An image remains inline in the AST; hosts can opt in to visual media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineImage {
    pub source: String,
    pub alt: String,
    pub title: String,
    pub link: Option<String>,
    /// Display size from HTML `width`/`height`, when a host supplies it.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// The `<picture>` source for dark appearances, when a host supplies it.
    pub dark_source: Option<String>,
}

/// One run of identically-styled inline text.
#[derive(Debug, Clone, PartialEq)]
pub struct InlineRun {
    pub text: String,
    pub style: InlineStyle,
}

/// A markdown block. Containers nest.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph {
        runs: Vec<InlineRun>,
    },
    Heading {
        level: u8,
        runs: Vec<InlineRun>,
    },
    CodeBlock {
        language: Option<String>,
        code: String,
    },
    /// Display math block (`$$...$$` or `\[...\]`).
    Math {
        latex: String,
    },
    BlockQuote {
        children: Vec<Block>,
    },
    /// A GitHub alert (`> [!NOTE]` and friends): a quote with a kind.
    Callout {
        kind: CalloutKind,
        children: Vec<Block>,
    },
    /// A collapsible section, folded by [`fold_details`] from the markers a
    /// host writes for HTML `<details>`; plain Markdown never produces one.
    Details {
        summary: Vec<InlineRun>,
        children: Vec<Block>,
        /// Earlier sections in the document with the same summary text.
        /// With the summary it names this section across edits elsewhere,
        /// so state kept for it (open or closed) stays with it.
        ordinal: usize,
    },
    List {
        marker: ListMarker,
        items: Vec<Vec<Block>>,
    },
    Table {
        header: Vec<Vec<InlineRun>>,
        rows: Vec<Vec<Vec<InlineRun>>>,
        /// Per-column GFM alignment (`:--`/`:-:`/`--:`); unspecified is Left.
        align: Vec<TableAlign>,
    },
    Rule,
}

/// What stands before each item of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListMarker {
    Bullet,
    /// Counts up from this number: `3.`, `4.`, `5.`
    Number(u64),
    /// One label for each item, as in `a)`, `iv.` or `2.1`. Never set by the
    /// parser: Markdown only counts, but documents number in other ways.
    Labels(Vec<String>),
}

impl ListMarker {
    /// The text before the item at `index`, or `None` for a bullet.
    pub fn label(&self, index: usize) -> Option<String> {
        match self {
            Self::Bullet => None,
            Self::Number(start) => Some(format!("{}.", start.saturating_add(index as u64))),
            Self::Labels(labels) => Some(labels.get(index).cloned().unwrap_or_default()),
        }
    }
}

/// The kind of a GitHub alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Tip => "Tip",
            Self::Important => "Important",
            Self::Warning => "Warning",
            Self::Caution => "Caution",
        }
    }
}

/// Opens a collapsible section: a paragraph starting with this character,
/// the rest of it the summary. Hosts write it for HTML `<details>`.
pub const DETAILS_OPEN: char = '\u{F8F0}';
/// Closes the innermost open section: a paragraph of just this character.
pub const DETAILS_CLOSE: char = '\u{F8F1}';

/// Starts a section's summary; text up to [`DETAILS_SUMMARY_END`] is the
/// summary, even across blank lines (HTML `<summary>`).
pub const DETAILS_SUMMARY_START: char = '\u{F8F3}';
/// Ends a section's summary.
pub const DETAILS_SUMMARY_END: char = '\u{F8F4}';

const DETAILS_MARKERS: [char; 4] = [
    DETAILS_OPEN,
    DETAILS_CLOSE,
    DETAILS_SUMMARY_START,
    DETAILS_SUMMARY_END,
];

/// Fold [`DETAILS_OPEN`]/[`DETAILS_CLOSE`] marker paragraphs into nested
/// [`Block::Details`], at the top level and inside containers. A section
/// left open runs to the end of its container; a stray close is dropped.
/// Top-level sections span their markers' source, or through the last
/// block they hold when never closed.
pub fn fold_details(tree: BlockTree) -> BlockTree {
    if !tree.blocks.iter().any(|top| contains_marker(&top.block)) {
        return tree;
    }
    let items = tree
        .blocks
        .into_iter()
        .map(|top| {
            let top = Arc::unwrap_or_clone(top);
            (top.range, top.block)
        })
        .collect();
    let mut blocks = fold_sequence(items);
    let mut seen = HashMap::new();
    for (_, block) in &mut blocks {
        number_sections(block, &mut seen);
    }
    BlockTree {
        blocks: blocks
            .into_iter()
            .map(|(range, block)| {
                Arc::new(TopBlock {
                    range,
                    block,
                    centered: false,
                })
            })
            .collect(),
    }
}

/// Give each section its [`Block::Details`] ordinal, in document order.
fn number_sections(block: &mut Block, seen: &mut HashMap<String, usize>) {
    match block {
        Block::Details {
            summary,
            children,
            ordinal,
        } => {
            let text: String = summary.iter().map(|run| run.text.as_str()).collect();
            let count = seen.entry(text).or_default();
            *ordinal = *count;
            *count += 1;
            children
                .iter_mut()
                .for_each(|child| number_sections(child, seen));
        }
        Block::BlockQuote { children } | Block::Callout { children, .. } => {
            children
                .iter_mut()
                .for_each(|child| number_sections(child, seen));
        }
        Block::List { items, .. } => items
            .iter_mut()
            .flatten()
            .for_each(|child| number_sections(child, seen)),
        _ => {}
    }
}

fn contains_marker(block: &Block) -> bool {
    match block {
        Block::Paragraph { runs } => runs.iter().any(|run| run.text.contains(DETAILS_MARKERS)),
        Block::BlockQuote { children } | Block::Callout { children, .. } => {
            children.iter().any(contains_marker)
        }
        Block::List { items, .. } => items.iter().flatten().any(contains_marker),
        _ => false,
    }
}

/// GitHub labels a section without a summary "Details".
fn details_label() -> Vec<InlineRun> {
    vec![InlineRun {
        text: "Details".into(),
        style: InlineStyle::default(),
    }]
}

/// `runs` without marker characters, trimmed at both ends.
fn strip_markers(runs: &[InlineRun]) -> Vec<InlineRun> {
    let mut runs: Vec<InlineRun> = runs
        .iter()
        .map(|run| InlineRun {
            text: run.text.replace(DETAILS_MARKERS, ""),
            style: run.style.clone(),
        })
        .collect();
    if let Some(first) = runs.first_mut() {
        first.text = first.text.trim_start().to_owned();
    }
    if let Some(last) = runs.last_mut() {
        last.text = last.text.trim_end().to_owned();
    }
    runs.retain(|run| !run.text.is_empty() || run.style.image.is_some());
    runs
}

fn paragraph_text(block: &Block) -> Option<String> {
    match block {
        Block::Paragraph { runs } => Some(runs.iter().map(|run| run.text.as_str()).collect()),
        _ => None,
    }
}

/// A section still open: its summary (being gathered while `collecting`),
/// its blocks, and its source span so far.
struct DetailsFrame {
    summary: Vec<InlineRun>,
    collecting: bool,
    children: Vec<Block>,
    range: Range<usize>,
}

impl DetailsFrame {
    fn into_block(self) -> Block {
        Block::Details {
            summary: if self.summary.is_empty() {
                details_label()
            } else {
                self.summary
            },
            children: self.children,
            ordinal: 0,
        }
    }
}

/// Fold one container's blocks (with source ranges; empty inside
/// containers).
fn fold_sequence(items: Vec<(Range<usize>, Block)>) -> Vec<(Range<usize>, Block)> {
    fn push(
        stack: &mut [DetailsFrame],
        out: &mut Vec<(Range<usize>, Block)>,
        range: Range<usize>,
        block: Block,
    ) {
        match stack.last_mut() {
            Some(parent) => {
                parent.range.end = parent.range.end.max(range.end);
                parent.children.push(block);
            }
            None => out.push((range, block)),
        }
    }
    let mut stack: Vec<DetailsFrame> = Vec::new();
    let mut out = Vec::new();
    for (range, block) in items {
        let text = paragraph_text(&block);
        // A summary still being gathered takes the paragraphs after its
        // marker, through the one that ends it.
        if let Some(frame) = stack.last_mut().filter(|frame| frame.collecting) {
            if let (Some(text), Block::Paragraph { runs }) = (&text, &block) {
                let part = strip_markers(runs);
                if !part.is_empty() && !frame.summary.is_empty() {
                    frame.summary.push(InlineRun {
                        text: " ".into(),
                        style: InlineStyle::default(),
                    });
                }
                frame.summary.extend(part);
                frame.collecting = !text.contains(DETAILS_SUMMARY_END);
                frame.range.end = frame.range.end.max(range.end);
                continue;
            }
            frame.collecting = false;
        }
        let trimmed = text.as_deref().map(str::trim).unwrap_or_default();
        if trimmed == DETAILS_CLOSE.to_string() {
            if let Some(mut frame) = stack.pop() {
                frame.range.end = frame.range.end.max(range.end);
                let range = frame.range.clone();
                push(&mut stack, &mut out, range, frame.into_block());
            }
            continue;
        }
        if trimmed.starts_with(DETAILS_OPEN) {
            let Block::Paragraph { runs } = &block else {
                unreachable!("paragraph text comes from a paragraph")
            };
            stack.push(DetailsFrame {
                summary: strip_markers(runs),
                collecting: trimmed.contains(DETAILS_SUMMARY_START)
                    && !trimmed.contains(DETAILS_SUMMARY_END),
                children: Vec::new(),
                range: range.clone(),
            });
            continue;
        }
        // A leftover summary marker with nothing else is no content.
        if text.is_some()
            && !trimmed.is_empty()
            && trimmed.chars().all(|c| DETAILS_MARKERS.contains(&c))
        {
            continue;
        }
        push(&mut stack, &mut out, range, fold_within(block));
    }
    while let Some(frame) = stack.pop() {
        let range = frame.range.clone();
        push(&mut stack, &mut out, range, frame.into_block());
    }
    out
}

fn fold_children(blocks: Vec<Block>) -> Vec<Block> {
    if !blocks.iter().any(contains_marker) {
        return blocks;
    }
    fold_sequence(blocks.into_iter().map(|block| (0..0, block)).collect())
        .into_iter()
        .map(|(_, block)| block)
        .collect()
}

fn fold_within(block: Block) -> Block {
    match block {
        Block::BlockQuote { children } => Block::BlockQuote {
            children: fold_children(children),
        },
        Block::Callout { kind, children } => Block::Callout {
            kind,
            children: fold_children(children),
        },
        Block::List { marker, items } => Block::List {
            marker,
            items: items.into_iter().map(fold_children).collect(),
        },
        other => other,
    }
}

/// GFM column alignment for a table (mdast `align`; `None` renders as Left).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TableAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// A top-level block plus its byte range in the source. The range start is the
/// stable-boundary anchor for incremental reparses.
#[derive(Debug, Clone, PartialEq)]
pub struct TopBlock {
    pub range: Range<usize>,
    pub block: Block,
    /// Laid out centred, from HTML `align="center"` (README headers).
    pub centered: bool,
}

/// The parse result: top-level blocks in document order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlockTree {
    // Completed blocks are immutable. Canonical/display trees and old/new
    // transcript rows share their contents across streamed tail updates.
    pub blocks: Vec<Arc<TopBlock>>,
}

impl BlockTree {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }
}

// ---------------------------------------------------------------------------
// Full parse
// ---------------------------------------------------------------------------

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_MATH
}

/// Parse a whole source into a [`BlockTree`].
pub fn parse_full(source: &str) -> BlockTree {
    parse_at(source, 0)
}

fn parse_at(source: &str, offset: usize) -> BlockTree {
    let (after_math, math_removals) = match rewrite_latex_delimiters(source) {
        Some((text, removals)) => (Cow::Owned(text), Some(removals)),
        None => (Cow::Borrowed(source), None),
    };
    let (text, insertions) = match rewrite_absolute_destinations(&after_math) {
        Some((text, insertions)) => (Cow::Owned(text), Some(insertions)),
        None => (after_math, None),
    };
    let events: Vec<(Event, Range<usize>, Range<usize>)> = Parser::new_ext(&text, options())
        .into_offset_iter()
        .map(|(event, raw_range)| {
            // Inserted angle brackets and shortened `\(`/`\)` math delimiters
            // shift following offsets; map ranges back into the original source.
            let range = match &insertions {
                Some(insertions) => insertions.original_range(raw_range.clone()),
                None => raw_range.clone(),
            };
            let range = match &math_removals {
                Some(removals) => removals.original_range(range),
                None => range,
            };
            (event, range.start + offset..range.end + offset, raw_range)
        })
        .collect();
    let mut cur = Cursor {
        source: &text,
        events: &events,
        ix: 0,
    };
    let mut blocks = Vec::new();
    while let Some((event, range, _)) = cur.peek() {
        let range = range.clone();
        match event {
            Event::Rule => {
                cur.bump();
                blocks.push(Arc::new(TopBlock {
                    range,
                    block: Block::Rule,
                    centered: false,
                }));
            }
            Event::Start(_) => {
                for block in parse_started_block(&mut cur) {
                    blocks.push(Arc::new(TopBlock {
                        range: range.clone(),
                        block,
                        centered: false,
                    }));
                }
            }
            // Stray inline events at top level (shouldn't happen): skip.
            _ => cur.bump(),
        }
    }
    BlockTree { blocks }
}

/// Byte positions, in the rewritten text, of the angle brackets the rewrite
/// inserted. A rewritten offset maps back to the original by subtracting the
/// insertions before it; nothing is ever removed, so the mapping is exact.
#[derive(Debug, Default)]
struct Insertions {
    positions: Vec<usize>,
}

impl Insertions {
    fn original(&self, offset: usize) -> usize {
        offset - self.positions.partition_point(|&at| at < offset)
    }

    fn original_range(&self, range: Range<usize>) -> Range<usize> {
        self.original(range.start)..self.original(range.end)
    }
}

/// Byte positions, in the rewritten text, where one byte was removed when
/// rewriting `\(`/`\)` to `$`. Mapping back adds the number of removals at or
/// before `offset`.
#[derive(Debug, Default)]
struct Removals {
    positions: Vec<usize>,
}

impl Removals {
    fn original(&self, offset: usize) -> usize {
        offset + self.positions.partition_point(|&at| at <= offset)
    }

    fn original_range(&self, range: Range<usize>) -> Range<usize> {
        self.original(range.start)..self.original(range.end)
    }
}

/// Rewrite LaTeX `\(...\)` and `\[...\]` delimiters to `$...$` and `$$...$$`
/// outside fenced code blocks, indented code lines, and inline code spans so
/// `pulldown-cmark`'s `ENABLE_MATH` parses them identically to dollar math.
fn rewrite_latex_delimiters(source: &str) -> Option<(String, Removals)> {
    if !source.contains(r"\(") && !source.contains(r"\[") {
        return None;
    }
    let bytes = source.as_bytes();
    let mut rewritten: Option<String> = None;
    let mut removals = Removals::default();
    let mut copied = 0usize;
    let mut at = 0usize;

    while at < bytes.len() {
        if at == 0 || bytes[at - 1] == b'\n' {
            if let Some(fence) = fence_open(&source[at..]) {
                let end = skip_fenced_block(source, at, fence);
                skip(&mut rewritten, source, &mut copied, end);
                at = end;
                continue;
            }
            if line_is_indented_code(&source[at..]) {
                let end = line_end(source, at);
                skip(&mut rewritten, source, &mut copied, end);
                at = end;
                continue;
            }
        }
        match bytes[at] {
            b'`' if !is_escaped(bytes, at) => {
                let run = backtick_run(bytes, at);
                let end = match closing_backtick_run(bytes, at + run, run) {
                    Some(close) => close + run,
                    None => at + run,
                };
                skip(&mut rewritten, source, &mut copied, end);
                at = end;
            }
            b'\\' if !is_escaped(bytes, at) && bytes.get(at + 1) == Some(&b'[') => {
                if let Some(close) = find_latex_close(bytes, at + 2, b']', true) {
                    let inner = &source[at + 2..close];
                    if !inner.trim().is_empty() {
                        let out = rewritten.get_or_insert_with(|| {
                            let mut out = String::with_capacity(source.len());
                            out.push_str(&source[..copied]);
                            out
                        });
                        out.push_str(&source[copied..at]);
                        out.push_str("$$");
                        out.push_str(inner);
                        out.push_str("$$");
                        copied = close + 2;
                        at = close + 2;
                        continue;
                    }
                }
                at += 2;
            }
            b'\\' if !is_escaped(bytes, at) && bytes.get(at + 1) == Some(&b'(') => {
                if let Some(close) = find_latex_close(bytes, at + 2, b')', false) {
                    let inner = &source[at + 2..close];
                    let trimmed = inner.trim();
                    if !trimmed.is_empty() && !inner.contains('\n') {
                        let out = rewritten.get_or_insert_with(|| {
                            let mut out = String::with_capacity(source.len());
                            out.push_str(&source[..copied]);
                            out
                        });
                        out.push_str(&source[copied..at]);
                        let lead_trim = inner.len() - inner.trim_start().len();
                        let trail_trim = inner.trim_start().len() - trimmed.len();
                        out.push('$');
                        for _ in 0..(1 + lead_trim) {
                            removals.positions.push(out.len());
                        }
                        out.push_str(trimmed);
                        for _ in 0..(1 + trail_trim) {
                            removals.positions.push(out.len());
                        }
                        out.push('$');
                        copied = close + 2;
                        at = close + 2;
                        continue;
                    }
                }
                at += 2;
            }
            _ => at += 1,
        }
    }
    let mut out = rewritten?;
    out.push_str(&source[copied..]);
    Some((out, removals))
}

fn find_latex_close(bytes: &[u8], from: usize, close_byte: u8, multiline: bool) -> Option<usize> {
    let mut at = from;
    while at + 1 < bytes.len() {
        if !multiline && bytes[at] == b'\n' && bytes.get(at + 1) == Some(&b'\n') {
            return None;
        }
        if bytes[at] == b'\\' && !is_escaped(bytes, at) && bytes[at + 1] == close_byte {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// Wrap inline link and image destinations that spell an absolute path with
/// literal spaces in pulldown-cmark's angle-bracket form: CommonMark ends a
/// destination at its first space, so such a link otherwise stays plain text.
/// Code keeps its spelling — a fenced block, an indented line or an inline
/// code span is copied verbatim — and a destination that is already bracketed
/// or whose closing `)` has not streamed in yet is left alone, which makes
/// the rewrite idempotent and safe while text is still arriving.
fn rewrite_absolute_destinations(source: &str) -> Option<(String, Insertions)> {
    if !source.contains("](") {
        return None;
    }
    let bytes = source.as_bytes();
    let mut rewritten: Option<String> = None;
    let mut insertions = Insertions::default();
    // Bytes before this are already in `rewritten`; skipped regions advance
    // it without copying, so the next splice stays contiguous.
    let mut copied = 0usize;
    let mut at = 0usize;
    while at < bytes.len() {
        if at == 0 || bytes[at - 1] == b'\n' {
            if let Some(fence) = fence_open(&source[at..]) {
                let end = skip_fenced_block(source, at, fence);
                skip(&mut rewritten, source, &mut copied, end);
                at = end;
                continue;
            }
            if line_is_indented_code(&source[at..]) {
                let end = line_end(source, at);
                skip(&mut rewritten, source, &mut copied, end);
                at = end;
                continue;
            }
        }
        match bytes[at] {
            b'`' if !is_escaped(bytes, at) => {
                let run = backtick_run(bytes, at);
                let end = match closing_backtick_run(bytes, at + run, run) {
                    Some(close) => close + run,
                    None => at + run,
                };
                skip(&mut rewritten, source, &mut copied, end);
                at = end;
            }
            b']' if bytes.get(at + 1) == Some(&b'(') && !is_escaped(bytes, at) => {
                let start = skip_destination_spaces(bytes, at + 2);
                let Some(close) = destination_close(bytes, start) else {
                    at += 2;
                    continue;
                };
                let destination = source[start..close].trim_end_matches(' ');
                if absolute_destination_with_spaces(destination) {
                    let out = match &mut rewritten {
                        Some(out) => out,
                        None => rewritten.insert({
                            // Nothing is copied until the first rewrite; the
                            // skipped code regions ahead of it come along with
                            // the prefix.
                            let mut out = String::with_capacity(source.len() + 8);
                            out.push_str(&source[..copied]);
                            out
                        }),
                    };
                    out.push_str(&source[copied..start]);
                    insertions.positions.push(out.len());
                    out.push('<');
                    out.push_str(destination);
                    insertions.positions.push(out.len());
                    out.push('>');
                    copied = start + destination.len();
                }
                at = close + 1;
            }
            _ => at += 1,
        }
    }
    let mut out = rewritten?;
    out.push_str(&source[copied..]);
    Some((out, insertions))
}

/// Advance the copy cursor over a region that keeps its spelling, appending
/// it to the rewritten text when a rewrite is already in progress.
fn skip(rewritten: &mut Option<String>, source: &str, copied: &mut usize, until: usize) {
    if let Some(out) = rewritten {
        out.push_str(&source[*copied..until]);
    }
    *copied = until;
}

/// Whether a destination needs the angle-bracket rewrite: an absolute path
/// with at least one literal space that stays inside the absolute-path
/// envelope the link classifier accepts. `file://` destinations are exempt
/// from the file-name dot rule, exactly as they are when classified.
fn absolute_destination_with_spaces(destination: &str) -> bool {
    if !destination.contains(' ') {
        return false;
    }
    let path = match destination.strip_prefix("file://") {
        Some(rest) => {
            // Only an empty host keeps this a file path; `file://localhost`
            // and friends are ordinary URLs.
            let host_end = rest.find('/').unwrap_or(rest.len());
            if !rest[..host_end].is_empty() {
                return false;
            }
            &rest[host_end..]
        }
        None if destination.starts_with('/') => destination,
        None => return false,
    };
    if path.len() <= 1
        || path.starts_with("//")
        || path.ends_with('/')
        || destination.contains(['\\', '?'])
        || destination.chars().any(char::is_control)
        || destination
            .split('/')
            .any(|part| matches!(part, "." | ".."))
    {
        return false;
    }
    let file_name = path.rsplit('/').next().unwrap_or(path);
    destination.starts_with("file://") || file_name.contains('.')
}

/// A fence opener: up to three leading spaces, then at least three backticks
/// or tildes. Returns the fence byte and its run length.
fn fence_open(line: &str) -> Option<(u8, usize)> {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take_while(|&&byte| byte == b' ').count();
    if indent > 3 {
        return None;
    }
    let fence = *bytes.get(indent)?;
    if !matches!(fence, b'`' | b'~') {
        return None;
    }
    let len = bytes[indent..].iter().take_while(|&&b| b == fence).count();
    (len >= 3).then_some((fence, len))
}

/// The byte after a fenced block's closing line (or the end of the source for
/// a still-open fence, whose body is literal by definition).
fn skip_fenced_block(source: &str, at: usize, (fence, len): (u8, usize)) -> usize {
    let bytes = source.as_bytes();
    let mut cursor = line_end(source, at);
    while cursor < bytes.len() {
        let end = line_end(source, cursor);
        let line = &bytes[cursor..end];
        let indent = line.iter().take_while(|&&byte| byte == b' ').count();
        if indent <= 3 {
            let run = line[indent..].iter().take_while(|&&b| b == fence).count();
            let rest = line.get(indent + run..).unwrap_or_default();
            if run >= len
                && rest
                    .iter()
                    .all(|&byte| byte == b' ' || byte == b'\n' || byte == b'\r')
            {
                return end;
            }
        }
        cursor = end;
    }
    bytes.len()
}

/// Whether a line opens indented code: four leading spaces or a tab. The
/// rewrite only needs the conservative direction — a line it treats as code
/// just keeps today's plain-text rendering.
fn line_is_indented_code(line: &str) -> bool {
    line.starts_with('\t') || line.as_bytes().iter().take_while(|&&b| b == b' ').count() >= 4
}

fn line_end(source: &str, at: usize) -> usize {
    source.as_bytes()[at..]
        .iter()
        .position(|&byte| byte == b'\n')
        .map(|run| at + run + 1)
        .unwrap_or(source.len())
}

/// An odd number of backslashes before `at` escapes the byte there.
fn is_escaped(bytes: &[u8], at: usize) -> bool {
    bytes[..at]
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count()
        % 2
        == 1
}

fn backtick_run(bytes: &[u8], at: usize) -> usize {
    bytes[at..].iter().take_while(|&&byte| byte == b'`').count()
}

/// The start of the next backtick run as long as `run`, if any: an inline
/// code span either closes with its own run length or stays literal.
fn closing_backtick_run(bytes: &[u8], from: usize, run: usize) -> Option<usize> {
    let mut at = from;
    while at < bytes.len() {
        if bytes[at] == b'`' {
            let len = backtick_run(bytes, at);
            if len == run {
                return Some(at);
            }
            at += len;
        } else {
            at += 1;
        }
    }
    None
}

fn skip_destination_spaces(bytes: &[u8], at: usize) -> usize {
    let mut at = at;
    while bytes.get(at) == Some(&b' ') {
        at += 1;
    }
    at
}

/// The first unescaped `)` at paren depth zero — the destination's end. `)`
/// inside balanced parentheses belongs to the path, an escaped `)` does not
/// close, and a control character (a newline mid-destination, a tab) leaves
/// the link alone rather than guessing at its shape.
fn destination_close(bytes: &[u8], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = start;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'(' => {
                depth += 1;
                at += 1;
            }
            b')' if depth == 0 => return Some(at),
            b')' => {
                depth -= 1;
                at += 1;
            }
            byte if byte.is_ascii_control() => return None,
            _ => at += 1,
        }
    }
    None
}

struct Cursor<'a, 'e> {
    source: &'a str,
    events: &'a [(Event<'e>, Range<usize>, Range<usize>)],
    ix: usize,
}

impl<'a, 'e> Cursor<'a, 'e> {
    fn peek(&self) -> Option<&(Event<'e>, Range<usize>, Range<usize>)> {
        self.events.get(self.ix)
    }

    fn peek_event(&self) -> Option<&Event<'e>> {
        self.peek().map(|(e, _, _)| e)
    }

    fn bump(&mut self) {
        self.ix += 1;
    }

    fn next_event(&mut self) -> Option<Event<'e>> {
        let event = self.events.get(self.ix).map(|(e, _, _)| e.clone());
        if event.is_some() {
            self.ix += 1;
        }
        event
    }
}

fn is_block_tag(tag: &Tag) -> bool {
    matches!(
        tag,
        Tag::Paragraph
            | Tag::Heading { .. }
            | Tag::CodeBlock(_)
            | Tag::BlockQuote(_)
            | Tag::List(_)
            | Tag::Item
            | Tag::Table(_)
            | Tag::HtmlBlock
            | Tag::FootnoteDefinition(_)
    )
}

/// Consume a `Start(tag)` and everything through its matching `End`, producing
/// block(s). Unknown containers are transparent (children splice in).
fn parse_started_block(cur: &mut Cursor) -> Vec<Block> {
    let Some(Event::Start(tag)) = cur.next_event() else {
        return Vec::new();
    };
    match tag {
        Tag::Paragraph => parse_paragraph_blocks(cur),
        Tag::Heading { level, .. } => vec![Block::Heading {
            level: heading_level(level),
            runs: parse_inline_container(cur, &InlineStyle::default()),
        }],
        Tag::CodeBlock(kind) => {
            let language = match kind {
                CodeBlockKind::Fenced(info) => {
                    let lang = info.split_whitespace().next().unwrap_or("");
                    if lang.is_empty() {
                        None
                    } else {
                        Some(lang.to_string())
                    }
                }
                CodeBlockKind::Indented => None,
            };
            let mut code = String::new();
            loop {
                match cur.next_event() {
                    Some(Event::Text(t)) => code.push_str(&t),
                    Some(Event::End(_)) | None => break,
                    Some(_) => {}
                }
            }
            // Fenced blocks carry a trailing newline; render per-line without it.
            if code.ends_with('\n') {
                code.pop();
            }
            vec![Block::CodeBlock { language, code }]
        }
        Tag::BlockQuote(Some(kind)) => vec![Block::Callout {
            kind: match kind {
                pulldown_cmark::BlockQuoteKind::Note => CalloutKind::Note,
                pulldown_cmark::BlockQuoteKind::Tip => CalloutKind::Tip,
                pulldown_cmark::BlockQuoteKind::Important => CalloutKind::Important,
                pulldown_cmark::BlockQuoteKind::Warning => CalloutKind::Warning,
                pulldown_cmark::BlockQuoteKind::Caution => CalloutKind::Caution,
            },
            children: parse_block_sequence(cur),
        }],
        Tag::BlockQuote(None) => vec![Block::BlockQuote {
            children: parse_block_sequence(cur),
        }],
        Tag::List(start) => {
            let mut items = Vec::new();
            loop {
                match cur.peek_event() {
                    Some(Event::Start(Tag::Item)) => {
                        cur.bump();
                        items.push(parse_block_sequence(cur));
                    }
                    Some(Event::End(_)) | None => {
                        cur.bump();
                        break;
                    }
                    Some(_) => cur.bump(),
                }
            }
            vec![Block::List {
                marker: start.map_or(ListMarker::Bullet, ListMarker::Number),
                items,
            }]
        }
        Tag::Table(align) => {
            let align = align
                .iter()
                .map(|a| match a {
                    Alignment::Center => TableAlign::Center,
                    Alignment::Right => TableAlign::Right,
                    Alignment::None | Alignment::Left => TableAlign::Left,
                })
                .collect();
            vec![parse_table(cur, align)]
        }
        Tag::HtmlBlock => {
            // Render raw HTML blocks as plain text (zuse's markdown does the same).
            let mut text = String::new();
            loop {
                match cur.next_event() {
                    Some(Event::Html(t)) | Some(Event::Text(t)) => text.push_str(&t),
                    Some(Event::End(_)) | None => break,
                    Some(_) => {}
                }
            }
            let text = text.trim_end_matches('\n').to_string();
            if text.is_empty() {
                Vec::new()
            } else {
                vec![Block::Paragraph {
                    runs: vec![InlineRun {
                        text,
                        style: InlineStyle::default(),
                    }],
                }]
            }
        }
        // Transparent containers (footnote definitions when enabled, etc.).
        _ => parse_block_sequence(cur),
    }
}

/// Parse a block sequence until the container's `End` (consumed). Bare inline
/// events (tight list items) accumulate into an implicit paragraph.
fn parse_block_sequence(cur: &mut Cursor) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut inline_acc: Vec<InlineRun> = Vec::new();
    while let Some(event) = cur.peek_event() {
        match event {
            Event::End(_) => {
                cur.bump();
                break;
            }
            Event::Start(tag) if is_block_tag(tag) => {
                flush_paragraph(&mut out, &mut inline_acc);
                out.extend(parse_started_block(cur));
            }
            Event::Rule => {
                flush_paragraph(&mut out, &mut inline_acc);
                cur.bump();
                out.push(Block::Rule);
            }
            Event::DisplayMath(latex) => {
                let latex = latex.trim().to_string();
                cur.bump();
                if !latex.is_empty() {
                    flush_paragraph(&mut out, &mut inline_acc);
                    out.push(Block::Math { latex });
                }
            }
            _ => parse_inline_event(cur, &mut inline_acc, &InlineStyle::default()),
        }
    }
    flush_paragraph(&mut out, &mut inline_acc);
    out
}

fn flush_paragraph(out: &mut Vec<Block>, acc: &mut Vec<InlineRun>) {
    let mut runs = autolink_runs(merge_runs(std::mem::take(acc)));
    while runs
        .first()
        .is_some_and(|r| r.style == InlineStyle::default() && r.text.trim().is_empty())
    {
        runs.remove(0);
    }
    while runs
        .last()
        .is_some_and(|r| r.style == InlineStyle::default() && r.text.trim().is_empty())
    {
        runs.pop();
    }
    if !runs.is_empty() {
        out.push(Block::Paragraph { runs });
    }
}

fn parse_paragraph_blocks(cur: &mut Cursor) -> Vec<Block> {
    let mut out = Vec::new();
    let mut acc = Vec::new();
    while let Some(event) = cur.peek_event() {
        match event {
            Event::End(_) => {
                cur.bump();
                break;
            }
            Event::DisplayMath(latex) => {
                let latex = latex.trim().to_string();
                cur.bump();
                if !latex.is_empty() {
                    flush_paragraph(&mut out, &mut acc);
                    out.push(Block::Math { latex });
                }
            }
            _ => parse_inline_event(cur, &mut acc, &InlineStyle::default()),
        }
    }
    flush_paragraph(&mut out, &mut acc);
    out
}

fn parse_table(cur: &mut Cursor, align: Vec<TableAlign>) -> Block {
    let mut header = Vec::new();
    let mut rows = Vec::new();
    loop {
        match cur.peek_event() {
            Some(Event::Start(Tag::TableHead)) => {
                cur.bump();
                header = parse_table_cells(cur);
            }
            Some(Event::Start(Tag::TableRow)) => {
                cur.bump();
                rows.push(parse_table_cells(cur));
            }
            Some(Event::End(_)) | None => {
                cur.bump();
                break;
            }
            Some(_) => cur.bump(),
        }
    }
    Block::Table {
        header,
        rows,
        align,
    }
}

fn parse_table_cells(cur: &mut Cursor) -> Vec<Vec<InlineRun>> {
    let mut cells = Vec::new();
    loop {
        match cur.peek_event() {
            Some(Event::Start(Tag::TableCell)) => {
                cur.bump();
                cells.push(parse_inline_container(cur, &InlineStyle::default()));
            }
            Some(Event::End(_)) | None => {
                cur.bump();
                break;
            }
            Some(_) => cur.bump(),
        }
    }
    cells
}

/// Parse inline events until the container's `End` (consumed).
fn parse_inline_container(cur: &mut Cursor, style: &InlineStyle) -> Vec<InlineRun> {
    let mut runs = Vec::new();
    while let Some(event) = cur.peek_event() {
        if matches!(event, Event::End(_)) {
            cur.bump();
            break;
        }
        parse_inline_event(cur, &mut runs, style);
    }
    // Autolink AFTER merging: pulldown splits Text events at would-be
    // emphasis chars ("…/Foo_(bar)" arrives as three events), so scanning
    // per-event would truncate URLs at every underscore.
    autolink_runs(merge_runs(runs))
}

fn parse_inline_event(cur: &mut Cursor, runs: &mut Vec<InlineRun>, style: &InlineStyle) {
    let (range, raw_range) = match cur.peek() {
        Some((_, range, raw)) => (Some(range.clone()), Some(raw.clone())),
        None => (None, None),
    };
    let Some(event) = cur.next_event() else {
        return;
    };
    let push = |runs: &mut Vec<InlineRun>, text: String, style: InlineStyle| {
        if !text.is_empty() {
            runs.push(InlineRun { text, style });
        }
    };
    match event {
        Event::Text(t) => push(runs, t.into_string(), style.clone()),
        Event::Code(t) => {
            let mut s = style.clone();
            s.code = true;
            push(runs, t.into_string(), s);
        }
        Event::InlineMath(t) => {
            let rejected = raw_range.as_ref().is_some_and(|r| {
                let slice = cur.source.get(r.clone()).unwrap_or("");
                let (inner, after_close) =
                    if slice.starts_with('$') && slice.ends_with('$') && slice.len() >= 2 {
                        (&slice[1..slice.len() - 1], r.end)
                    } else {
                        (slice, r.end.saturating_add(1))
                    };
                let followed_by_digit = cur
                    .source
                    .as_bytes()
                    .get(after_close)
                    .is_some_and(|b| b.is_ascii_digit());
                inner.is_empty()
                    || inner.starts_with(char::is_whitespace)
                    || inner.ends_with(char::is_whitespace)
                    || followed_by_digit
            });
            if t.is_empty() || rejected {
                let literal = raw_range
                    .and_then(|r| {
                        let slice = cur.source.get(r.clone())?;
                        if slice.starts_with('$') && slice.ends_with('$') {
                            Some(slice.to_owned())
                        } else {
                            Some(format!("${slice}$"))
                        }
                    })
                    .unwrap_or_else(|| format!("${t}$"));
                push(runs, literal, style.clone());
            } else {
                let mut s = style.clone();
                s.math = true;
                push(runs, t.into_string(), s);
            }
        }
        Event::DisplayMath(t) => {
            let mut s = style.clone();
            s.math = true;
            push(runs, t.trim().to_string(), s);
        }
        Event::SoftBreak => push(runs, " ".into(), style.clone()),
        Event::HardBreak => push(runs, "\n".into(), style.clone()),
        Event::Html(t) | Event::InlineHtml(t) => push(runs, t.into_string(), style.clone()),
        Event::TaskListMarker(done) => {
            let mut style = style.clone();
            style.task = Some(TaskMarker {
                checked: done,
                range: range.unwrap(),
            });
            push(
                runs,
                if done { "[x] ".into() } else { "[ ] ".into() },
                style,
            );
        }
        Event::FootnoteReference(t) => push(runs, format!("[{t}]"), style.clone()),
        Event::Start(tag) => {
            let mut inner = style.clone();
            match tag {
                Tag::Emphasis => inner.italic = true,
                Tag::Strong => inner.bold = true,
                Tag::Strikethrough => inner.strikethrough = true,
                Tag::Image {
                    dest_url, title, ..
                } => {
                    let alt: String = parse_inline_container(cur, style)
                        .iter()
                        .map(|run| run.text.as_str())
                        .collect();
                    inner.image = Some(InlineImage {
                        source: dest_url.to_string(),
                        alt: alt.clone(),
                        title: title.to_string(),
                        link: style.link.clone(),
                        width: None,
                        height: None,
                        dark_source: None,
                    });
                    inner.link = Some(dest_url.into_string());
                    runs.push(InlineRun {
                        text: alt,
                        style: inner,
                    });
                    return;
                }
                Tag::Link { dest_url, .. } => {
                    inner.link = Some(dest_url.into_string());
                }
                _ => {}
            }
            runs.extend(parse_inline_container(cur, &inner));
        }
        // `End` is consumed by the container loop; anything else is ignored.
        _ => {}
    }
}

/// Promote bare `http(s)://` and `file:///` URLs into link runs — GFM's
/// autolink extension, which pulldown-cmark has no option for (agents paste
/// naked PR/issue URLs and `file:///` paths constantly; user report: the link
/// isn't clickable). Runs already inside a link or code span pass through
/// untouched. Idempotent, so nested containers re-applying it on their merged
/// output is harmless.
fn autolink_runs(runs: Vec<InlineRun>) -> Vec<InlineRun> {
    let mut out = Vec::with_capacity(runs.len());
    for run in runs {
        if run.style.link.is_some() || run.style.code || run.style.math {
            out.push(run);
        } else {
            push_text_autolinked(&mut out, &run.text, &run.style);
        }
    }
    out
}

fn push_text_autolinked(runs: &mut Vec<InlineRun>, text: &str, style: &InlineStyle) {
    let push = |runs: &mut Vec<InlineRun>, text: &str, style: InlineStyle| {
        if !text.is_empty() {
            runs.push(InlineRun {
                text: text.to_string(),
                style,
            });
        }
    };
    let mut rest = text;
    while let Some((at, scheme)) = find_url_start(rest) {
        let from = &rest[at..];
        let len = bare_url_len(from);
        let candidate = &from[..len];
        let valid = len > scheme
            && (!candidate.starts_with("file:///")
                || (!candidate["file:///".len()..].starts_with('/')
                    && !candidate.ends_with('/')
                    && !candidate.contains('?')));
        if !valid {
            // A scheme with nothing usable after it stays text (don't re-find it).
            let advance = len.max(scheme);
            push(runs, &rest[..at + advance], style.clone());
            rest = &from[advance..];
            continue;
        }
        push(runs, &rest[..at], style.clone());
        let mut linked = style.clone();
        linked.link = Some(candidate.to_string());
        push(runs, candidate, linked);
        rest = &from[len..];
    }
    push(runs, rest, style.clone());
}

/// First viable `http(s)://` or `file:///` occurrence: not glued to a
/// preceding alphanumeric (`foohttps://…` / `foofile:///…` stay text, per
/// GFM's boundary rule). Returns `(byte_offset, scheme_len)`.
fn find_url_start(text: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    while from < text.len() {
        let slice = &text[from..];
        let next = [
            slice.find("https://").map(|i| (i, "https://".len())),
            slice.find("http://").map(|i| (i, "http://".len())),
            slice.find("file:///").map(|i| (i, "file:///".len())),
        ]
        .into_iter()
        .flatten()
        .min_by_key(|&(i, _)| i)?;
        let at = from + next.0;
        let scheme_len = next.1;
        let boundary = text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        if boundary {
            return Some((at, scheme_len));
        }
        from = at + scheme_len;
    }
    None
}

/// Byte length of the bare URL at the start of `text`: run to whitespace (or
/// a delimiter that never appears in pasted URLs, section markers included,
/// so `<summary>https://…</summary>` doesn't link through its end marker),
/// then trim the trailing punctuation GFM excludes — a closing paren only stays when an opener
/// inside the URL balances it ("…/Foo_(bar))" keeps one, sheds one).
fn bare_url_len(text: &str) -> usize {
    let end = text
        .char_indices()
        .find(|(_, c)| {
            c.is_whitespace()
                || matches!(c, '<' | '>' | '"' | '\'' | '`')
                || DETAILS_MARKERS.contains(c)
        })
        .map_or(text.len(), |(i, _)| i);
    let mut url = &text[..end];
    while let Some(last) = url.chars().next_back() {
        let trim = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '*' | '_' | '~' => true,
            ')' => url.matches('(').count() < url.matches(')').count(),
            _ => false,
        };
        if !trim {
            break;
        }
        url = &url[..url.len() - last.len_utf8()];
    }
    url.len()
}

/// Merge adjacent identically-styled runs (keeps run counts small and makes the
/// tree canonical for equality tests).
fn merge_runs(runs: Vec<InlineRun>) -> Vec<InlineRun> {
    let mut out: Vec<InlineRun> = Vec::with_capacity(runs.len());
    for run in runs {
        match out.last_mut() {
            Some(last)
                if last.style == run.style && run.style.image.is_none() && !run.style.math =>
            {
                last.text.push_str(&run.text)
            }
            _ => out.push(run),
        }
    }
    out
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

// ---------------------------------------------------------------------------
// Incremental parse
// ---------------------------------------------------------------------------

/// Streaming parser: appends reparse only from the last stable top-level block
/// boundary (snapped back to a line start so indentation context survives).
#[derive(Debug, Default)]
pub struct IncrementalParser {
    source: String,
    tree: BlockTree,
    /// Display-only replacement for the last top-level block when its source
    /// has hanging inline markers ([`crate::mend`]): `None` means the display
    /// tree is exactly [`Self::tree`]. Never fed back into the incremental
    /// state — the canonical tree stays parity-exact with `parse_full`.
    display_tail: Option<Vec<Arc<TopBlock>>>,
    /// Link-reference definitions act at a distance — full reparses only.
    full_only: bool,
    /// Bytes fed through `parse_full` by the most recent `set_text`/`append`/
    /// `reset` — instrumentation proving per-append work is O(tail), not
    /// O(total). 0 for a no-op set_text.
    last_parse_bytes: usize,
    /// Number of leading top-level blocks guaranteed untouched by the most
    /// recent update (render caches for these blocks stay valid).
    stable_prefix_blocks: usize,
}

impl IncrementalParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn tree(&self) -> &BlockTree {
        &self.tree
    }

    /// The tree to render while streaming: the canonical tree with the last
    /// block swapped for its mended parse when inline markers hang (an
    /// unclosed `**bold`, a half-streamed `[link](url…`). Same shape and cost
    /// as `tree().clone()` — the stable prefix shares its blocks; only a
    /// hanging tail adds one O(tail) reparse, done at append time.
    pub fn display_tree(&self) -> BlockTree {
        let Some(tail) = &self.display_tail else {
            return self.tree.clone();
        };
        let stable = &self.tree.blocks[..self.tree.blocks.len() - 1];
        let mut blocks = Vec::with_capacity(stable.len() + tail.len());
        blocks.extend_from_slice(stable);
        blocks.extend_from_slice(tail);
        BlockTree { blocks }
    }

    /// Bytes actually reparsed by the last update (see field docs).
    pub fn last_parse_bytes(&self) -> usize {
        self.last_parse_bytes
    }

    /// Leading top-level blocks left untouched by the last update.
    pub fn stable_prefix_blocks(&self) -> usize {
        self.stable_prefix_blocks
    }

    /// Set the source: appends take the incremental path, anything else resets.
    pub fn set_text(&mut self, text: &str) {
        if text.len() >= self.source.len() && text.starts_with(self.source.as_str()) {
            let delta = &text[self.source.len()..];
            if delta.is_empty() {
                self.last_parse_bytes = 0;
                self.stable_prefix_blocks = self.tree.blocks.len();
                return;
            }
            self.append(delta);
        } else {
            self.reset(text);
        }
    }

    pub fn reset(&mut self, text: &str) {
        self.source = text.to_string();
        self.full_only = has_link_defs(text);
        self.tree = parse_full(text);
        self.last_parse_bytes = text.len();
        self.stable_prefix_blocks = 0;
        self.remend();
    }

    /// Append streamed text, reparsing from the last stable boundary.
    pub fn append(&mut self, delta: &str) {
        if delta.is_empty() {
            self.last_parse_bytes = 0;
            self.stable_prefix_blocks = self.tree.blocks.len();
            return;
        }
        // The delta may complete a line begun earlier — rescan from that line's
        // start when checking for definitions.
        let scan_from = self.source.rfind('\n').map(|i| i + 1).unwrap_or(0);
        self.source.push_str(delta);
        if !self.full_only && has_link_defs(&self.source[scan_from..]) {
            self.full_only = true;
        }
        if self.full_only {
            self.tree = parse_full(&self.source);
            self.last_parse_bytes = self.source.len();
            self.stable_prefix_blocks = 0;
            self.remend();
            return;
        }

        // Stable boundary: start of the SECOND-to-last top-level block, snapped
        // back to its line start (keeps indented-code / fenced-indent context
        // intact). Reparsing the last two blocks — not just the last — covers
        // continuation merges: a trailing paragraph like `3` can become `3.`
        // and fuse into the preceding loose list. Merges cannot cascade
        // further back (a block's separation from its predecessor is decided
        // by its own already-streamed leading bytes), so two blocks suffice;
        // the parity tests stream corpora to hold this invariant.
        let boundary = match self.tree.blocks.len() {
            0 | 1 => 0,
            n => self.tree.blocks[n - 2].range.start,
        };
        let boundary = self.source[..boundary]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);

        let tail = parse_at(&self.source[boundary..], boundary);
        self.last_parse_bytes = self.source.len() - boundary;
        self.tree.blocks.retain(|b| b.range.start < boundary);
        self.stable_prefix_blocks = self.tree.blocks.len();
        for top in tail.blocks {
            self.tree.blocks.push(top);
        }
        self.remend();
    }

    /// Recompute the display tail: mend hanging inline markers in the last
    /// top-level block (only place they can hang — a blank line settles a
    /// block, and CommonMark keeps unclosed markers literal across it) and
    /// reparse just that block's source. `close_hanging` is one O(last block)
    /// scan and returns `None` when nothing hangs, so the extra parse happens
    /// only while a marker is actually open.
    fn remend(&mut self) {
        self.display_tail = None;
        let Some(last) = self.tree.blocks.last() else {
            return;
        };
        // Code blocks render an unclosed fence verbatim (already stable);
        // rules and tables have no inline tail to mend.
        if matches!(
            last.block,
            Block::CodeBlock { .. } | Block::Math { .. } | Block::Rule | Block::Table { .. }
        ) {
            return;
        }
        let start = last.range.start;
        let Some(mended) = crate::mend::close_hanging(&self.source[start..]) else {
            return;
        };
        // Count toward the O(tail) instrumentation — this is real parse work,
        // in the same bound as the reparse that produced the block.
        self.last_parse_bytes += mended.len();
        let mut tail = parse_at(&mended, start).blocks;
        for top in &mut tail {
            let top = Arc::make_mut(top);
            // Display ranges point back into the unmended source; synthetic
            // closers at the end clamp away.
            top.range.end = top.range.end.min(self.source.len());
        }
        self.display_tail = Some(tail);
    }
}

/// Conservative detector for link-reference-definition lines
/// (`[label]: destination`, up to 3 leading spaces).
fn has_link_defs(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        line.len() - trimmed.len() <= 3 && trimmed.starts_with('[') && trimmed.contains("]:")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(chunks: usize, text: &str) -> IncrementalParser {
        let mut p = IncrementalParser::new();
        let bytes = text.as_bytes();
        let mut start = 0;
        while start < bytes.len() {
            let mut end = (start + chunks).min(bytes.len());
            while end < bytes.len() && !text.is_char_boundary(end) {
                end += 1;
            }
            p.append(&text[start..end]);
            start = end;
        }
        p
    }

    const CORPORA: &[&str] = &[
        "# Title\n\nHello **bold** and *italic* and `code` and ~~gone~~.\n",
        "Paragraph one\nlazy continuation\n\nParagraph two with a [link](https://x.dev).\n",
        "- item one\n- item two\n  - nested a\n  - nested b\n- item three\n\ntail\n",
        "1. first\n2. second\n\n   loose paragraph in item\n\n3. third\n",
        "```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\nafter code\n",
        "intro\n\n```\nunclosed fence streaming",
        "> quoted line\n> more quote\n>\n> - a list in a quote\n\nplain\n",
        "| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\ndone\n",
        "setext candidate\n===\n\nnext para\n---\n",
        "***\n\ntext between rules\n\n---\n",
        "- [x] done task\n- [ ] open task\n",
        "    indented code line one\n    line two\n\npara\n",
        "see [it's here](/tmp/2026/Some Folder/it's here.txt) and `[raw](/tmp/a b.md)`\n",
        "text\n\n```\n[x](/tmp/a b.md)\n```\n\nafter [y](file:///tmp/c d.md)\n",
        "para with <span>inline html</span> inside\n\n<div>\nblock html\n</div>\n",
        "###### deep heading\n\n#### h4\n",
    ];

    #[test]
    fn incremental_matches_full_on_streamed_corpora() {
        for (ci, corpus) in CORPORA.iter().enumerate() {
            let full = parse_full(corpus);
            for chunk in [1usize, 2, 3, 7, 16, 64] {
                let inc = stream(chunk, corpus);
                assert_eq!(
                    inc.tree(),
                    &full,
                    "corpus {ci} diverged at chunk size {chunk}:\n{corpus}"
                );
            }
        }
    }
}

#[cfg(test)]
mod destination_rewrite_tests {
    use super::*;

    fn paragraph(source: &str) -> Vec<InlineRun> {
        let tree = parse_full(source);
        let Some(TopBlock {
            block: Block::Paragraph { runs },
            ..
        }) = tree.blocks.first().map(|top| top.as_ref())
        else {
            panic!("expected a paragraph for {source:?}");
        };
        runs.clone()
    }

    fn link_of(runs: &[InlineRun]) -> Option<&str> {
        runs.iter().find_map(|run| run.style.link.as_deref())
    }

    fn text(runs: &[InlineRun]) -> String {
        runs.iter().map(|run| run.text.as_str()).collect()
    }

    #[test]
    fn non_absolute_or_unsafe_destinations_keep_their_text() {
        for source in [
            // Relative destinations with spaces stay plain text.
            "[x](Some Folder/a.md)",
            // The file-name dot rule applies to plain absolute paths.
            "[x](/usr/bin/some thing)",
            // `file://localhost` is an ordinary URL, not a host path.
            "[x](file://localhost/tmp/a b.md)",
            "[x](/tmp/a b/c/)",
            "[x](/tmp/a?b c.md)",
            "[x](/tmp/../a b.md)",
        ] {
            let runs = paragraph(source);
            assert_eq!(link_of(&runs), None, "{source}");
            assert!(text(&runs).contains('('), "{source} should stay literal");
        }
    }

    #[test]
    fn bare_file_urls_autolink_and_leave_non_files_alone() {
        assert_eq!(
            link_of(&paragraph("Switch agent: file:///home/swaraj/clip.mp4")),
            Some("file:///home/swaraj/clip.mp4")
        );
        assert_eq!(
            link_of(&paragraph("See (file:///home/swaraj/a.rs:12), done.")),
            Some("file:///home/swaraj/a.rs:12")
        );
        for non_link in [
            "foofile:///tmp/a.mp4 is glued",
            "the file:/// scheme alone",
            "file://localhost/tmp/a.mp4 host",
            "Folder: file:///tmp/out/",
            "`file:///tmp/a.mp4` in code",
        ] {
            assert_eq!(link_of(&paragraph(non_link)), None, "{non_link}");
        }
    }
}
