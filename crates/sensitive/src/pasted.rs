//! Splits pasted text into ordinary text and the keys in it, each with a name
//! that says what it is.

use crate::{Kind, find, run};
use std::ops::Range;

/// One piece of a pasted text. The pieces' own text joined is the paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part<'a> {
    Text(&'a str),
    Key(Key<'a>),
}

/// A key somebody pasted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key<'a> {
    /// The variable it was assigned to, or the usual one for its format.
    pub name: String,
    pub value: &'a str,
    /// Everything the key stands for in the paste: `NAME=value`, with its
    /// quotes.
    pub text: &'a str,
}

/// What a key is usually called, by how it starts. A longer start goes before
/// a shorter one that begins it.
const NAMES: &[(&str, &str)] = &[
    ("sk-ant-", "ANTHROPIC_API_KEY"),
    ("sk-or-", "OPENROUTER_API_KEY"),
    ("sk-kimi-", "KIMI_API_KEY"),
    ("sk-proj-", "OPENAI_API_KEY"),
    ("sk-svcacct-", "OPENAI_API_KEY"),
    ("sk-admin-", "OPENAI_ADMIN_KEY"),
    ("gsk_", "GROQ_API_KEY"),
    ("xai-", "XAI_API_KEY"),
    ("pplx-", "PERPLEXITY_API_KEY"),
    ("nvapi-", "NVIDIA_API_KEY"),
    ("r8_", "REPLICATE_API_TOKEN"),
    ("hf_", "HF_TOKEN"),
    ("gh", "GITHUB_TOKEN"),
    ("github_pat_", "GITHUB_TOKEN"),
    ("gl", "GITLAB_TOKEN"),
    ("npm_", "NPM_TOKEN"),
    ("xapp-", "SLACK_APP_TOKEN"),
    ("xox", "SLACK_TOKEN"),
    ("https://hooks.slack.com/", "SLACK_WEBHOOK_URL"),
    ("AKIA", "AWS_ACCESS_KEY_ID"),
    ("ASIA", "AWS_ACCESS_KEY_ID"),
    ("ABSK", "AWS_BEARER_TOKEN_BEDROCK"),
    ("bedrock-api-key-", "AWS_BEARER_TOKEN_BEDROCK"),
    ("AIza", "GOOGLE_API_KEY"),
    ("AQ.Ab", "GOOGLE_API_KEY"),
    ("ya29.", "GOOGLE_ACCESS_TOKEN"),
    ("GOCSPX-", "GOOGLE_CLIENT_SECRET"),
    ("sk_", "STRIPE_SECRET_KEY"),
    ("rk_", "STRIPE_SECRET_KEY"),
    ("whsec_", "STRIPE_WEBHOOK_SECRET"),
    ("postgres", "DATABASE_URL"),
    ("mysql", "DATABASE_URL"),
    ("mongodb", "MONGODB_URI"),
    ("redis", "REDIS_URL"),
    ("http", "URL"),
    ("-----BEGIN", "PRIVATE_KEY"),
];

/// Variables with these starts end up in web pages anyway.
const PUBLIC_NAMES: &[&str] = &[
    "NEXT_PUBLIC_",
    "VITE_",
    "EXPO_PUBLIC_",
    "REACT_APP_",
    "NUXT_PUBLIC_",
    "PUBLIC_",
];

/// Shorter values are as likely a word or a sample.
const SHORTEST: usize = 8;

/// `text` cut at every key in it. A paste without a key is one text.
pub fn split(text: &str) -> Vec<Part<'_>> {
    let mut parts = Vec::new();
    let mut at = 0;
    for part in find(text) {
        if part.kind != Kind::Credential || part.range.start < at {
            continue;
        }
        let Some((key, range)) = key(text, part.range, at) else {
            continue;
        };
        if at < range.start {
            parts.push(Part::Text(&text[at..range.start]));
        }
        at = range.end;
        parts.push(Part::Key(key));
    }
    if at < text.len() {
        parts.push(Part::Text(&text[at..]));
    }
    parts
}

