//! Names programmers say that a speech model writes its own way. Only names
//! that mean nothing else are here, in any language: "rust" and "go" stay as
//! they were heard, and so do "vite" and "redis", which are everyday French.
//! Plain words such as "webhook" keep their capital at the start of a sentence.

use std::borrow::Cow;
use std::collections::HashMap;
use zuse_protocol::dictation::DictationWord;

/// How a name is written, then other ways a model writes what it hears. Case
/// is ignored, so a name that is only capitalized wrongly needs nothing more.
const NAMES: &[(&str, &[&str])] = &[
    ("CLI", &[]),
    ("Clippy", &[]),
    ("CSS", &[]),
    ("Docker", &[]),
    ("Dockerfile", &["docker file"]),
    ("ESLint", &["es lint"]),
    ("GitHub", &["git hub"]),
    ("GitLab", &["git lab"]),
    ("GraphQL", &["graph ql"]),
    ("gRPC", &["g rpc"]),
    ("HTML", &[]),
    ("HTTP", &[]),
    ("JavaScript", &["java script"]),
    ("JSON", &[]),
    ("JWT", &[]),
    (
        "kubectl",
        &[
            "kube control",
            "kube ctl",
            "cube control",
            "cube ctl",
            "cubectl",
            "cubectal",
        ],
    ),
    ("Kubernetes", &[]),
    ("LLM", &[]),
    ("MongoDB", &["mongo db"]),
    ("MySQL", &[]),
    ("nginx", &["engine x"]),
    ("Node.js", &["node js", "nodejs"]),
    ("npm", &[]),
    ("npx", &[]),
    ("OAuth", &["o auth"]),
    ("pnpm", &["p npm"]),
    ("PostgreSQL", &["postgre sql"]),
    ("Postgres", &["post gres"]),
    ("README", &[]),
    ("RPC", &[]),
    ("SDK", &[]),
    ("SQL", &[]),
    ("SQLite", &["sql lite", "sq lite"]),
    ("TypeScript", &["type script"]),
    ("URL", &[]),
    ("useEffect", &["useeffect"]),
    ("useState", &["usestate"]),
    ("Vitest", &[]),
    ("VS Code", &["vscode"]),
    ("WebSocket", &["web socket"]),
    ("YAML", &[]),
];

/// Words to expect, most important first, for recognizers that take them.
/// Those that look like a model's control marks would be refused.
pub(crate) fn hints(own: Vec<String>) -> impl Iterator<Item = String> {
    let own = own.into_iter().filter(|word| !word.contains('<'));
    own.chain(NAMES.iter().map(|(written, _)| (*written).to_owned()))
}

/// Writes the person's words and the names above the way they should be, and
/// leaves the rest alone.
pub(crate) fn spell(text: &str, own: &[DictationWord]) -> String {
    let spelling = Spelling::new(own);
    let mut spelled = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let starts = !spelled.ends_with(|last: char| joins(last) || "./@_-\\".contains(last));
        if let Some((heard, written)) = starts.then(|| spelling.word(rest)).flatten() {
            spelled.push_str(written);
            rest = &rest[heard..];
            continue;
        }
        let next = rest.chars().next().map_or(rest.len(), char::len_utf8);
        spelled.push_str(&rest[..next]);
        rest = &rest[next..];
    }
    spelled
}

struct Spelling<'a> {
    /// What may be heard and how to write it. Of two equally long matches the
    /// later one counts, so the person's own words come last.
    names: Vec<(Cow<'a, str>, &'a str)>,
    sounds: HashMap<String, &'a str>,
}

