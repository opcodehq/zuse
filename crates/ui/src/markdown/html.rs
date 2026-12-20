//! Raw HTML in Markdown, the way READMEs and pull request descriptions use
//! it: `<p>`, `<a>`, `<img>`, `<picture>`, `<details>`, headings, emphasis
//! and lists become the Markdown they stand for, so they render instead of
//! showing as tag soup.
//!
//! Only HTML tokens are converted: tags in inline code and fenced examples
//! remain literal. No DOM is built and nothing runs; scripts, styles and
//! iframes are dropped with their contents, and every other attribute
//! (event handlers included) is ignored.
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::sync::Arc;

use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};
use pulldown_cmark::{Event, Options, Parser};

use super::parser::{self, Block, BlockTree, InlineRun};

/// Starts an image title carrying HTML hints: `width;height;dark source`.
/// [`apply_image_hints`] moves them onto the image after parsing.
const IMAGE_HINT: char = '\u{F8F2}';

/// Opens a block written with `align="center"`. [`parse`] strips it and
/// marks the block centred.
const CENTER: char = '\u{F8F5}';

/// State that spans the separate HTML events of one document: an inline
/// `<a href>` and its `</a>` arrive as two events with Markdown between,
/// and so can a `<script>` and its `</script>`, or a `<picture>`'s
/// `<source>` and `<img>`.
#[derive(Default)]
struct Carry {
    /// Destinations of the open `<a>` tags, innermost last; `None` for an
    /// anchor without an `href`, which only shows its text.
    links: Vec<Option<String>>,
    /// The open `<script>`, `<style>` or `<iframe>` whose content is dropped.
    hidden: Option<String>,
    /// Inside `<picture>`: the source its dark appearance uses.
    dark_source: Option<String>,
}

#[derive(Default)]
struct HtmlSink {
    text: RefCell<String>,
    carry: RefCell<Carry>,
    /// A `<details>` opened and its `<summary>` hasn't come yet.
    awaiting_summary: Cell<bool>,
    /// Where the last image's Markdown ended, to tell whether the output
    /// ends with one (with or without hints).
    image_end: Cell<Option<usize>>,
    /// Open `<ul>`/`<ol>` lists, innermost last: `true` when ordered.
    lists: RefCell<Vec<bool>>,
    /// Inside `<pre>`: its text, held until `</pre>` so the fence can be
    /// longer than any backtick run in it.
    pre: RefCell<Option<String>>,
    /// Where converted blocks start: offset in `text`, and the 1-based line
    /// of the HTML they came from. Maps each block back to its own line.
    marks: RefCell<Vec<(usize, u64)>>,
}

/// Content indentation of an item in `lists`: past every marker above it.
fn item_indent(lists: &[bool]) -> usize {
    lists
        .iter()
        .map(|ordered| if *ordered { 3 } else { 2 })
        .sum()
}

impl HtmlSink {
    fn new(carry: Carry) -> Self {
        Self {
            carry: RefCell::new(carry),
            ..Self::default()
        }
    }

    /// A `<details>` without a `<summary>` reads "Details", as on GitHub.
    fn settle_summary(&self, out: &mut String) {
        if self.awaiting_summary.replace(false) {
            out.push_str("Details\n\n");
        }
    }

    /// Ends a block and notes where the next one starts. Inside a list item
    /// the item's first block stays on its marker line and later ones are
    /// indented to continue the item.
    fn block_break(&self, out: &mut String, line: u64) {
        let lists = self.lists.borrow();
        if lists.is_empty() {
            push_break(out);
        } else {
            let line_start = out.rfind('\n').map_or(0, |ix| ix + 1);
            let current = out[line_start..].trim_start();
            if current == "- " || current == "1. " {
                return;
            }
            push_break(out);
            out.push_str(&" ".repeat(item_indent(&lists)));
        }
        self.marks.borrow_mut().push((out.len(), line));
    }

    /// Flush a `<pre>` as a fenced code block that its text can't close.
    fn flush_pre(&self, out: &mut String) {
        let Some(code) = self.pre.borrow_mut().take() else {
            return;
        };
        // Browsers drop the line break right after `<pre>`.
        let code = code.strip_prefix('\n').unwrap_or(&code);
        let mut longest = 0;
        let mut run = 0;
        for ch in code.chars() {
            run = if ch == '`' { run + 1 } else { 0 };
            longest = longest.max(run);
        }
        let fence = "`".repeat((longest + 1).max(3));
        out.push_str(&fence);
        out.push('\n');
        out.push_str(code);
        if !code.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&fence);
        out.push_str("\n\n");
    }
}

