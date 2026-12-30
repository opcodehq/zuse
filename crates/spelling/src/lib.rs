//! Spelling for the message composer: which words of a draft are misspelled,
//! what they could be, and which typos are safe to fix without asking.
//!
//! Messages to an agent are full of paths, commands and identifiers, so
//! anything that looks like code is left alone, as is any word in a script
//! the English dictionaries cannot judge.

mod download;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

pub use download::{DOWNLOAD_SIZE, download, is_downloaded};
use spellbook::Dictionary;

const DEVELOPER: &str = include_str!("../dictionaries/developer.dic");
const TYPOS: &str = include_str!("../dictionaries/typos.tsv");

const MAX_SUGGESTIONS: usize = 5;
/// Shorter words have too many neighbours to pick a fix without asking.
const MIN_INFERRED_FIX: usize = 5;
/// Longer runs are tokens or keys, and suggesting for them is slow.
const MAX_WORD: usize = 40;

fn typos() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| {
        TYPOS
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .collect()
    })
}

/// How a word is kept in the person's own list: `Zuse`, `zuse` and `Zuse’s`
/// are one entry.
pub fn personal_form(word: &str) -> String {
    let word = word.replace('’', "'").to_lowercase();
    word.strip_suffix("'s").unwrap_or(&word).to_owned()
}

/// The downloaded dictionary in memory, with the words developers write.
pub struct Speller {
    dictionary: Dictionary,
}

impl Speller {
    /// Reads and parses for tens of milliseconds: call this off the UI thread.
    pub fn open(folder: &Path) -> std::io::Result<Self> {
        let read = |source: download::Source| std::fs::read_to_string(folder.join(source.name));
        Self::parse(
            &read(download::AFFIXES)?,
            &read(download::AMERICAN)?,
            &read(download::BRITISH)?,
        )
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    }

    /// American and British spellings together, so neither is marked.
    fn parse(affixes: &str, american: &str, british: &str) -> Result<Self, String> {
        let mut dictionary =
            Dictionary::new(affixes, american).map_err(|error| error.to_string())?;
        let american: HashSet<&str> = american.lines().collect();
        let british = british
            .lines()
            .skip(1)
            .filter(|line| !line.is_empty() && !american.contains(line));
        for word in british.chain(DEVELOPER.lines()) {
            dictionary.add(word).map_err(|error| error.to_string())?;
        }
        Ok(Self { dictionary })
    }

    /// Byte ranges of the misspelled words of `text`, in order. `skip` holds
    /// ranges that are not prose, such as code and chips.
    pub fn misspellings(
        &self,
        text: &str,
        skip: &[Range<usize>],
        personal: &BTreeSet<String>,
    ) -> Vec<Range<usize>> {
        let mut skip = skip.to_vec();
        skip.sort_by_key(|range| range.start);
        let mut next_skip = 0;
        let mut covered_to = 0;
        let mut seen: HashMap<&str, bool> = HashMap::new();
        prose_words(text)
            .filter(|range| {
                while skip.get(next_skip).is_some_and(|s| s.start < range.end) {
                    covered_to = covered_to.max(skip[next_skip].end);
                    next_skip += 1;
                }
                if range.start < covered_to {
                    return false;
                }
                let word = &text[range.clone()];
                *seen
                    .entry(word)
                    .or_insert_with(|| self.is_misspelled(word, personal))
            })
            .collect()
    }

    fn is_misspelled(&self, word: &str, personal: &BTreeSet<String>) -> bool {
        judgeable(word) && !self.dictionary.check(word) && !personal.contains(&personal_form(word))
    }

    /// Likely spellings of `word`, best first.
    pub fn suggestions(&self, word: &str) -> Vec<String> {
        let mut found: Vec<String> = known_typo(word).into_iter().collect();
        let mut ranked = Vec::new();
        self.dictionary.suggest(word, &mut ranked);
        let mut seen: HashSet<String> = found.iter().cloned().collect();
        found.extend(ranked.into_iter().filter(|word| seen.insert(word.clone())));
        found.truncate(MAX_SUGGESTIONS);
        found
    }

