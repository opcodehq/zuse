//! Source-aware Markdown editing helpers. The draft is always plain Markdown.
use pulldown_cmark::{Event, Options, Parser, Tag};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Bold,
    Italic,
    Code,
    Strikethrough,
}

pub fn faces(text: &str) -> Vec<(Range<usize>, Face)> {
    if text.is_empty()
        || text.len() > 128 * 1024
        || (!text.starts_with("    ")
            && !text
                .bytes()
                .any(|b| matches!(b, b'*' | b'_' | b'`' | b'~' | b'#' | b'\n' | b'\t')))
    {
        return Vec::new();
    }
    Parser::new_ext(
        text,
        Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH,
    )
    .into_offset_iter()
    .filter_map(|(event, range)| {
        let face = match event {
            Event::Start(Tag::Strong | Tag::Heading { .. }) => Face::Bold,
            Event::Start(Tag::Strikethrough) => Face::Strikethrough,
            Event::Start(Tag::Emphasis) => Face::Italic,
            Event::Start(Tag::CodeBlock(_)) | Event::Code(_) => Face::Code,
            _ => return None,
        };
        Some((range, face))
    })
    .collect()
}

/// Highlight fenced code with its own grammar. Running the Markdown grammar
/// over the whole draft colors fence bodies as strings, including identifiers.
/// Keep prose and fence markers neutral, and retain exact source byte offsets.
pub fn syntax_spans(text: &str) -> Vec<zuse_syntax::HighlightSpan> {
    if text.len() > 128 * 1024 || (!text.contains("```") && !text.contains("~~~")) {
        return Vec::new();
    }
    let mut language = None;
    let mut body = String::new();
    let mut segments = Vec::new();
    let mut result = Vec::new();
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(pulldown_cmark::CodeBlockKind::Fenced(info))) => {
                language = info.split_whitespace().next().map(str::to_owned);
                body.clear();
                segments.clear();
            }
            Event::Text(_) if language.is_some() => {
                // Nested fences emit separate text events with quote/list
                // prefixes removed. Keep their exact source mapping, but parse
                // the complete body so multiline strings/comments retain state.
                let start = body.len();
                body.push_str(&text[range.clone()]);
                segments.push((start..body.len(), range));
            }
            Event::End(pulldown_cmark::TagEnd::CodeBlock) => {
                if let Some(language) = language.take() {
                    highlight_code_body(&body, &language, &segments, &mut result);
                }
                if result.len() >= 16_000 {
                    break;
                }
            }
            _ => {}
        }
    }
    result
}

fn highlight_code_body(
    source: &str,
    language: &str,
    segments: &[(Range<usize>, Range<usize>)],
    result: &mut Vec<zuse_syntax::HighlightSpan>,
) {
    let Ok(document) = zuse_syntax::highlight_with_limits(
        zuse_syntax::HighlightRequest {
            source,
            path: None,
            fence_tag: Some(language),
        },
        zuse_syntax::HighlightLimits {
            max_source_bytes: 128 * 1024,
            max_spans: 16_000 - result.len(),
        },
        None,
    ) else {
        return;
    };
    let mut offset = 0;
    for (line, spans) in source.split('\n').zip(document.lines) {
        for span in spans {
            let start = offset + span.range.start;
            let end = offset + span.range.end;
            let first = segments.partition_point(|(body, _)| body.end <= start);
            for (body, raw) in segments[first..]
                .iter()
                .take_while(|(body, _)| body.start < end)
            {
                if result.len() >= 16_000 {
                    return;
                }
                result.push(zuse_syntax::HighlightSpan {
                    range: raw.start + start.max(body.start) - body.start
                        ..raw.start + end.min(body.end) - body.start,
                    kind: span.kind,
                });
            }
        }
        offset += line.len() + 1;
    }
}

