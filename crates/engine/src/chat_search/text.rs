//! Words, queries and snippets. The index and the snippet marker share one
//! tokenizer, so what is marked is what matched.
use std::ops::Range;

/// Longest word kept: hashes and encoded blobs match on their start.
const WORD_MAX: usize = 64;
const QUERY_MAX_CHARS: usize = 200;
const CLAUSES_MAX: usize = 12;
/// Matches looked at when picking the part of a long message to show.
const MATCHES_MAX: usize = 400;
const SNIPPET_BEFORE: usize = 40;
const SNIPPET_LEN: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Word {
    pub at: Range<usize>,
    /// Lowercased, accents dropped.
    pub text: String,
}

/// Scripts written without spaces between words: each character is a word,
/// so any run of them is found as a phrase.
fn stands_alone(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF
        | 0xF900..=0xFAFF | 0x20000..=0x323AF)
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
    let add = |column: &mut String, word: &str| {
        if !column.is_empty() {
            column.push(' ');
        }
        column.push_str(word);
    };
    let mut block = code.iter().peekable();
    for word in words(text) {
        while block.next_if(|block| block.end <= word.at.start).is_some() {}
        let in_code = block.peek().is_some_and(|b| b.contains(&word.at.start));
        for inner in inner_words(text, &word) {
            add(&mut out.inner, &inner.text);
        }
        add(
            if in_code {
                &mut out.code
            } else {
                &mut out.prose
            },
            &word.text,
        );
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Query {
    clauses: Vec<Clause>,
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
        let clauses: Vec<Clause> = clauses
            .into_iter()
            .map(|(text, open)| Clause {
                words: words(text).into_iter().map(|word| word.text).collect(),
                open,
            })
            .filter(|clause| !clause.words.is_empty())
            .take(CLAUSES_MAX)
            .collect();
        (!clauses.is_empty()).then_some(Self { clauses })
    }

    /// The query for SQLite's full-text index. Words are letters and digits
    /// only, so quoting them is enough.
    pub fn expression(&self) -> String {
        let term = |clause: &Clause| {
            let phrase = format!("\"{}\"", clause.words.join(" "));
            // Naming the whole word beside its prefix scores it twice, so
            // `test` puts messages that say "test" above "testing".
            if clause.open {
                format!("({phrase} OR {phrase} *)")
            } else {
                phrase
            }
        };
        let all = self
            .clauses
            .iter()
            .map(term)
            .collect::<Vec<_>>()
            .join(" AND ");
        match self.together() {
            // Matches the same messages, and ranks side-by-side words first.
            Some(together) => format!("({all}) OR {}", term(&together)),
            None => all,
        }
    }

    /// Several clauses read as one phrase.
    fn together(&self) -> Option<Clause> {
        (self.clauses.len() > 1).then(|| Clause {
            words: self.clauses.iter().flat_map(|c| c.words.clone()).collect(),
            open: self.clauses.last().is_some_and(|c| c.open),
        })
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
                if !whole || !word.text.starts_with(wanted.as_str()) {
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
    let mut matches: Vec<(usize, Range<usize>)> = query
        .clauses
        .iter()
        .enumerate()
        .flat_map(|(ix, clause)| find(clause).into_iter().map(move |at| (ix, at)))
        .collect();
    matches.sort_by_key(|(_, at)| (at.start, at.end));
    let together = query.together().and_then(|c| find(&c).into_iter().next());
    let start = match &together {
        Some(at) => at.start,
        None => densest(&matches),
    };

    let block = block_around(text, start);
    let from = boundary_before(text, start).max(block.start);
    let to = char_floor(text, from + SNIPPET_LEN).min(block.end);
    let shown: Vec<Range<usize>> = matches
        .into_iter()
        .map(|(_, at)| at)
        .filter(|at| at.start < to && at.end > from)
        .collect();
    let find = together
        .iter()
        .chain(&shown)
        .map(|at| &text[at.clone()])
        // Markup between two words is not in the text the reader sees.
        .filter(|found| !found.contains(['\n', '*', '`', '[', ']']))
        .max_by_key(|found| found.len())
        .or_else(|| {
            let phrase = shown.first()?;
            let word = words.iter().find(|word| phrase.contains(&word.at.start))?;
            Some(&text[word.at.clone()])
        })
        .unwrap_or_default()
        .to_owned();
    let (text, ranges) = one_line(text, from..to, &shown);
    Snippet { text, ranges, find }
}

/// Start of the match that opens the stretch with the most clauses in it.
fn densest(matches: &[(usize, Range<usize>)]) -> usize {
    let mut best = (0, 0);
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

/// The code block holding `at`, or the prose between two of them: a line of
/// prose that runs into code reads as noise.
fn block_around(text: &str, at: usize) -> Range<usize> {
    let mut start = 0;
    for code in code_blocks(text) {
        if at < code.start {
            return start..code.start;
        }
        if at < code.end {
            return code;
        }
        start = code.end;
    }
    start..text.len()
}

fn char_floor(text: &str, mut ix: usize) -> usize {
    ix = ix.min(text.len());
    while !text.is_char_boundary(ix) {
        ix -= 1;
    }
    ix
}

/// Up to [`SNIPPET_BEFORE`] bytes before `start`, not cutting a word.
fn boundary_before(text: &str, start: usize) -> usize {
    let from = char_floor(text, start.saturating_sub(SNIPPET_BEFORE));
    if from == 0 {
        return 0;
    }
    text[from..start]
        .find(char::is_whitespace)
        .map_or(from, |space| from + space)
}

/// `text[span]` on one line without heading, emphasis and code marks, and
/// where `marks` land in it.
fn one_line(text: &str, span: Range<usize>, marks: &[Range<usize>]) -> (String, Vec<(u32, u32)>) {
    let mut out = String::new();
    if span.start > 0 {
        out.push('…');
    }
    let lead = out.len();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    let mut open = None;
    let mut space = false;
    let mut line_start = span.start == 0 || text[..span.start].ends_with('\n');
    let mut chars = text[span.clone()].char_indices().peekable();
    while let Some((ix, c)) = chars.next() {
        let at = span.start + ix;
        let marked = marks.iter().any(|mark| mark.contains(&at));
        // A code block's opening line names a language, which is not text.
        if c == '`' && line_start && text[at..].starts_with("```") {
            let end = text[at..].find('\n').map_or(text.len(), |ix| at + ix);
            let marked = marks.iter().any(|mark| mark.start < end && mark.end > at);
            if !marked && !text[at + 3..end].contains('`') {
                while chars.next_if(|(ix, _)| span.start + ix < end).is_some() {}
                continue;
            }
        }
        let double = matches!(chars.peek(), Some((_, next)) if *next == c);
        let markup = c == '`' || (c == '*' && double) || (c == '#' && line_start);
        if c == '*' && double {
            chars.next();
        }
        if c == '\n' {
            line_start = true;
        } else if !c.is_whitespace() && c != '#' {
            line_start = false;
        }
        if markup {
            continue;
        }
        if !marked && let Some(start) = open.take() {
            ranges.push((start, out.len() as u32));
        }
        if c.is_whitespace() || c.is_control() {
            space = out.len() > lead;
            continue;
        }
        if std::mem::take(&mut space) {
            out.push(' ');
        }
        if marked && open.is_none() {
            open = Some(out.len() as u32);
        }
        out.push(c);
    }
    if let Some(start) = open {
        ranges.push((start, out.len() as u32));
    }
    // Prose that ended its sentence before a code block needs no more dots.
    let over = text[..span.end].ends_with('\n') && out.ends_with(['.', '!', '?']);
    if span.end < text.trim_end().len() && !over {
        out.push('…');
    }
    (out, ranges)
}