    /// The fix for a word just finished with the whitespace before `end`, with
    /// the range it replaces. Only fixes that cannot reasonably be anything else:
    /// a listed typo, or the single dictionary word reached by swapping two
    /// neighbouring letters or by doubling or undoubling one.
    pub fn autocorrection(
        &self,
        text: &str,
        end: usize,
        personal: &BTreeSet<String>,
    ) -> Option<(Range<usize>, String)> {
        let before = text.get(..end)?;
        let before = &before[..before.len() - before.chars().next_back()?.len_utf8()];
        let chunk_start = before.rfind(char::is_whitespace).map_or(0, |at| {
            at + before[at..].chars().next().map_or(0, char::len_utf8)
        });
        let range = prose_words(&before[chunk_start..]).last()?;
        let range = chunk_start + range.start..chunk_start + range.end;
        // Only punctuation may stand between the word and the caret.
        if before[range.end..].chars().any(char::is_alphanumeric) {
            return None;
        }
        let word = &text[range.clone()];
        if !self.is_misspelled(word, personal) {
            return None;
        }
        let fix = known_typo(word).or_else(|| self.inferred_fix(word))?;
        Some((range, fix))
    }

    fn inferred_fix(&self, word: &str) -> Option<String> {
        // A capitalised unknown word is more likely a name than a typo.
        if word.len() < MIN_INFERRED_FIX || !word.bytes().all(|byte| byte.is_ascii_lowercase()) {
            return None;
        }
        let mut candidates = BTreeSet::new();
        for at in 1..word.len() {
            let (head, tail) = word.split_at(at);
            let letter = &tail[..1];
            candidates.insert(format!("{head}{letter}{tail}"));
            if head.ends_with(letter) {
                candidates.insert(format!("{head}{}", &tail[1..]));
            }
            if let Some(next) = tail.get(1..2) {
                candidates.insert(format!("{head}{next}{letter}{}", &tail[2..]));
            }
        }
        candidates.remove(word);
        let mut fixes = candidates
            .into_iter()
            .filter(|candidate| self.dictionary.check(candidate));
        let fix = fixes.next()?;
        fixes.next().is_none().then_some(fix)
    }
}

fn known_typo(word: &str) -> Option<String> {
    let fix = typos().get(word.to_lowercase().as_str())?;
    Some(if word.starts_with(char::is_uppercase) {
        let mut letters = fix.chars();
        letters
            .next()
            .into_iter()
            .flat_map(char::to_uppercase)
            .chain(letters)
            .collect()
    } else {
        (*fix).to_owned()
    })
}

/// Whether an English dictionary can say anything about `word`: plain letters
/// in ordinary case, so neither an acronym nor camelCase.
fn judgeable(word: &str) -> bool {
    word.len() > 1
        && word.len() <= MAX_WORD
        && word
            .chars()
            .all(|ch| ch.is_ascii_alphabetic() || is_apostrophe(ch))
        && !word.chars().skip(1).any(|ch| ch.is_ascii_uppercase())
}

fn is_apostrophe(ch: char) -> bool {
    matches!(ch, '\'' | '’')
}

/// Byte ranges of the words in the parts of `text` that read as prose.
fn prose_words(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    chunks(text)
        .filter(|range| !is_code_like(&text[range.clone()]))
        .flat_map(|chunk| {
            let mut words = Vec::new();
            let mut start = None;
            for (at, ch) in text[chunk.clone()].char_indices() {
                let at = chunk.start + at;
                if ch.is_alphabetic() || is_apostrophe(ch) {
                    start.get_or_insert(at);
                } else if let Some(start) = start.take() {
                    words.push(start..at);
                }
            }
            words.extend(start.map(|start| start..chunk.end));
            words
        })
        .filter_map(|range| {
            let word = &text[range.clone()];
            let trimmed = word.trim_start_matches(is_apostrophe);
            let start = range.end - trimmed.len();
            let len = trimmed.trim_end_matches(is_apostrophe).len();
            (len > 0).then_some(start..start + len)
        })
}

/// Whitespace-separated parts of `text`.
fn chunks(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    text.split_whitespace().map(|chunk| {
        let start = chunk.as_ptr() as usize - text.as_ptr() as usize;
        start..start + chunk.len()
    })
}

