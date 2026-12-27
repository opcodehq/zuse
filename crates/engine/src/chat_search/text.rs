//! Words, queries and snippets. The index and the snippet marker share one
//! tokenizer, so what is marked is what matched.
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;
use zuse_protocol::message_search::stands_alone;

/// Longest word kept: hashes and encoded blobs match on their start.
const WORD_MAX: usize = 64;
const QUERY_MAX_CHARS: usize = 200;
const CLAUSES_MAX: usize = 12;
/// Matches looked at when picking the part of a long message to show.
const MATCHES_MAX: usize = 400;
/// Stands in the index between words that are not next to each other in the
/// message, so that no phrase spans them. The index takes this private-use
/// character for a word; a query never holds it.
const GAP: &str = "\u{E000}";
/// In characters, as is the length.
const SNIPPET_BEFORE: usize = 40;
const SNIPPET_LEN: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Word {
    pub at: Range<usize>,
    /// Lowercased, accents dropped.
    pub text: String,
}

/// Combining accents, as decomposed text writes them after their letter.
fn combining(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F)
}

fn fold(c: char, out: &mut String) {
    if combining(c) {
        return;
    }
    for c in c.to_lowercase() {
        out.push(match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
            'ď' => 'd',
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
            'ĺ' | 'ļ' | 'ľ' | 'ł' => 'l',
            'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ŕ' | 'ŗ' | 'ř' => 'r',
            'ś' | 'ŝ' | 'ş' | 'š' => 's',
            'ţ' | 'ť' => 't',
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            c if combining(c) => continue,
            c => c,
        });
    }
}

fn folded(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(WORD_MAX + 4));
    for c in text.chars() {
        if out.len() >= WORD_MAX {
            break;
        }
        fold(c, &mut out);
    }
    out
}

/// Runs of letters and digits. `_`, `.`, `/` and the like separate words, so
/// `src/chat_store.rs` is the phrase `src chat store rs`.
pub(super) fn words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut start = None;
    let push = |at: Range<usize>, out: &mut Vec<Word>| {
        let word = folded(&text[at.clone()]);
        if !word.is_empty() {
            out.push(Word { at, text: word });
        }
    };
    for (ix, c) in text.char_indices() {
        let alone = stands_alone(c);
        let part = !alone && (c.is_alphanumeric() || (start.is_some() && combining(c)));
        if part {
            start.get_or_insert(ix);
            continue;
        }
        if let Some(from) = start.take() {
            push(from..ix, &mut out);
        }
        if alone {
            push(ix..ix + c.len_utf8(), &mut out);
        }
    }
    if let Some(from) = start {
        push(from..text.len(), &mut out);
    }
    out
}

/// The words inside a camel-case identifier: `parseHTTPReply` holds `parse`,
/// `HTTP` and `Reply`. Empty for a plain word.
pub(super) fn inner_words(text: &str, word: &Word) -> Vec<Word> {
    let source = &text[word.at.clone()];
    let chars: Vec<(usize, char)> = source.char_indices().collect();
    let mut cuts = vec![0];
    for ix in 1..chars.len() {
        let (before, here) = (chars[ix - 1].1, chars[ix].1);
        let after = chars.get(ix + 1).map(|(_, c)| *c);
        if here.is_uppercase() && (!before.is_uppercase() || after.is_some_and(char::is_lowercase))
        {
            cuts.push(chars[ix].0);
        }
    }
    if cuts.len() < 2 {
        return Vec::new();
    }
    cuts.push(source.len());
    cuts.windows(2)
        .map(|cut| Word {
            at: word.at.start + cut[0]..word.at.start + cut[1],
            text: folded(&source[cut[0]..cut[1]]),
        })
        .collect()
}

/// A message's words, by the index column they go to.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Columns {
    pub prose: String,
    /// Fenced code blocks.
    pub code: String,
    /// Words found inside identifiers.
    pub inner: String,
}