pub fn in_code(text: &str, cursor: usize) -> bool {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return false;
    }
    if text.is_empty()
        || (!text.starts_with("    ")
            && !text
                .bytes()
                .any(|b| matches!(b, b'`' | b'~' | b'\n' | b'\t')))
    {
        return false;
    }
    let mut parsed_code = Vec::new();
    let mut inline_start = None;
    let mut quote_depth = 0;
    for (event, range) in Parser::new_ext(
        text,
        Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH,
    )
    .into_offset_iter()
    {
        match event {
            Event::Start(Tag::BlockQuote(_)) => quote_depth += 1,
            Event::End(pulldown_cmark::TagEnd::BlockQuote(_)) => quote_depth -= 1,
            Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::Item)
                if range.start <= cursor && cursor <= range.end =>
            {
                inline_start = Some(range.start);
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                if range.start <= cursor && cursor < range.end {
                    return true;
                }
                if range.end == cursor {
                    match kind {
                        pulldown_cmark::CodeBlockKind::Indented => return true,
                        pulldown_cmark::CodeBlockKind::Fenced(_) => {
                            let source = &text[range.clone()];
                            let mut lines = source.lines();
                            let opening = lines.next().unwrap_or_default().trim_start();
                            let delimiter = opening.chars().next().unwrap_or('`');
                            let count = opening.chars().take_while(|c| *c == delimiter).count();
                            let closed = lines.last().is_some_and(|line| {
                                // Offset ranges retain container prefixes on
                                // subsequent lines. Remove only quote markers
                                // belonging to the parsed enclosing containers.
                                let mut line = line.trim();
                                for _ in 0..quote_depth {
                                    if let Some(rest) = line.strip_prefix('>') {
                                        line = rest.trim_start();
                                    }
                                }
                                line.len() >= count && line.chars().all(|c| c == delimiter)
                            });
                            if !closed {
                                return true;
                            }
                        }
                    }
                }
                parsed_code.push(range);
            }
            Event::Text(_) if range.end == cursor => {
                // A fence-looking final line can still be literal code (for
                // example with four spaces of extra indentation). The parser's
                // body event is authoritative over the closing-line heuristic.
                if parsed_code
                    .last()
                    .is_some_and(|code: &Range<usize>| code.contains(&range.start))
                {
                    return true;
                }
            }
            Event::Code(_) => {
                if range.start <= cursor && cursor < range.end {
                    return true;
                }
                parsed_code.push(range);
            }
            _ => {}
        }
    }
    // Pulldown intentionally leaves unfinished inline spans as prose. Match
    // delimiter RUNS, skipping valid parsed spans (which can contain backticks
    // of another length), rather than counting individual backticks.
    let before = &text[..cursor];
    // Inline code cannot cross a paragraph/heading boundary. Whitespace-only
    // blank lines also terminate unfinished spans, including in CRLF drafts.
    let mut at = inline_start.unwrap_or_else(|| {
        let mut offset = 0;
        let mut start = 0;
        for line in before.split_inclusive('\n') {
            offset += line.len();
            if line.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
                start = offset;
            }
        }
        start
    });
    let bytes = before.as_bytes();
    let mut delimiter = None;
    let mut code_index = 0;
    while at < bytes.len() {
        while parsed_code
            .get(code_index)
            .is_some_and(|range| range.end <= at)
        {
            code_index += 1;
        }
        if let Some(range) = parsed_code
            .get(code_index)
            .filter(|range| range.contains(&at))
        {
            at = range.end;
        } else if bytes[at] == b'\\' && delimiter.is_none() {
            at += 2;
        } else if bytes[at] == b'`' {
            let count = bytes[at..].iter().take_while(|b| **b == b'`').count();
            if delimiter == Some(count) {
                delimiter = None;
            } else if delimiter.is_none() {
                delimiter = Some(count);
            }
            at += count;
        } else {
            at += 1;
        }
    }
    delimiter.is_some()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListPrefix {
    /// Start of list indentation, after any literal quote-container prefix.
    pub indent_start: usize,
    /// Absolute byte offset of the list marker within the source line.
    pub indent: usize,
    pub end: usize,
    pub next: String,
    pub bullet: Option<usize>,
}

fn is_thematic_break(line: &str) -> bool {
    let marks: Vec<_> = line
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\r'))
        .collect();
    marks.len() >= 3 && matches!(marks[0], '-' | '*' | '_') && marks.iter().all(|c| *c == marks[0])
}

