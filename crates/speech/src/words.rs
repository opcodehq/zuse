//! The person's own list of words, kept in a file next to the models.
use crate::SpeechError;
use std::io::{ErrorKind, Write as _};
use std::path::Path;
use zuse_protocol::dictation::DictationWord;

const MOST_WORDS: usize = 300;
const MOST_HEARD: usize = 8;
/// In characters. Names are short; a sentence here is a mistake.
const LONGEST: usize = 60;

/// `None` when there may be words that can't be read now. Saving a list then
/// would lose them.
pub(crate) fn load(file: &Path) -> Option<Vec<DictationWord>> {
    let read = match std::fs::read(file) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(words) => return Some(words),
            // Someone edited it. It stays beside the new list for repair.
            Err(_) => std::fs::rename(file, file.with_extension("damaged.json")),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => return Some(Vec::new()),
        Err(error) => Err(error),
    };
    tracing::warn!(moved = read.is_ok(), "dictation words could not be read");
    read.ok().map(|()| Vec::new())
}

pub(crate) fn store(file: &Path, words: &[DictationWord]) -> Result<(), SpeechError> {
    let write = || -> std::io::Result<()> {
        let folder = file.parent().ok_or(ErrorKind::NotFound)?;
        std::fs::create_dir_all(folder)?;
        let part = file.with_extension("json.part");
        let mut out = std::fs::File::create(&part)?;
        out.write_all(&serde_json::to_vec_pretty(words)?)?;
        out.sync_all()?;
        std::fs::rename(part, file)
    };
    write().map_err(|_| SpeechError::WordNotSaved)
}

/// The list with `word` first, in place of an earlier entry for it. People
/// type several things heard with commas between them.
pub(crate) fn with(
    words: &[DictationWord],
    word: &DictationWord,
) -> Result<Vec<DictationWord>, SpeechError> {
    let write = tidy(&word.write);
    let mut heard: Vec<String> = Vec::new();
    let others = word
        .heard
        .iter()
        .flat_map(|text| text.split([',', '，', '、']));
    for other in others.map(tidy) {
        if !other.is_empty()
            && !same(&other, &write)
            && !heard.iter().any(|known| same(known, &other))
        {
            if heard.len() == MOST_HEARD {
                return Err(SpeechError::WordUnusable);
            }
            heard.push(other);
        }
    }
    let too_long = |text: &String| text.chars().count() > LONGEST;
    if !write.chars().any(char::is_alphanumeric) || too_long(&write) || heard.iter().any(too_long) {
        return Err(SpeechError::WordUnusable);
    }
    let mut list = without(words, &write);
    if list.len() >= MOST_WORDS {
        return Err(SpeechError::TooManyWords);
    }
    list.insert(0, DictationWord { write, heard });
    Ok(list)
}

pub(crate) fn without(words: &[DictationWord], write: &str) -> Vec<DictationWord> {
    let kept = words.iter().filter(|word| !same(&word.write, write));
    kept.cloned().collect()
}

fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

/// One line with single spaces, and nothing a recognizer can't take.
fn tidy(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").replace(char::is_control, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(write: &str, heard: &[&str]) -> DictationWord {
        DictationWord {
            write: write.into(),
            heard: heard.iter().map(|heard| (*heard).into()).collect(),
        }
    }

    #[test]
    fn a_word_is_tidied_and_replaces_its_earlier_entry() {
        let list = with(&[], &word("tokio", &[])).unwrap();
        let list = with(&list, &word("Serde", &[])).unwrap();
        let list = with(&list, &word(" Tokio\0 ", &["Tokyo, ,tokyo", "to  kyo"])).unwrap();
        assert_eq!(
            list,
            [word("Tokio", &["Tokyo", "to kyo"]), word("Serde", &[])]
        );
        assert_eq!(without(&list, "TOKIO"), [word("Serde", &[])]);
    }

    #[test]
    fn what_is_no_word_is_refused() {
        let long = "a".repeat(LONGEST + 1);
        let many = (0..=MOST_HEARD)
            .map(|n| format!("h{n},"))
            .collect::<String>();
        for unusable in [
            word("  ", &[]),
            word("...", &[]),
            word(&long, &[]),
            word("Tokio", &[&many]),
        ] {
            assert_eq!(with(&[], &unusable), Err(SpeechError::WordUnusable));
        }
        let full: Vec<_> = (0..MOST_WORDS)
            .map(|n| word(&format!("w{n}"), &[]))
            .collect();
        assert_eq!(
            with(&full, &word("one more", &[])),
            Err(SpeechError::TooManyWords)
        );
        assert!(with(&full, &word("w7", &["double you seven"])).is_ok());
    }

    #[test]
    fn the_list_survives_a_restart_and_nothing_unreadable_is_lost() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("speech").join("words.json");
        assert_eq!(load(&file), Some(Vec::new()));
        let list = [word("Zoë", &["Zoey"])];
        store(&file, &list).unwrap();
        assert_eq!(load(&file).unwrap(), list);

        std::fs::write(&file, "[{").unwrap();
        assert_eq!(load(&file), Some(Vec::new()));
        let kept = std::fs::read_to_string(file.with_extension("damaged.json"));
        assert_eq!(kept.unwrap(), "[{");

        // Something is there, but it can't be read.
        std::fs::create_dir(&file).unwrap();
        assert_eq!(load(&file), None);
    }
}