/// Paths, URLs, flags, mentions, commands, identifiers, versions and file
/// names. Markdown emphasis and ordinary punctuation around a word are prose.
fn is_code_like(chunk: &str) -> bool {
    let inner = chunk
        .trim_start_matches(['(', '[', '"', '\'', '“', '‘', '*', '_', '~', '>'])
        .trim_end_matches([
            ')', ']', '"', '\'', '”', '’', '*', '_', '~', '.', ',', ';', ':', '!', '?', '…',
        ]);
    if chunk.contains('~') && !chunk.contains("~~") {
        return true;
    }
    if inner.starts_with('-') {
        return true;
    }
    let mut previous = ' ';
    let mut letters = inner.chars().peekable();
    while let Some(ch) = letters.next() {
        let joins_words =
            previous.is_alphanumeric() && letters.peek().is_some_and(|next| next.is_alphanumeric());
        if ch.is_numeric()
            || matches!(
                ch,
                '/' | '\\'
                    | '@'
                    | '#'
                    | '$'
                    | '%'
                    | '^'
                    | '&'
                    | '='
                    | '+'
                    | '<'
                    | '>'
                    | '|'
                    | '`'
                    | '_'
                    | '{'
                    | '}'
                    | '['
                    | ']'
                    | '('
                    | ')'
            )
            || matches!(ch, '.' | ':') && (joins_words || previous == ' ' || previous == ch)
        {
            return true;
        }
        previous = ch;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Enough of the real dictionary for the tests below, with the words that
    /// "backend", "args", "alot" and "wasm" must not be turned into.
    fn speller() -> Speller {
        let american = "0\nplease\ncheck\nthe\ncolor\nand\ndon't\nthis\nsearch\nfix\nit\n\
            because\nuntil\nfrom\nform\nbacked\nrags\nalto\nswam\nfoo\nto\nweird\nwired\n\
            commit\ncommits\n";
        Speller::parse(
            "SET UTF-8\nICONV 1\nICONV ’ '\n",
            american,
            "0\ncolour\nthe\n",
        )
        .unwrap()
    }

    fn marked(text: &str) -> Vec<&str> {
        speller()
            .misspellings(text, &[], &BTreeSet::new())
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    fn typed(text: &str) -> String {
        match speller().autocorrection(text, text.len(), &BTreeSet::new()) {
            Some((range, fix)) => format!("{}{fix}{}", &text[..range.start], &text[range.end..]),
            None => text.to_owned(),
        }
    }

    #[test]
    fn marks_words_in_prose_and_leaves_code_alone() {
        assert_eq!(
            marked("Plese **chekc** the colour, the color and “thsi”… don’t (serach)"),
            ["Plese", "chekc", "thsi", "serach"]
        );
        for code in [
            "~/projcts/zuse src/mian.rs mian.rs ./biuld.sh C:\\Usrs https://exmple.com/pth",
            "--relase -vv @swarajbachu /compct $skil #isue :hart: user_nmae userNmae FOOBR",
            "foo::bra v2beta1 a=bcde <dvi> {{tmpl}} `chekc` arr[indx] fn(argz) &mutt",
            "日本語 größe прывет",
        ] {
            assert_eq!(marked(code), Vec::<&str>::new(), "{code}");
        }
    }

    #[test]
    fn autocorrect_never_rewrites_what_might_be_intended() {
        assert_eq!(typed("fix teh "), "fix the ");
        assert_eq!(typed("Teh\n"), "The\n");
        assert_eq!(typed("it dosent, becuase. "), "it dosent, because. ");
        assert_eq!(typed("commmit "), "commit ");
        for kept in [
            "backend ",
            "args ",
            "wasm ",
            "kubectl ",
            "nginx ",
            "tokio ",
            "vite ",
            "redis ",
            "Swaraj ",
            "teh.rs ",
            "src/teh ",
            "--teh ",
            "`teh ",
            "from ",
            "form ",
            "teh foo/ ",
            "größe ",
            " ",
            "",
        ] {
            assert_eq!(typed(kept), kept);
        }
        let personal = BTreeSet::from([personal_form("Teh")]);
        assert_eq!(speller().autocorrection("teh ", 4, &personal), None);
    }
}