/// Whether `out` sits at the start of a line or a block marker, where HTML
/// layout whitespace would otherwise become Markdown indentation and a
/// leading `#` or `-` would start a block. Looks only at the end of `out`.
fn at_line_start(out: &str) -> bool {
    let trimmed = out.trim_end_matches(' ');
    trimmed.is_empty()
        || trimmed.ends_with('\n')
        || out.ends_with("# ")
        || out.ends_with("- ")
        || out.ends_with(". ")
        || out.ends_with('[')
        || out.ends_with(parser::DETAILS_SUMMARY_START)
        || out.ends_with(CENTER)
}

/// Characters Markdown reads as inline syntax.
fn inline_syntax(ch: char) -> bool {
    matches!(
        ch,
        '\\' | '*' | '_' | '[' | ']' | '`' | '<' | '>' | '&' | '~'
    )
}

/// HTML text as Markdown text: layout whitespace collapses to one space, as
/// a browser shows it, and characters Markdown would read as syntax are
/// escaped, including block starters like `#` or `1.` at a line's start.
/// Entities are already decoded, so `&lt;b&gt;` stays literal.
fn push_text(out: &mut String, text: &str) {
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !out.ends_with([' ', '\n']) && !at_line_start(out) {
                out.push(' ');
            }
            continue;
        }
        let block_start = || match ch {
            '#' | '>' | '-' | '+' | '=' => at_line_start(out),
            // An ordered list marker: up to nine digits opening the line.
            '.' | ')' => {
                let digits = out.bytes().rev().take_while(u8::is_ascii_digit).count();
                (1..=9).contains(&digits) && at_line_start(&out[..out.len() - digits])
            }
            _ => false,
        };
        if inline_syntax(ch) || block_start() {
            out.push('\\');
        }
        out.push(ch);
    }
}

/// An attribute value as Markdown text (an image's alt).
fn escape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\r' | '\n' => out.push(' '),
            ch if inline_syntax(ch) => {
                out.push('\\');
                out.push(ch);
            }
            ch => out.push(ch),
        }
    }
    out
}

/// An attribute value inside a `<…>` link destination or a `"…"` title.
/// The value is already entity-decoded; Markdown decodes entities and
/// escapes again, so `&`, `\`, the delimiters and line breaks are escaped
/// to arrive unchanged.
fn escape_destination(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.trim().chars() {
        match ch {
            '\r' | '\n' => {}
            '\\' | '&' | '<' | '>' | '"' => {
                out.push('\\');
                out.push(ch);
            }
            ch => out.push(ch),
        }
    }
    out
}

/// Ends a block: trailing spaces would read as a hard break.
fn push_break(out: &mut String) {
    let trimmed = out.trim_end_matches(' ').len();
    out.truncate(trimmed);
    out.push_str("\n\n");
}

impl TokenSink for HtmlSink {
    type Handle = ();