/// Preserve each quote marker and its optional separator exactly as authored.
/// Four leading spaces belong to indented code, not another quote container.
fn quote_prefix_end(line: &str) -> usize {
    let mut end = 0;
    loop {
        let rest = &line[end..];
        let spaces = rest.bytes().take_while(|byte| *byte == b' ').count();
        if spaces > 3 || rest.as_bytes().get(spaces) != Some(&b'>') {
            break;
        }
        end += spaces + 1;
        if matches!(line.as_bytes().get(end), Some(b' ' | b'\t')) {
            end += 1;
        }
    }
    end
}

pub fn list_prefix(line: &str) -> Option<ListPrefix> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let indent_start = quote_prefix_end(line);
    let content = &line[indent_start..];
    if is_thematic_break(content) {
        return None;
    }
    let indent = line.len() - content.trim_start_matches([' ', '\t']).len();
    let rest = &line[indent..];
    let (marker_end, next_marker, bullet) = if rest.starts_with(['-', '*', '+']) {
        (1, rest[..1].to_string(), Some(indent))
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let delimiter = rest.get(digits..digits + 1)?;
        if delimiter != "." && delimiter != ")" {
            return None;
        }
        let number: u32 = rest[..digits].parse().ok()?;
        (digits + 1, format!("{}{delimiter}", number + 1), None)
    };
    let after_marker = &rest[marker_end..];
    if !after_marker.is_empty() && !after_marker.starts_with([' ', '\t']) {
        return None;
    }
    let padding = after_marker.len() - after_marker.trim_start_matches([' ', '\t']).len();
    let marker_len = marker_end + padding;
    let task_source = &rest[marker_len..];
    let task = ["[ ]", "[x]", "[X]"]
        .iter()
        .any(|marker| task_source.starts_with(marker))
        && task_source
            .get(3..)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with([' ', '\t']));
    let task_padding = if task {
        let tail = &task_source[3..];
        tail.len() - tail.trim_start_matches([' ', '\t']).len()
    } else {
        0
    };
    let separator = if padding == 0 {
        " "
    } else {
        &rest[marker_end..marker_len]
    };
    Some(ListPrefix {
        indent_start,
        indent,
        end: indent + marker_len + if task { 3 + task_padding } else { 0 },
        next: format!(
            "{}{next_marker}{separator}{}",
            &line[..indent],
            if task { "[ ] " } else { "" }
        ),
        bullet,
    })
}

pub fn newline_edit(text: &str, cursor: usize) -> Option<(Range<usize>, String)> {
    if cursor > text.len() || !text.is_char_boundary(cursor) || in_code(text, cursor) {
        return None;
    }
    let start = text[..cursor].rfind('\n').map_or(0, |i| i + 1);
    let end = text[cursor..].find('\n').map_or(text.len(), |i| cursor + i);
    let raw_line = &text[start..end];
    let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
    let line_end = start + line.len();
    let prefix = list_prefix(line)?;
    if Parser::new(text).into_offset_iter().any(|(event, range)| {
        matches!(event, Event::Start(Tag::Heading { .. }))
            && range.contains(&(start + prefix.indent))
    }) {
        return None;
    }
    if cursor < start + prefix.end {
        return None;
    }
    if line[prefix.end..].trim().is_empty() {
        // Leaving an empty nested item outdents one level first.
        let retained =
            prefix.indent_start + (prefix.indent - prefix.indent_start).saturating_sub(2);
        return Some((start..line_end, line[..retained].to_string()));
    }
    let newline = if raw_line.ends_with('\r') {
        "\r\n"
    } else {
        "\n"
    };
    Some((cursor..cursor, format!("{newline}{}", prefix.next)))
}