impl<'a> Spelling<'a> {
    fn new(own: &'a [DictationWord]) -> Self {
        let mut names = Vec::new();
        for (written, others) in NAMES {
            names.push((Cow::Borrowed(*written), *written));
            names.extend(others.iter().map(|heard| (Cow::Borrowed(*heard), *written)));
        }
        let mut sounds = HashMap::new();
        for DictationWord { write, heard } in own.iter().rev() {
            names.extend(spoken(write).map(|form| (Cow::Owned(form), write.as_str())));
            names.push((Cow::Borrowed(write.as_str()), write.as_str()));
            names.extend(
                heard
                    .iter()
                    .map(|heard| (Cow::Borrowed(heard.as_str()), write.as_str())),
            );
            sounds.extend(sound(write).map(|sound| (sound, write.as_str())));
        }
        Self { names, sounds }
    }

    /// The longest name `text` starts with, as the bytes heard and its
    /// spelling, or else a word that sounds like one of the person's.
    fn word(&self, text: &str) -> Option<(usize, &'a str)> {
        let names = self.names.iter().filter_map(|(heard, written)| {
            let heard = heard_at_start(text, heard)?;
            ends_word(&text[heard..]).then_some((heard, *written))
        });
        names.max_by_key(|(heard, _)| *heard).or_else(|| {
            let heard = text.find(|c: char| !joins(c)).unwrap_or(text.len());
            let written = *self.sounds.get(&sound(&text[..heard])?)?;
            ends_word(&text[heard..]).then_some((heard, written))
        })
    }
}

/// The bytes of `text` that `heard` takes up, whatever the case.
fn heard_at_start(text: &str, heard: &str) -> Option<usize> {
    let mut rest = text.chars();
    for expected in heard.chars() {
        let next = rest.next()?;
        if next != expected && !next.to_lowercase().eq(expected.to_lowercase()) {
            return None;
        }
    }
    Some(text.len() - rest.as_str().len())
}

/// Other ways to hear a name made of several words: "LiveKit" as "live kit",
/// "Next.js" as "next js" and "nextjs".
fn spoken(name: &str) -> impl Iterator<Item = String> {
    let mut apart = String::with_capacity(name.len() + 4);
    for next in name.chars() {
        if next.is_uppercase() && apart.ends_with(char::is_lowercase) {
            apart.push(' ');
        }
        apart.push(if ".-_".contains(next) { ' ' } else { next });
    }
    let words: Vec<&str> = apart.split_whitespace().collect();
    [words.join(" "), words.concat()].into_iter()
}

/// The same for words that English spells differently and says alike: "Tokyo"
/// and "Tokio", "cerd" and "Serde". Short words sound like too many others.
fn sound(word: &str) -> Option<String> {
    if word.len() < 4 || !word.bytes().all(|letter| letter.is_ascii_alphabetic()) {
        return None;
    }
    let word = word
        .to_ascii_lowercase()
        .replace("ck", "k")
        .replace("ph", "f")
        .replace('q', "k")
        .replace('x', "ks")
        .replace('y', "i");
    let letters: Vec<char> = word.chars().collect();
    let mut sound: Vec<char> = Vec::with_capacity(letters.len());
    for (at, letter) in letters.iter().enumerate() {
        sound.push(match (letter, letters.get(at + 1)) {
            ('c', Some('e' | 'i')) => 's',
            ('c', Some('h')) => 'c',
            ('c', _) => 'k',
            _ => *letter,
        });
    }
    let consonant = |letter: &char| !"aeiou".contains(*letter);
    // Silent after two consonants; after one it changes the vowel ("plane").
    if let [.., one, other, 'e'] = &sound[..]
        && consonant(one)
        && consonant(other)
    {
        sound.pop();
    }
    if let [.., one, other] = &sound[..]
        && one == other
    {
        sound.pop();
    }
    Some(sound.into_iter().collect())
}

/// Whether a character continues a word next to it. In scripts written
/// without spaces, or with endings attached to foreign names, it doesn't.
fn joins(character: char) -> bool {
    let apart = matches!(character,
        '\u{0E00}'..='\u{0EFF}' // Thai, Lao
        | '\u{1000}'..='\u{109F}' // Burmese
        | '\u{1780}'..='\u{17FF}' // Khmer
        | '\u{3040}'..='\u{30FF}' // Japanese syllables
        | '\u{3400}'..='\u{9FFF}' // Chinese characters
        | '\u{AC00}'..='\u{D7AF}' // Korean
    );
    character.is_alphanumeric() && !apart
}

