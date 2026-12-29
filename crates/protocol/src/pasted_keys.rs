//! Keys pasted into a message box. The draft holds a chip with the key's name;
//! its value waits in the memory of the client that took the paste. Sending
//! stores the value in a private file on the computer that runs the chat, and
//! the chip then carries that file's path, which is all a chat ever keeps.
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::file_mentions::{percent_decode_path, percent_encode_path};

pub const PASTED_KEY_SCHEME: &str = "zuse-secret:";
const MAX_NAME: usize = 128;

/// The largest key a computer takes, in bytes.
pub const MAX_VALUE: usize = 64 * 1024;

/// The folder the private files are in, inside the data folder.
pub const STORE_FOLDER: &str = "pasted-keys";

/// How long the private file lasts, in hours.
pub const KEPT_HOURS: u64 = 24;

/// Where the value behind a chip is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyPlace {
    /// Not sent yet: the client that took the paste holds it under this id.
    Client(String),
    /// In this file on the computer that runs the chat.
    File(String),
}

pub struct PastedKeyLink {
    pub range: Range<usize>,
    pub name: String,
    pub place: KeyPlace,
}

/// The chip for the key `name` as a draft or a chat holds it.
pub fn pasted_key_link(name: &str, place: &KeyPlace) -> String {
    let target = match place {
        KeyPlace::Client(id) => id.clone(),
        KeyPlace::File(path) => percent_encode_path(path),
    };
    format!("[{}]({PASTED_KEY_SCHEME}{target})", clean_name(name))
}

/// Every chip in `text`, also inside a code block: a pasted command or file
/// can be in one, and the key must be found there too.
pub fn pasted_key_links(text: &str) -> Vec<PastedKeyLink> {
    let mut links = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(&format!("]({PASTED_KEY_SCHEME}")) {
        let name_end = from + at;
        let target = name_end + "](".len() + PASTED_KEY_SCHEME.len();
        from = target;
        let name = text[..name_end]
            .rsplit(|c| !in_name(c))
            .next()
            .unwrap_or("");
        let open = name_end - name.len();
        let Some(length) = text[target..].find(')') else {
            break;
        };
        if name.is_empty() || !text[..open].ends_with('[') {
            continue;
        }
        if let Some(place) = place(&text[target..target + length]) {
            from = target + length + 1;
            links.push(PastedKeyLink {
                range: open - 1..from,
                name: name.to_owned(),
                place,
            });
        }
    }
    links
}

/// Replaces each chip with what an agent needs to use the key.
pub fn pasted_key_prompt(text: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for link in pasted_key_links(text) {
        out.push_str(&text[at..link.range.start]);
        out.push_str(&match link.place {
            KeyPlace::File(path) => format!(
                "the secret {} (its value is in the private file {path}, deleted after {KEPT_HOURS} hours; the user keeps it out of the chat)",
                link.name
            ),
            KeyPlace::Client(_) => format!(
                "the secret {} (its value didn't arrive; the user has to paste it again)",
                link.name
            ),
        });
        at = link.range.end;
    }
    out.push_str(&text[at..]);
    out
}

fn place(target: &str) -> Option<KeyPlace> {
    let id = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
    if !target.is_empty() && target.len() <= 64 && target.bytes().all(id) {
        return Some(KeyPlace::Client(target.to_owned()));
    }
    percent_decode_path(target)
        .filter(|path| is_stored_file(path))
        .map(KeyPlace::File)
}

/// Whether `path` is one the store writes. A chip can come from outside, in a
/// pasted message or a link, and shows only its name: with any other path it
/// would send the agent to a file nobody meant to share.
fn is_stored_file(path: &str) -> bool {
    // `C:\…` on Windows.
    let windows = path.get(1..3) == Some(":\\");
    let absolute = windows || path.starts_with('/');
    let mut parts = path.rsplit(|c| c == '/' || (windows && c == '\\'));
    let named = parts
        .next()
        .is_some_and(|name| name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit()));
    absolute
        && named
        && parts.next() == Some(STORE_FOLDER)
        && parts.all(|part| part != "..")
        && !path.chars().any(char::is_control)
}

/// What a variable is named with, so that a chip reads as one word.
fn in_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

fn clean_name(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| in_name(*c))
        .take(MAX_NAME)
        .collect();
    if name.is_empty() {
        "SECRET".into()
    } else {
        name
    }
}