/// The parser has already established that this is a heading. Only ATX
/// markers collapse: setext underlines retain their source line and geometry.
fn decorate_atx_heading(source: &str, offset: usize, edits: &mut Vec<(Range<usize>, String)>) {
    let line = source
        .split('\n')
        .next()
        .unwrap_or_default()
        .trim_end_matches('\r');
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let hashes = line[indent..]
        .bytes()
        .take_while(|byte| *byte == b'#')
        .count();
    if !(1..=6).contains(&hashes) {
        return;
    }
    let after_marker = indent + hashes;
    if after_marker < line.len() && !line[after_marker..].starts_with([' ', '\t']) {
        return;
    }
    let content_start = line.len() - line[after_marker..].trim_start_matches([' ', '\t']).len();
    edits.push((offset + indent..offset + content_start, String::new()));
    let trimmed = line.trim_end_matches([' ', '\t']);
    let closing = trimmed
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'#')
        .count();
    let closing_start = trimmed.len() - closing;
    if closing > 0
        && closing_start > 0
        && matches!(line.as_bytes()[closing_start - 1], b' ' | b'\t')
    {
        let whitespace_start = line[..closing_start].trim_end_matches([' ', '\t']).len();
        let start = whitespace_start.max(content_start);
        if start < line.len() {
            edits.push((offset + start..offset + line.len(), String::new()));
        }
    }
}

/// Hidden delimiters outside the active logical line, and typographic bullets.
/// Each replacement retains a source range for caret/IME mapping.
pub fn decorations(text: &str, active: Range<usize>) -> Vec<(Range<usize>, String)> {
    if text.is_empty()
        || text.len() > 128 * 1024
        || !text.bytes().any(|b| {
            matches!(
                b,
                b'*' | b'_' | b'`' | b'~' | b'#' | b'-' | b'+' | b'[' | b'\n'
            )
        })
    {
        return Vec::new();
    }
    let mut edits = Vec::new();
    let mut tasks = Vec::new();
    let mut heading_ranges = Vec::new();
    let code_ranges: Vec<_> = faces(text)
        .into_iter()
        .filter_map(|(range, face)| (face == Face::Code).then_some(range))
        .collect();
    for (event, range) in Parser::new_ext(
        text,
        Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH,
    )
    .into_offset_iter()
    {
        if matches!(event, Event::Start(Tag::Heading { .. })) {
            heading_ranges.push(range.clone());
        }
        if range.start <= active.end && range.end > active.start {
            continue;
        }
        if let Event::TaskListMarker(checked) = event {
            tasks.push((range.clone(), checked));
        }
        let source = &text[range.clone()];
        if matches!(event, Event::Start(Tag::Heading { .. })) {
            decorate_atx_heading(source, range.start, &mut edits);
        }
        let n = match event {
            Event::Start(Tag::Strong) => 2,
            Event::Start(Tag::Emphasis) => 1,
            Event::Start(Tag::Strikethrough) => source.bytes().take_while(|b| *b == b'~').count(),
            Event::Code(_) => source.bytes().take_while(|b| *b == b'`').count(),
            _ => continue,
        };
        if n > 0 && range.len() > 2 * n {
            edits.push((range.start..range.start + n, String::new()));
            edits.push((range.end - n..range.end, String::new()));
        }
    }
    let mut at = 0;
    for line in text.split('\n') {
        if !is_thematic_break(line) {
            if let Some(prefix) = list_prefix(line) {
                let marker = at + prefix.indent;
                let code_index = code_ranges.partition_point(|range| range.end <= marker);
                // A single '-' can be a setext underline, not a list item.
                // Preserve parsed heading source regardless of active line.
                let heading_index = heading_ranges.partition_point(|range| range.end <= marker);
                let in_heading = heading_ranges
                    .get(heading_index)
                    .is_some_and(|range| range.contains(&marker));
                if !in_heading
                    && !code_ranges
                        .get(code_index)
                        .is_some_and(|range| range.contains(&marker))
                {
                    let task_index = tasks.partition_point(|(range, _)| range.start < marker);
                    let task = tasks
                        .get(task_index)
                        .filter(|(range, _)| range.end <= at + prefix.end);
                    if let Some((range, checked)) = task {
                        edits.push((
                            prefix.bullet.map_or(range.start, |bullet| at + bullet)..range.end,
                            if *checked { "☑" } else { "☐" }.into(),
                        ));
                    } else if let Some(bullet) = prefix.bullet {
                        // Bullets retain a one-character source mapping, so they
                        // stay editable without flashing back to raw markers
                        // whenever the caret enters their line.
                        edits.push((at + bullet..at + bullet + 1, "•".into()));
                    }
                }
            }
        }
        at += line.len() + 1;
    }
    edits.sort_by_key(|(r, _)| r.start);
    edits
}