    fn process_token(&self, token: Token, line: u64) -> TokenSinkResult<()> {
        let mut out = self.text.borrow_mut();
        match token {
            Token::TagToken(tag) => {
                let name = tag.name.as_ref();
                let start = tag.kind == TagKind::StartTag;
                let mut carry = self.carry.borrow_mut();
                if let Some(hidden) = carry.hidden.as_ref()
                    && (start || name != hidden)
                {
                    return TokenSinkResult::Continue;
                }
                if matches!(name, "script" | "style" | "iframe") {
                    carry.hidden = (start && !tag.self_closing).then(|| name.to_owned());
                    return TokenSinkResult::Continue;
                }
                if self.pre.borrow().is_some() && name != "pre" {
                    return TokenSinkResult::Continue;
                }
                if name == "details" {
                    // Markers the Markdown parse folds into a collapsible
                    // section (`fold_details`).
                    self.settle_summary(&mut out);
                    if start {
                        out.push_str(&format!("\n\n{} ", parser::DETAILS_OPEN));
                        self.awaiting_summary.set(true);
                    } else {
                        out.push_str(&format!("\n\n{}\n\n", parser::DETAILS_CLOSE));
                    }
                    return TokenSinkResult::Continue;
                }
                if name == "summary" {
                    // Marked, so the summary stays with its section even
                    // when blank lines split it off.
                    if start {
                        self.awaiting_summary.set(false);
                        out.push(parser::DETAILS_SUMMARY_START);
                    } else {
                        let trimmed = out.trim_end().len();
                        out.truncate(trimmed);
                        out.push(parser::DETAILS_SUMMARY_END);
                        out.push_str("\n\n");
                    }
                    return TokenSinkResult::Continue;
                }
                self.settle_summary(&mut out);
                let attr = |key: &str| {
                    tag.attrs
                        .iter()
                        .find(|a| a.name.local.as_ref() == key)
                        .map(|a| a.value.as_ref())
                        .unwrap_or("")
                };
                match name {
                    "picture" if !start => carry.dark_source = None,
                    // `<source media="(prefers-color-scheme: dark)" srcset="…">`
                    "source" if start && attr("media").contains("dark") => {
                        let first = attr("srcset").split([' ', ',']).next().unwrap_or("");
                        if !first.is_empty() {
                            carry.dark_source = Some(first.to_owned());
                        }
                    }
                    "img" if start => {
                        let src = escape_destination(attr("src"));
                        let alt = escape_text(attr("alt"));
                        let size = |key: &str| {
                            attr(key)
                                .trim_end_matches("px")
                                .parse::<u32>()
                                .ok()
                                .filter(|n| (1..=4096).contains(n))
                        };
                        let (width, height) = (size("width"), size("height"));
                        let dark = carry
                            .dark_source
                            .as_deref()
                            .map(escape_destination)
                            .unwrap_or_default();
                        let hint = if width.is_some() || height.is_some() || !dark.is_empty() {
                            format!(
                                " \"{IMAGE_HINT}{};{};{dark}\"",
                                width.map(|n| n.to_string()).unwrap_or_default(),
                                height.map(|n| n.to_string()).unwrap_or_default(),
                            )
                        } else {
                            String::new()
                        };
                        if !src.is_empty() {
                            if !out.ends_with([' ', '\n', '[']) && !out.is_empty() {
                                out.push(' ');
                            }
                            out.push_str(&format!("![{alt}](<{src}>{hint})"));
                            self.image_end.set(Some(out.len()));
                        }
                    }
                    "a" if start => {
                        let href = escape_destination(attr("href"));
                        let href = (!href.is_empty()).then_some(href);
                        if href.is_some() {
                            if !out.is_empty() && !out.ends_with([' ', '\n', '[']) {
                                out.push(' ');
                            }
                            out.push('[');
                        }
                        carry.links.push(href);
                    }
                    "a" => {
                        if let Some(Some(href)) = carry.links.pop() {
                            let trimmed = out.trim_end().len();
                            out.truncate(trimmed);
                            if out.ends_with('[') {
                                // Nothing to click: drop the empty label.
                                out.pop();
                            } else {
                                out.push_str(&format!("](<{href}>)"));
                            }
                        }
                    }
                    "strong" | "b" | "em" | "i" | "del" | "s" => {
                        let marker = match name {
                            "strong" | "b" => "**",
                            "em" | "i" => "_",
                            _ => "~~",
                        };
                        if start {
                            if !out.is_empty() && !out.ends_with([' ', '\n', '[']) {
                                out.push(' ');
                            }
                            out.push_str(marker);
                        } else {
                            let trimmed = out.trim_end_matches(' ').len();
                            out.truncate(trimmed);
                            if out.ends_with(marker) {
                                // Empty emphasis would show its markers.
                                let len = out.len() - marker.len();
                                out.truncate(len);
                            } else {
                                out.push_str(marker);
                            }
                        }
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        self.block_break(&mut out, line);
                        if start {
                            let level = name[1..].parse::<usize>().unwrap_or(1);
                            out.push_str(&"#".repeat(level));
                            out.push(' ');
                            if attr("align").eq_ignore_ascii_case("center") {
                                out.push(CENTER);
                            }
                        }
                    }
                    "ul" | "ol" => {
                        let mut lists = self.lists.borrow_mut();
                        // Only the outermost list is its own block.
                        if start {
                            if lists.is_empty() {
                                push_break(&mut out);
                                self.marks.borrow_mut().push((out.len(), line));
                            }
                            lists.push(name == "ol");
                        } else if lists.pop().is_some() && lists.is_empty() {
                            push_break(&mut out);
                        }
                    }
                    "li" if start => {
                        let lists = self.lists.borrow();
                        let trimmed = out.trim_end_matches(' ').len();
                        out.truncate(trimmed);
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        // Nested items indent past their parents' markers.
                        let depth = lists.len().saturating_sub(1);
                        out.push_str(&" ".repeat(item_indent(&lists[..depth])));
                        out.push_str(if lists.last() == Some(&true) {
                            "1. "
                        } else {
                            "- "
                        });
                    }
                    "pre" if start => {
                        self.block_break(&mut out, line);
                        *self.pre.borrow_mut() = Some(String::new());
                    }
                    "pre" => self.flush_pre(&mut out),
                    "hr" => {
                        self.block_break(&mut out, line);
                        out.push_str("---\n\n");
                    }
                    // Only a paragraph: a centred `<div>` wraps whole sections,
                    // which stay in the reading column.
                    "p" if start && attr("align").eq_ignore_ascii_case("center") => {
                        self.block_break(&mut out, line);
                        out.push(CENTER);
                    }
                    "p" | "div" | "br" | "table" | "blockquote" => self.block_break(&mut out, line),
                    _ => {}
                }
            }
            Token::CharacterTokens(text) if self.carry.borrow().hidden.is_none() => {
                if let Some(code) = self.pre.borrow_mut().as_mut() {
                    code.push_str(&text);
                } else {
                    if !text.trim().is_empty() {
                        self.settle_summary(&mut out);
                    }
                    push_text(&mut out, &text);
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

/// One stretch of the converted text and where it came from.
#[derive(Debug, Clone)]
struct Segment {
    /// Start in the converted text.
    converted: usize,
    /// The source bytes it stands for.
    source: Range<usize>,
    /// Copied unchanged, so offsets map one to one; otherwise converted HTML.
    verbatim: bool,
}

/// Maps offsets in the converted text back to the original source.
struct SourceMap(Vec<Segment>);

impl SourceMap {
    /// The segment holding `offset`; `end` picks the earlier segment at a
    /// boundary, so a range ending there stays within what it covered.
    fn segment(&self, offset: usize, end: bool) -> &Segment {
        let ix = if end {
            self.0.partition_point(|s| s.converted < offset)
        } else {
            self.0.partition_point(|s| s.converted <= offset)
        };
        &self.0[ix.saturating_sub(1)]
    }

    fn start(&self, offset: usize) -> usize {
        let segment = self.segment(offset, false);
        if segment.verbatim {
            (segment.source.start + offset - segment.converted).min(segment.source.end)
        } else {
            segment.source.start
        }
    }

    fn end(&self, offset: usize) -> usize {
        let segment = self.segment(offset, true);
        if segment.verbatim {
            (segment.source.start + offset - segment.converted).min(segment.source.end)
        } else {
            segment.source.end
        }
    }

    fn range(&self, range: &Range<usize>) -> Range<usize> {
        let start = self.start(range.start);
        start..self.end(range.end).max(start)
    }
}

/// Whether Markdown text between two HTML events holds a blank line, which
/// ends the paragraph an unclosed `<script>` was hiding.
fn has_blank_line(text: &str) -> bool {
    let mut lines = text.split('\n');
    lines.next();
    let mut lines = lines.peekable();
    while let Some(line) = lines.next() {
        // The last piece runs into the next HTML: not a whole line.
        if lines.peek().is_some() && line.trim().is_empty() {
            return true;
        }
    }
    false
}

/// The Markdown `source`'s HTML converted to Markdown, with the map back to
/// `source`; `None` when it has no HTML.
fn convert(source: &str) -> Option<(String, SourceMap)> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        if matches!(event, Event::Html(_) | Event::InlineHtml(_)) {
            if let Some(last) = ranges.last_mut().filter(|last| last.end == range.start) {
                last.end = range.end;
            } else {
                ranges.push(range);
            }
        }
    }
    if ranges.is_empty() {
        return None;
    }
    let mut result = String::with_capacity(source.len());
    let mut segments = Vec::new();
    let mut carry = Carry::default();
    let mut end = 0;
    for range in ranges {
        // A tag that converts to nothing (`<picture>`, `<source>`) on a line
        // of its own would leave an empty line, splitting the paragraph.
        if result.trim_end_matches([' ', '\t']).ends_with('\n')
            && segments
                .last()
                .is_some_and(|last: &Segment| !last.verbatim && last.converted == result.len())
        {
            if source[end..range.start].starts_with('\n') {
                end += 1;
            } else if source[end..range.start].starts_with("\r\n") {
                end += 2;
            }
        }
        let between = &source[end..range.start];
        // Text between a hidden element's tags belongs to it, as far as
        // the paragraph goes.
        if carry.hidden.is_some() && has_blank_line(between) {
            carry.hidden = None;
        }
        let hidden = carry.hidden.is_some();
        segments.push(Segment {
            converted: result.len(),
            source: end..range.start,
            verbatim: !hidden,
        });
        if !hidden {
            result.push_str(between);
        }
        let input = BufferQueue::default();
        input.push_back(source[range.clone()].into());
        let tokenizer = Tokenizer::new(HtmlSink::new(carry), Default::default());
        let _ = tokenizer.feed(&input);
        tokenizer.end();
        let sink = &tokenizer.sink;
        sink.flush_pre(&mut sink.text.borrow_mut());
        let converted = sink.text.take();
        // Each converted block cites the line its HTML started on.
        let html = &source[range.clone()];
        let line_starts: Vec<usize> = std::iter::once(0)
            .chain(html.match_indices('\n').map(|(ix, _)| ix + 1))
            .collect();
        let base = result.len();
        let mut points = vec![(base, range.start)];
        for (offset, line) in sink.marks.take() {
            let at = base + offset.min(converted.len());
            let line = (line.max(1) as usize - 1).min(line_starts.len() - 1);
            let from = range.start + line_starts[line];
            let &(last_at, last_from) = points.last().expect("starts with the range");
            if at >= last_at && from >= last_from {
                points.push((at, from));
            }
        }
        for (ix, &(at, from)) in points.iter().enumerate() {
            let to = points.get(ix + 1).map_or(range.end, |&(_, next)| next);
            segments.push(Segment {
                converted: at,
                source: from..to,
                verbatim: false,
            });
        }
        result.push_str(&converted);
        // An image renders as its own block, so the line break after it
        // would otherwise open the next line with a space.
        let ends_with_image = sink.image_end.get() == Some(converted.len());
        if ends_with_image && source[range.end..].starts_with(['\r', '\n']) {
            result.push_str("\n\n");
        }
        carry = sink.carry.take();
        end = range.end;
    }
    segments.push(Segment {
        converted: result.len(),
        source: end..source.len(),
        verbatim: true,
    });
    result.push_str(&source[end..]);
    Some((result, SourceMap(segments)))
}

/// Parse Markdown that may contain HTML. Block ranges and task markers point
/// into `source`, so source lines and task toggles stay correct.
pub fn parse(source: &str) -> BlockTree {
    let Some((converted, map)) = convert(source) else {
        return parser::parse_full(source);
    };
    let mut tree = parser::fold_details(parser::parse_full(&converted));
    for top in &mut tree.blocks {
        let top = Arc::make_mut(top);
        top.range = map.range(&top.range);
        top.centered = take_center(&mut top.block);
        visit_runs(&mut top.block, &mut |runs| {
            for run in runs {
                if let Some(task) = run.style.task.as_mut() {
                    task.range = map.range(&task.range);
                }
                apply_image_hint(run);
            }
        });
    }
    tree
}

/// Strip the [`CENTER`] marker that opens a paragraph or heading, reporting
/// whether it was there. Whitespace after it was HTML layout, not text.
/// Markers anywhere else are dropped.
fn take_center(block: &mut Block) -> bool {
    let mut centered = false;
    if let Block::Paragraph { runs } | Block::Heading { runs, .. } = block
        && let Some(first) = runs.first_mut()
        && first.style.image.is_none()
        && let Some(rest) = first.text.strip_prefix(CENTER)
    {
        first.text = rest.trim_start().to_owned();
        if first.text.is_empty() {
            runs.remove(0);
        }
        centered = true;
    }
    visit_runs(block, &mut |runs| {
        for run in runs {
            if run.style.image.is_none() && run.text.contains(CENTER) {
                run.text = run.text.replace(CENTER, "");
            }
        }
    });
    centered
}

/// Move the HTML hints written into an image title onto the image: display
/// size and the dark appearance's source.
fn apply_image_hint(run: &mut InlineRun) {
    let Some(image) = run.style.image.as_mut() else {
        return;
    };
    let Some(hint) = image.title.strip_prefix(IMAGE_HINT) else {
        return;
    };
    let mut parts = hint.splitn(3, ';');
    image.width = parts.next().and_then(|n| n.parse().ok());
    image.height = parts.next().and_then(|n| n.parse().ok());
    image.dark_source = parts.next().filter(|s| !s.is_empty()).map(str::to_owned);
    image.title.clear();
}

fn visit_runs(block: &mut Block, f: &mut dyn FnMut(&mut [InlineRun])) {
    match block {
        Block::Paragraph { runs } | Block::Heading { runs, .. } => f(runs),
        Block::Table { header, rows, .. } => {
            header.iter_mut().for_each(|cell| f(cell));
            rows.iter_mut().flatten().for_each(|cell| f(cell));
        }
        Block::BlockQuote { children } | Block::Callout { children, .. } => {
            children.iter_mut().for_each(|child| visit_runs(child, f))
        }
        Block::Details {
            summary, children, ..
        } => {
            f(summary);
            children.iter_mut().for_each(|child| visit_runs(child, f))
        }
        Block::List { items, .. } => items
            .iter_mut()
            .flatten()
            .for_each(|child| visit_runs(child, f)),
        Block::CodeBlock { .. } | Block::Math { .. } | Block::Rule => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn markdown(source: &str) -> String {
        convert(source).map(|(text, _)| text).unwrap_or_default()
    }

    fn texts(tree: &BlockTree) -> Vec<String> {
        tree.blocks
            .iter()
            .map(|top| match &top.block {
                Block::Paragraph { runs } | Block::Heading { runs, .. } => {
                    runs.iter().map(|run| run.text.as_str()).collect()
                }
                other => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn readme_header_renders_as_markdown() {
        let source = r#"<p align="center">
  <a href="https://www.zuse.sh">
    <img src="./.github/readme/icon.png" width="80" height="80" alt="Zuse logo" />
  </a>
</p>

<h1 align="center">Zuse</h1>

<p align="center">The open-source workspace for running coding agents in parallel.</p>

<p align="center">
  <a href="https://www.zuse.sh/download"><strong>Download</strong></a> ·
  <a href="https://docs.zuse.sh/start">Docs</a>
</p>

## What you get
"#;
        let tree = parse(source);
        let blocks: Vec<&Block> = tree.blocks.iter().map(|top| &top.block).collect();
        let Block::Paragraph { runs } = blocks[0] else {
            panic!("logo paragraph: {blocks:?}");
        };
        let logo = runs[0].style.image.as_ref().expect("logo image");
        assert_eq!(logo.source, "./.github/readme/icon.png");
        assert_eq!((logo.width, logo.height), (Some(80), Some(80)));
        assert_eq!(logo.link.as_deref(), Some("https://www.zuse.sh"));
        assert!(logo.title.is_empty());
        assert!(matches!(blocks[1], Block::Heading { level: 1, .. }));
        assert_eq!(
            texts(&tree)[1..],
            [
                "Zuse",
                "The open-source workspace for running coding agents in parallel.",
                "Download · Docs",
                "What you get",
            ]
        );
        let Block::Paragraph { runs } = blocks[3] else {
            panic!("links paragraph");
        };
        assert!(runs[0].style.bold);
        assert_eq!(
            runs[0].style.link.as_deref(),
            Some("https://www.zuse.sh/download")
        );
        assert_eq!(
            runs.last().unwrap().style.link.as_deref(),
            Some("https://docs.zuse.sh/start")
        );
        // `align="center"` centres the header; Markdown after it doesn't.
        let centered: Vec<bool> = tree.blocks.iter().map(|top| top.centered).collect();
        assert_eq!(centered, [true, true, true, true, false]);
        assert!(texts(&tree).iter().all(|text| !text.contains(CENTER)));
        // Each block cites where it starts in the original file.
        let heading = source.find("<h1").unwrap();
        assert_eq!(tree.blocks[1].range.start, heading);
        let what = source.find("## What").unwrap();
        assert_eq!(tree.blocks[4].range.start, what);
    }

    #[test]
    fn picture_carries_its_dark_source() {
        let tree = parse(
            r#"<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./hero-dark.webp" />
  <img src="./hero-light.webp" width="100%" alt="Hero" />
</picture>"#,
        );
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!("image paragraph");
        };
        let image = runs[0].style.image.as_ref().unwrap();
        assert_eq!(image.source, "./hero-light.webp");
        assert_eq!(image.dark_source.as_deref(), Some("./hero-dark.webp"));
        assert_eq!(image.width, None);
    }

    #[test]
    fn inline_anchor_spans_markdown_text() {
        let tree = parse("Read <a href=\"https://example.com\">the *guide*</a> first.");
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!("paragraph");
        };
        let linked: String = runs
            .iter()
            .filter(|run| run.style.link.is_some())
            .map(|run| run.text.as_str())
            .collect();
        assert_eq!(linked, "the guide");
    }

    #[test]
    fn html_text_stays_literal() {
        assert_eq!(
            markdown("<p>a * b &lt;i&gt;x&lt;/i&gt; [c]</p>"),
            "\n\na \\* b \\<i\\>x\\</i\\> \\[c\\]\n\n"
        );
        assert_eq!(
            texts(&parse("<p>a * b &lt;i&gt; _c_</p>")),
            ["a * b <i> _c_"]
        );
    }

    #[test]
    fn scripts_and_styles_are_dropped() {
        assert_eq!(
            texts(&parse(
                "<div><script>alert(1)</script><style>p{}</style>Hi</div>"
            )),
            ["Hi"]
        );
    }

    #[test]
    fn lists_headings_and_code() {
        let tree = parse("<ul>\n  <li>One</li>\n  <li>Two</li>\n</ul>\n\n<h3>Title</h3>");
        assert!(matches!(&tree.blocks[0].block, Block::List { items, .. } if items.len() == 2));
        assert!(matches!(
            &tree.blocks[1].block,
            Block::Heading { level: 3, .. }
        ));
        let tree = parse("<pre>let x = 1;\n  *y*</pre>");
        assert!(matches!(
            &tree.blocks[0].block,
            Block::CodeBlock { code, .. } if code == "let x = 1;\n  *y*"
        ));
    }

    #[test]
    fn task_markers_point_into_the_source() {
        let source = "<p>Intro</p>\n\n- [ ] todo\n";
        let tree = parse(source);
        let Block::List { items, .. } = &tree.blocks[1].block else {
            panic!("list");
        };
        let Block::Paragraph { runs } = &items[0][0] else {
            panic!("item");
        };
        let task = runs[0].style.task.as_ref().unwrap();
        assert_eq!(&source[task.range.clone()], "[ ]");
    }

    #[test]
    fn only_aligned_paragraphs_and_headings_centre() {
        let tree = parse(
            "<p align=\"center\">  Centred</p>\n\n<p>Left</p>\n\n<h2 align=\"CENTER\">Title</h2>\n\n<div align=\"center\">Section</div>",
        );
        let shape: Vec<(String, bool)> = texts(&tree)
            .into_iter()
            .zip(tree.blocks.iter().map(|top| top.centered))
            .collect();
        assert_eq!(
            shape,
            [
                ("Centred".to_owned(), true),
                ("Left".to_owned(), false),
                ("Title".to_owned(), true),
                ("Section".to_owned(), false),
            ]
        );
    }

    fn first_runs(tree: &BlockTree) -> &[InlineRun] {
        match &tree.blocks[0].block {
            Block::Paragraph { runs } | Block::Heading { runs, .. } => runs,
            other => panic!("not text: {other:?}"),
        }
    }

    #[test]
    fn html_prose_never_starts_a_markdown_block() {
        for text in [
            "# Title", "- item", "+ item", "> quote", "1. one", "12) two", "===",
        ] {
            let tree = parse(&format!("<p>{text}</p>"));
            assert!(
                matches!(&tree.blocks[..], [top] if matches!(top.block, Block::Paragraph { .. })),
                "{text}: {:?}",
                tree.blocks
            );
            assert_eq!(texts(&tree), [text]);
        }
        // Mid-line text keeps its characters unescaped.
        assert_eq!(markdown("<p>a # b - c 1. d</p>"), "\n\na # b - c 1. d\n\n");
    }

    #[test]
    fn destinations_survive_entity_decoding() {
        let tree = parse(
            r#"<a href="https://example.com/?q=&amp;copy;&amp;x=\y"><img src="https://img.example/?a=1&amp;copy=2" alt="A &amp; B" /></a>"#,
        );
        let image = first_runs(&tree)[0].style.image.as_ref().unwrap();
        assert_eq!(
            image.link.as_deref(),
            Some(r"https://example.com/?q=&copy;&x=\y")
        );
        assert_eq!(image.source, "https://img.example/?a=1&copy=2");
        assert_eq!(image.alt, "A & B");
        let tree = parse(
            r#"<picture><source media="(prefers-color-scheme: dark)" srcset="d.png?a&amp;copy" /><img src="l.png" /></picture>"#,
        );
        let image = first_runs(&tree)[0].style.image.as_ref().unwrap();
        assert_eq!(image.dark_source.as_deref(), Some("d.png?a&copy"));
    }

    #[test]
    fn pre_fence_outlasts_backticks_inside() {
        let tree = parse("<pre>\nalpha\n```\nbeta\n````\n</pre>\n\nAfter");
        assert!(matches!(
            &tree.blocks[0].block,
            Block::CodeBlock { code, .. } if code == "alpha\n```\nbeta\n````"
        ));
        assert_eq!(texts(&tree)[1..], ["After"]);
    }

    #[test]
    fn paragraphs_stay_inside_their_list_items() {
        let tree = parse("<ul><li><p>First</p><p>More</p></li><li>Second</li></ul>");
        let [top] = &tree.blocks[..] else {
            panic!("one list: {:?}", tree.blocks);
        };
        let Block::List { items, .. } = &top.block else {
            panic!("list");
        };
        assert_eq!(items.len(), 2);
        let item_texts: Vec<Vec<String>> = items
            .iter()
            .map(|blocks| {
                blocks
                    .iter()
                    .map(|block| match block {
                        Block::Paragraph { runs } => {
                            runs.iter().map(|run| run.text.as_str()).collect()
                        }
                        other => format!("{other:?}"),
                    })
                    .collect()
            })
            .collect();
        assert_eq!(item_texts, [vec!["First", "More"], vec!["Second"]]);
    }

    #[test]
    fn each_block_cites_its_own_line() {
        let source = "<h1>One</h1>\n<h2>Two</h2>\n<p>Three</p>\n\n<ul>\n<li>Four</li>\n</ul>";
        let tree = parse(source);
        let starts: Vec<&str> = tree
            .blocks
            .iter()
            .map(|top| &source[top.range.start..top.range.start + 4])
            .collect();
        assert_eq!(starts, ["<h1>", "<h2>", "<p>T", "<ul>"]);
    }

    #[test]
    fn hidden_elements_stay_hidden_across_markdown_text() {
        let tree = parse("Before <script>alert(1)</script> after");
        let text = texts(&tree).join(" ");
        assert_eq!(
            text.split_whitespace().collect::<Vec<_>>(),
            ["Before", "after"]
        );
        // An unclosed `<style>` hides only to the end of its paragraph.
        let tree = parse("Use <style> here\n\nNext paragraph");
        assert_eq!(texts(&tree).last().unwrap(), "Next paragraph");
    }

    #[test]
    fn picture_dark_source_spans_separate_events() {
        let tree = parse(
            "Logo <picture>\n<source media=\"(prefers-color-scheme: dark)\" srcset=\"dark.png\">\n<img src=\"light.png\" alt=\"Logo\"></picture>",
        );
        let image = first_runs(&tree)
            .iter()
            .find_map(|run| run.style.image.as_ref())
            .expect("image");
        assert_eq!(image.source, "light.png");
        assert_eq!(image.dark_source.as_deref(), Some("dark.png"));
    }

    #[test]
    fn long_single_line_html_converts_in_linear_time() {
        let words = 200_000;
        let source = format!("<p>{}</p>", "x ".repeat(words));
        let started = std::time::Instant::now();
        let (text, _) = convert(&source).unwrap();
        assert_eq!(text.split_whitespace().count(), words);
        // Quadratic scanning took minutes here; linear work is milliseconds.
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn plain_markdown_is_untouched() {
        assert!(convert("# Title\n\nText with `<code>`.").is_none());
    }
}