pub(super) fn columns(text: &str) -> Columns {
    let code = code_blocks(text);
    let mut out = Columns::default();
    // `run` tells apart the stretches of a column that belong together.
    let add = |column: &mut String, last: &mut usize, run: usize, word: &str| {
        if !column.is_empty() {
            column.push(' ');
            if *last != run {
                column.push_str(GAP);
                column.push(' ');
            }
        }
        *last = run;
        column.push_str(word);
    };
    let (mut in_prose, mut in_blocks, mut in_inner) = (0, 0, 0);
    let mut inner_run = 0;
    let mut block = 0;
    for word in words(text) {
        while code.get(block).is_some_and(|b| b.end <= word.at.start) {
            block += 1;
            inner_run += 1;
        }
        let in_code = code.get(block).is_some_and(|b| b.contains(&word.at.start));
        let inner = inner_words(text, &word);
        if inner.is_empty() {
            inner_run += 1;
        }
        for inner in inner {
            add(&mut out.inner, &mut in_inner, inner_run, &inner.text);
        }
        if in_code {
            add(&mut out.code, &mut in_blocks, block, &word.text);
        } else {
            add(&mut out.prose, &mut in_prose, block, &word.text);
        }
    }
    out
}

/// Byte ranges of fenced code blocks, fences included. An unclosed fence
/// runs to the end, as it does while a reply streams.
fn code_blocks(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut open: Option<(usize, &str)> = None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        match open {
            Some((start, fence)) => {
                if trimmed.starts_with(fence) && trimmed.trim_matches(['`', '~']).is_empty() {
                    out.push(start..at + line.len());
                    open = None;
                }
            }
            None => {
                open = ["```", "~~~"]
                    .into_iter()
                    .find(|fence| trimmed.starts_with(fence))
                    .map(|fence| (at, fence));
            }
        }
        at += line.len();
    }
    if let Some((start, _)) = open {
        out.push(start..text.len());
    }
    out
}

/// Words that must appear next to each other, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Clause {
    words: Vec<String>,
    /// The last word is still being typed: it matches as a prefix.
    open: bool,
}

impl Clause {
    /// For SQLite's full-text index. Words are letters and digits only, so
    /// quoting them is enough.
    fn term(&self) -> String {
        let phrase = format!("\"{}\"", self.words.join(" "));
        // Naming the whole word beside its prefix scores it twice, so
        // `test` puts messages that say "test" above "testing".
        if self.open {
            format!("({phrase} OR {phrase} *)")
        } else {
            phrase
        }
    }
}

/// Several clauses read as one phrase.
fn together(clauses: &[Clause]) -> Option<Clause> {
    (clauses.len() > 1).then(|| Clause {
        words: clauses.iter().flat_map(|c| c.words.clone()).collect(),
        open: clauses.last().is_some_and(|c| c.open),
    })
}

/// Messages with every clause.
fn all(clauses: &[Clause]) -> String {
    let terms: Vec<_> = clauses.iter().map(Clause::term).collect();
    terms.join(" AND ")
}