/// `{value}` for [`crate::methods::STORE_PASTED_KEY`]. The value is a secret,
/// so no Debug.
#[derive(Serialize, Deserialize)]
pub struct StorePastedKey {
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPastedKey {
    /// The private file, as the computer that runs the chat names it.
    pub path: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(place: KeyPlace) -> String {
        let chip = pasted_key_link("OPENAI_API_KEY", &place);
        let text = format!("Use {chip} here");
        let links = pasted_key_links(&text);
        assert_eq!(links.len(), 1, "{text}");
        assert_eq!(links[0].place, place);
        assert_eq!(&text[links[0].range.clone()], chip);
        text
    }

    #[test]
    fn a_chip_says_where_its_value_is() {
        round_trip(KeyPlace::Client(
            "4f0c1f6e-6a2f-4a35-8a59-0f2f1f0a7a11".into(),
        ));
        round_trip(KeyPlace::File(
            "/home/dev/My Files/.zuse/pasted-keys/0f9d3c1e5b7a48269c0d1e2f3a4b5c6d".into(),
        ));
        round_trip(KeyPlace::File(
            r"C:\Users\dev\.zuse\pasted-keys\0f9d3c1e5b7a48269c0d1e2f3a4b5c6d".into(),
        ));
    }

    #[test]
    fn an_agent_reads_the_file_and_titles_read_the_name() {
        let text = round_trip(KeyPlace::File(
            "/home/dev/.zuse/pasted-keys/0f9d3c1e5b7a48269c0d1e2f3a4b5c6d".into(),
        ));
        let prompt = pasted_key_prompt(&text);
        assert!(prompt.starts_with("Use the secret OPENAI_API_KEY (its value is in"));
        assert!(prompt.contains(" /home/dev/.zuse/pasted-keys/0f9d3c1e5b7a48269c0d1e2f3a4b5c6d,"));
        assert!(prompt.ends_with(" here"));
        assert_eq!(
            crate::file_mentions::mention_display_text(&text),
            "Use OPENAI_API_KEY here"
        );
    }

    #[test]
    fn a_value_that_never_left_its_client_is_said_to_be_missing() {
        let text = round_trip(KeyPlace::Client("a1".into()));
        assert!(pasted_key_prompt(&text).contains("didn't arrive"));
    }

    #[test]
    fn a_key_in_a_code_block_is_found() {
        let chip = pasted_key_link("XAI_API_KEY", &KeyPlace::Client("a1".into()));
        let text = format!("```sh\ncurl -H 'Authorization: Bearer {chip}'\n```\n{chip}");
        assert_eq!(pasted_key_links(&text).len(), 2);
    }

    #[test]
    fn a_chip_never_names_a_file_the_store_did_not_write() {
        for path in [
            "/home/dev/.ssh/id_ed25519",
            "/home/dev/.zuse/pasted-keys/../../.ssh/0f9d3c1e5b7a48269c0d1e2f3a4b5c6d",
            "/home/dev/../other/.zuse/pasted-keys/0f9d3c1e5b7a48269c0d1e2f3a4b5c6d",
            "/home/dev/.zuse/pasted-keys/id_ed25519",
            "/home/dev/.zuse/pasted-keys/0f9d3c1e5b7a48269c0d1e2f3a4b5c6d/id_ed25519",
            "/home/dev/.zuse/pasted-keys/0f9d3c1e5b7a48269c0d1e2f3a4b5c6d0",
            "/home/dev/.zuse/other/0f9d3c1e5b7a48269c0d1e2f3a4b5c6d",
            ".zuse/pasted-keys/0f9d3c1e5b7a48269c0d1e2f3a4b5c6d",
            r"/home/dev\pasted-keys\0f9d3c1e5b7a48269c0d1e2f3a4b5c6d",
            r"C:\Users\dev\.ssh\id_ed25519",
            r"C:\Users\dev\..\other\pasted-keys\0f9d3c1e5b7a48269c0d1e2f3a4b5c6d",
        ] {
            let text = pasted_key_link("DEPLOY_KEY", &KeyPlace::File(path.into()));
            assert!(pasted_key_links(&text).is_empty(), "{path}");
            assert_eq!(pasted_key_prompt(&text), text);
        }
    }

    #[test]
    fn other_links_stay_text() {
        for text in [
            "[A](zuse-secret:)",
            "[A](zuse-secret:../a1)",
            "[A B](zuse-secret:a1)",
            "[A](zuse-secret:a1",
            "A](zuse-secret:a1)",
            "[A](https://example.com)",
        ] {
            assert!(pasted_key_links(text).is_empty(), "{text}");
            assert_eq!(pasted_key_prompt(text), text);
        }
    }
}