/// A name inside a path, address or identifier is not a word of its own.
fn ends_word(after: &str) -> bool {
    let mut after = after.chars();
    match after.next() {
        None => true,
        Some('.') => after.next().is_none_or(char::is_whitespace),
        Some(next) => !joins(next) && !"/@_-\\".contains(next),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spell(text: &str) -> String {
        super::spell(text, &[])
    }

    fn own(words: &[(&str, &[&str])]) -> Vec<DictationWord> {
        let word = |(write, heard): &(&str, &[&str])| DictationWord {
            write: (*write).into(),
            heard: heard.iter().map(|heard| (*heard).into()).collect(),
        };
        words.iter().map(word).collect()
    }

    #[test]
    fn names_are_written_the_way_programmers_do() {
        assert_eq!(
            spell("Move the type script file to Github, then run NPM test."),
            "Move the TypeScript file to GitHub, then run npm test."
        );
        assert_eq!(
            spell("Engine X is down. Ask cubectal about the web socket on Node JS"),
            "nginx is down. Ask kubectl about the WebSocket on Node.js"
        );
        assert_eq!(
            spell("Die json-Datei auf Github"),
            "Die json-Datei auf GitHub"
        );
        assert_eq!(spell("このjsonをgithubに"), "このJSONをGitHubに");
    }

    #[test]
    fn everything_else_stays_as_heard() {
        for text in [
            "We use effect handlers and go on to the next one.",
            "Open github.com/zuse/json_tools and clip the rest.",
            "The reaction was swift. Élan, 確認, prefix, capital.",
            "Fais vite, je te redis tout. A strong tailwind.",
            "Check my SQL. Async code calls the webhook. Regex too.",
            "",
        ] {
            assert_eq!(spell(text), text);
        }
    }

    #[test]
    fn own_words_are_written_as_the_person_does() {
        let own = own(&[
            ("Tokio", &[]),
            ("Serde", &[]),
            ("Postgres", &["posters"]),
            ("LiveKit", &[]),
            ("Next.js", &[]),
            ("Zoë", &["Zoey"]),
            ("東京支店", &["東京してん"]),
        ]);
        for (heard, written) in [
            (
                "Switch the async runtime to Tokyo and bump CERD.",
                "Switch the async runtime to Tokio and bump Serde.",
            ),
            ("Add a posters migration.", "Add a Postgres migration."),
            (
                "The live kit room in Nextjs, or next JS.",
                "The LiveKit room in Next.js, or Next.js.",
            ),
            ("Ask zoey, or ZOË's team.", "Ask Zoë, or Zoë's team."),
            ("明日は東京してんで", "明日は東京支店で"),
        ] {
            assert_eq!(super::spell(heard, &own), written);
        }
    }

    #[test]
    fn a_word_that_only_looks_similar_is_left_alone() {
        let own = own(&[
            ("Tokio", &[]),
            ("Plane", &[]),
            ("Diner", &[]),
            ("Prize", &[]),
            ("Bun", &[]),
            ("Tran", &[]),
        ]);
        for text in [
            "The plan is a dinner at that price, been there.",
            "See tokyo.example.com, src/tokyo and tokyo_test.",
            "Une chose étrange, l'étran ger, Transit.",
        ] {
            assert_eq!(super::spell(text, &own), text);
        }
    }

    #[test]
    fn an_own_word_wins_over_a_built_in_name() {
        let own = own(&[("GITHUB", &["git lab"])]);
        assert_eq!(
            super::spell("github and git lab", &own),
            "GITHUB and GITHUB"
        );
    }

    #[test]
    fn own_words_are_expected_first() {
        let hints: Vec<_> = hints(vec!["Tokio".into(), "<|en|>".into()]).collect();
        assert_eq!(hints[..2], ["Tokio", "CLI"]);
    }
}