/// The same messages, those with the clauses side by side first.
fn all_ranked(clauses: &[Clause]) -> String {
    match together(clauses) {
        Some(together) => format!("({}) OR {}", all(clauses), together.term()),
        None => all(clauses),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Query {
    clauses: Vec<Clause>,
    /// A last word of one or two letters after other words, with the ones it
    /// is written together with (`src/st`). Looking up everything that starts
    /// with it would read much of the index, for a word that is mostly still
    /// being typed. It ranks, and does not have to be there.
    short: Option<Clause>,
}

impl Query {
    /// `None` when nothing in it can be searched for.
    pub fn parse(text: &str) -> Option<Self> {
        let end = text
            .char_indices()
            .nth(QUERY_MAX_CHARS)
            .map_or(text.len(), |(ix, _)| ix);
        let text = text[..end].replace(['“', '”', '„'], "\"");
        let mut clauses = Vec::new();
        // Odd pieces are inside quotes; a quote not closed yet is still typed.
        let pieces: Vec<&str> = text.split('"').collect();
        for (ix, piece) in pieces.iter().enumerate() {
            let last = ix + 1 == pieces.len();
            if ix % 2 == 1 {
                clauses.push((*piece, last));
            } else {
                clauses.extend(piece.split_whitespace().map(|word| (word, false)));
                if last && !piece.trim().is_empty() {
                    clauses.last_mut()?.1 = true;
                }
            }
        }
        let mut clauses: Vec<Clause> = clauses
            .into_iter()
            .map(|(text, open)| Clause {
                words: words(text).into_iter().map(|word| word.text).collect(),
                open,
            })
            .filter(|clause| !clause.words.is_empty())
            .take(CLAUSES_MAX)
            .collect();
        let several = clauses.len() > 1;
        let last = clauses.last_mut()?;
        let typed = last.words.last()?;
        let mut short = None;
        if last.open
            && (several || last.words.len() > 1)
            && typed.chars().count() < 3
            && !typed.chars().all(stands_alone)
        {
            short = Some(last.clone());
            last.words.pop();
            last.open = false;
            if last.words.is_empty() {
                clauses.pop();
            }
        }
        Some(Self { clauses, short })
    }

    /// What to ask the index, in this order until something is found.
    pub fn expressions(&self) -> Vec<String> {
        let Some(short) = &self.short else {
            return vec![all_ranked(&self.clauses)];
        };
        let whole = Clause {
            open: false,
            ..short.clone()
        };
        let mut with = self.clauses.clone();
        if short.words.len() > 1 {
            // `retry.rs` is mostly complete. Only when nobody wrote it is it
            // the start of something longer.
            with.pop();
            with.push(whole);
            return vec![all_ranked(&with), all_ranked(&self.clauses)];
        }
        let without = all(&with);
        with.push(whole);
        vec![format!("({without}) OR {}", all_ranked(&with))]
    }
}

impl Clause {
    fn matches(&self, text: &str, words: &[Word]) -> Vec<Range<usize>> {
        let last = self.words.len() - 1;
        words
            .windows(self.words.len())
            .filter_map(|run| {
                let whole = run[..last]
                    .iter()
                    .zip(&self.words)
                    .all(|(word, wanted)| &word.text == wanted);
                let (word, wanted) = (&run[last], &self.words[last]);
                // Words inside identifiers may have others between them.
                let apart = |pair: &[Word]| {
                    text[pair[0].at.end..pair[1].at.start].contains(char::is_alphanumeric)
                };
                if !whole || !word.text.starts_with(wanted.as_str()) || run.windows(2).any(apart) {
                    None
                } else if word.text.len() == wanted.len() {
                    Some(run[0].at.start..word.at.end)
                } else {
                    self.open
                        .then(|| run[0].at.start..typed_end(text, word, wanted.len()))
                }
            })
            .take(MATCHES_MAX)
            .collect()
    }
}

/// Where the first `typed` folded bytes of `word` end in the original text.
fn typed_end(text: &str, word: &Word, typed: usize) -> usize {
    let mut folded = String::new();
    let mut end = word.at.start;
    for c in text[word.at.clone()].chars() {
        // An accent written after its letter belongs to it.
        if folded.len() >= typed && !combining(c) {
            break;
        }
        fold(c, &mut folded);
        end += c.len_utf8();
    }
    end
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Snippet {
    pub text: String,
    pub ranges: Vec<(u32, u32)>,
    pub find: String,
}

/// A message as its reader sees it, on one line.
#[derive(Default)]
struct Shown {
    /// Each character, and where in the message it comes from.
    chars: Vec<(char, usize)>,
    /// Where prose turns into code or back: a line that runs from one into the
    /// other reads as noise.
    parts: Vec<(usize, usize)>,
    /// Links and images: where they are in the message, and their labels.
    links: Vec<(Range<usize>, String)>,
}

impl Shown {
    /// The formatting the transcripts know. Raw HTML is text to them, too.
    fn new(text: &str) -> Self {
        let options = Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_GFM;
        let mut out = Self::default();
        let mut label = 0;
        for (event, at) in Parser::new_ext(text, options).into_offset_iter() {
            match event {
                Event::Start(Tag::Link { .. } | Tag::Image { .. }) => label = out.chars.len(),
                Event::End(TagEnd::Link | TagEnd::Image) => {
                    let label = out.text(&(label..out.chars.len()));
                    out.links.push((at, label));
                }
                Event::Start(Tag::CodeBlock(_)) | Event::End(TagEnd::CodeBlock) => {
                    out.space();
                    let from = if matches!(event, Event::End(_)) {
                        at.end
                    } else {
                        at.start
                    };
                    out.parts.push((out.chars.len(), from));
                }
                Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough)
                | Event::End(_)
                | Event::TaskListMarker(_) => {}
                Event::Start(_) | Event::SoftBreak | Event::HardBreak | Event::Rule => out.space(),
                Event::Text(shown)
                | Event::Code(shown)
                | Event::Html(shown)
                | Event::InlineHtml(shown)
                | Event::InlineMath(shown)
                | Event::DisplayMath(shown)
                | Event::FootnoteReference(shown) => {
                    let source = &text[at.clone()];
                    // An entity like `&amp;` is all at its start.
                    let offset = source.find(&*shown);
                    for (ix, c) in shown.char_indices() {
                        let from = offset.map_or(at.start, |offset| at.start + offset + ix);
                        if c.is_whitespace() || c.is_control() {
                            out.space();
                        } else {
                            out.chars.push((c, from));
                        }
                    }
                }
            }
        }
        out
    }

    /// One space, whatever separates two words in the message.
    fn space(&mut self) {
        if let Some((c, from)) = self.chars.last()
            && *c != ' '
        {
            self.chars.push((' ', from + c.len_utf8()));
        }
    }

    /// Where a stretch of the message is shown. Empty when it is not.
    fn place(&self, at: &Range<usize>) -> Range<usize> {
        let start = self.chars.partition_point(|(_, from)| *from < at.start);
        let end = self.chars.partition_point(|(_, from)| *from < at.end);
        start..end.max(start)
    }

    fn text(&self, at: &Range<usize>) -> String {
        self.chars[at.clone()].iter().map(|(c, _)| c).collect()
    }

    /// Show the address or name around `at`, which formatting hides: the match
    /// is only there.
    fn unhide(&mut self, text: &str, at: &Range<usize>) {
        let ix = self.place(at).start;
        let before = match ix.checked_sub(1).map(|ix| self.chars[ix]) {
            Some((c, from)) => char_floor(text, from + c.len_utf8()).min(at.start),
            None => 0,
        };
        let after = self.chars.get(ix).map_or(text.len(), |(_, from)| *from);
        let edge = |c: char| c.is_whitespace() || "()<>[]\"`|".contains(c);
        let lead = text[before..at.start].rsplit(edge).next().unwrap_or("");
        let rest = text[at.end..after.max(at.end)].split(edge).next();
        let (start, end) = (at.start - lead.len(), at.end + rest.unwrap_or("").len());
        let mut hidden: Vec<_> = text[start..end]
            .char_indices()
            .map(|(ix, c)| (if c.is_whitespace() { ' ' } else { c }, start + ix))
            .collect();
        let is_part = |part: &(usize, usize)| part.0 == ix && part.1 <= start;
        if ix > 0 && self.chars[ix - 1].0 != ' ' {
            hidden.insert(0, (' ', start));
        }
        if self.chars.get(ix).is_some_and(|(c, _)| c.is_alphanumeric()) {
            hidden.push((' ', end));
        }
        let first = self.parts.iter().position(is_part);
        for (part, (from, _)) in self.parts.iter_mut().enumerate() {
            if *from > ix || (*from == ix && first != Some(part)) {
                *from += hidden.len();
            }
        }
        self.chars.splice(ix..ix, hidden);
    }

    /// Up to [`SNIPPET_BEFORE`] characters before `start`, not cutting a word.
    fn word_before(&self, start: usize) -> usize {
        let from = start.saturating_sub(SNIPPET_BEFORE);
        let mut before = self.chars[from..start].iter();
        match before.position(|(c, _)| *c == ' ') {
            Some(space) if from > 0 => from + space + 1,
            _ => from,
        }
    }

    /// The code block or the stretch of prose that `ix` is in.
    fn part(&self, ix: usize) -> Range<usize> {
        let starts = self.parts.iter().map(|(start, _)| *start);
        let start = starts.clone().filter(|start| *start <= ix).max();
        let end = starts.filter(|start| *start > ix).min();
        start.unwrap_or(0)..end.unwrap_or(self.chars.len())
    }
}

/// One line around the best match: the words side by side when they are,
/// else the stretch holding the most of them.
pub(super) fn snippet(text: &str, query: &Query) -> Snippet {
    let words = words(text);
    let mut inner: Option<Vec<Word>> = None;
    let mut find = |clause: &Clause| {
        let found = clause.matches(text, &words);
        if !found.is_empty() {
            return found;
        }
        let inner =
            inner.get_or_insert_with(|| words.iter().flat_map(|w| inner_words(text, w)).collect());
        clause.matches(text, inner)
    };
    let mut clauses = query.clauses.clone();
    match &query.short {
        Some(short) if short.words.len() > 1 => {
            if !find(short).is_empty() {
                clauses.pop();
                clauses.push(short.clone());
            }
        }
        // The first letter of every other word would be marked.
        Some(short) => clauses.push(Clause {
            open: false,
            ..short.clone()
        }),
        None => {}
    }

    let mut shown = Shown::new(text);
    let found: Vec<Vec<Range<usize>>> = clauses.iter().map(&mut find).collect();
    let mut hidden = Vec::new();
    for found in &found {
        // Words that are only in an address, say. One place is enough.
        if let Some(first) = found.first()
            && found.iter().all(|at| shown.place(at).is_empty())
        {
            shown.unhide(text, first);
            hidden.push(first);
        }
    }
    let mut matches: Vec<(usize, Range<usize>)> = found
        .iter()
        .enumerate()
        .flat_map(|(clause, found)| found.iter().map(move |at| (clause, at)))
        .map(|(clause, at)| (clause, shown.place(at)))
        .filter(|(_, at)| !at.is_empty())
        .collect();
    matches.sort_by_key(|(_, at)| (at.start, at.end));
    let side_by_side = together(&clauses)
        .into_iter()
        .flat_map(|clause| find(&clause))
        .map(|at| shown.place(&at))
        .find(|at| !at.is_empty());
    let start = match &side_by_side {
        Some(at) => at.start,
        None => densest(&matches),
    };

    let part = shown.part(start);
    let from = shown.word_before(start).max(part.start);
    let mut to = (from + SNIPPET_LEN).min(part.end);
    let more = to < shown.chars.len();
    let whole_part = to == part.end;
    while to > from && shown.chars[to - 1].0 == ' ' {
        to -= 1;
    }
    let marks: Vec<Range<usize>> = matches
        .into_iter()
        .map(|(_, at)| at)
        .filter(|at| at.start < to && at.end > from)
        .collect();
    let source = |at: &Range<usize>| shown.chars[at.start].1;
    let (in_address, in_chat): (Vec<_>, Vec<_>) = side_by_side
        .iter()
        .chain(&marks)
        .partition(|at| hidden.iter().any(|hidden| hidden.contains(&source(at))));
    let find = in_chat
        .iter()
        .map(|at| shown.text(at))
        // Formatting or a line end between two words separates them in the chat.
        .filter(|found| text.contains(found.as_str()))
        .max_by_key(String::len)
        .or_else(|| {
            let phrase = shown.text(in_chat.first()?);
            Some(phrase.split(' ').next()?.to_owned())
        })
        // The chat shows a link's label where its address matched.
        .or_else(|| {
            let at = source(in_address.first()?);
            let (_, label) = shown.links.iter().find(|(link, _)| link.contains(&at))?;
            Some(label.clone())
        })
        .unwrap_or_default();

    let mut line = String::new();
    if from > 0 {
        line.push('…');
    }
    let mut ranges = Vec::new();
    let mut open = None;
    for (ix, (c, _)) in shown.chars[..to].iter().enumerate().skip(from) {
        if marks.iter().any(|mark| mark.contains(&ix)) {
            open.get_or_insert(line.len() as u32);
        } else if let Some(start) = open.take() {
            ranges.push((start, line.len() as u32));
        }
        line.push(*c);
    }
    if let Some(start) = open {
        ranges.push((start, line.len() as u32));
    }
    // Prose that ended its sentence before a code block needs no more dots.
    if more && !(whole_part && line.ends_with(['.', '!', '?'])) {
        line.push('…');
    }
    Snippet {
        text: line,
        ranges,
        find,
    }
}

/// Start of the match that opens the stretch with the most clauses in it.
fn densest(matches: &[(usize, Range<usize>)]) -> usize {
    // A match longer than the stretch holds nothing else, itself included.
    let mut best = (0, matches.first().map_or(0, |(_, at)| at.start));
    for (ix, (_, first)) in matches.iter().enumerate() {
        let mut seen: Vec<usize> = Vec::new();
        for (clause, at) in &matches[ix..] {
            if at.end > first.start + SNIPPET_LEN - SNIPPET_BEFORE {
                break;
            }
            if !seen.contains(clause) {
                seen.push(*clause);
            }
        }
        if seen.len() > best.0 {
            best = (seen.len(), first.start);
        }
    }
    best.1
}

fn char_floor(text: &str, mut ix: usize) -> usize {
    ix = ix.min(text.len());
    while !text.is_char_boundary(ix) {
        ix -= 1;
    }
    ix
}