/// The key around the credential at `found`, and what it takes of `text`,
/// nothing of it before `free`.
fn key(text: &str, found: Range<usize>, free: usize) -> Option<(Key<'_>, Range<usize>)> {
    let value = private_key(text, &found, free)
        .or_else(|| url(text, &found, free))
        .unwrap_or(found);
    let assigned = assignment_before(text, value.start, free);
    let start = assigned.as_ref().map_or(value.start, |(start, _)| *start);
    let end = value.end + usize::from(assigned.is_some() && closes_quote(text, &value));
    let secret = &text[value];
    let name = match assigned {
        Some((_, name)) => name.to_owned(),
        None => usual_name(secret),
    };
    let public =
        secret.starts_with("pk_") || PUBLIC_NAMES.iter().any(|start| name.starts_with(start));
    // `sk-ant-api03-x1…Qz9A` shows which key is meant and is none itself.
    let shortened = ["...", "…", "***", "•"]
        .iter()
        .any(|cut| secret.contains(cut));
    (secret.len() >= SHORTEST && !public && !shortened).then(|| {
        let key = Key {
            name,
            value: secret,
            text: &text[start..end],
        };
        (key, start..end)
    })
}

/// A private key with the marker lines around it: tools read nothing less.
fn private_key(text: &str, found: &Range<usize>, free: usize) -> Option<Range<usize>> {
    const BEGIN: &str = "-----BEGIN ";
    const END: &str = "-----END ";
    let start = free + text[free..found.start].rfind(BEGIN)?;
    // Another key's end between the two: this one is not in a block.
    if text[start..found.start].contains(END) {
        return None;
    }
    let marker = found.start + text[found.start..].find(END)? + END.len();
    let end = marker + text[marker..].find("-----")? + "-----".len();
    let one_key = !text[found.start..marker].contains(BEGIN);
    one_key.then_some(start..end)
}

/// The whole address when the credential is a password or a webhook in it.
fn url(text: &str, found: &Range<usize>, free: usize) -> Option<Range<usize>> {
    let part_of_url = |byte: u8| !byte.is_ascii_whitespace() && !b"\"'`<>()".contains(&byte);
    let line = text[..found.start].rfind('\n').map_or(0, |at| at + 1);
    let slashes = line + text[line..found.start].rfind("://")?;
    let scheme = |byte: u8| run::alphanumeric(byte) || matches!(byte, b'+' | b'-' | b'.');
    let start = run::start(text, slashes, scheme).max(free);
    let end = run::end(text, start, part_of_url);
    let in_url = text[found.end..].starts_with('@') || found.start == slashes + "://".len();
    (in_url && end >= found.end).then_some(start..end)
}

/// Where the variable starts that the value at `value` is assigned to, and its
/// name: `export NAME="value"`. Only what reads as an environment variable:
/// in `apiKey: "value"` the code around the value stays.
fn assignment_before(text: &str, value: usize, free: usize) -> Option<(usize, &str)> {
    let quoted = run::before(text, value).is_some_and(|byte| matches!(byte, b'"' | b'\''));
    let equals = (value - usize::from(quoted)).checked_sub(1)?;
    if text.as_bytes()[equals] != b'=' {
        return None;
    }
    let start = run::start(text, equals, run::word);
    let name = &text[start..equals];
    let variable = name.starts_with(|c: char| c.is_ascii_uppercase())
        && !name.bytes().any(|byte| byte.is_ascii_lowercase());
    let alone = run::before(text, start).is_none_or(|byte| byte.is_ascii_whitespace());
    if !variable || !alone || start < free {
        return None;
    }
    let line = &text[free..start];
    let export = ["export ", "set "]
        .iter()
        .find(|word| line.ends_with(**word));
    Some((start - export.map_or(0, |word| word.len()), name))
}

/// Whether the quote before `value` also follows it.
fn closes_quote(text: &str, value: &Range<usize>) -> bool {
    let open = run::before(text, value.start).filter(|byte| matches!(byte, b'"' | b'\''));
    open.is_some() && text.as_bytes().get(value.end).copied() == open
}

fn usual_name(value: &str) -> String {
    let known = NAMES.iter().find(|(start, _)| value.starts_with(start));
    known.map_or("SECRET", |(_, name)| name).to_owned()
}
