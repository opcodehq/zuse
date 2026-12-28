//! A field can name a secret in 1Password instead of holding it:
//! `op://vault/item/field`. Zuse saves the reference and the computer that
//! runs the agent reads the value when it needs it (`zuse_providers::onepassword`).
use serde::{Deserialize, Serialize};
use std::fmt;

const SCHEME: &str = "op://";
const MAX_LEN: usize = 1024;

/// Whether `value` is meant as a reference, well formed or not. Such a value
/// is never sent anywhere as if it were the secret itself.
pub fn is_reference(value: &str) -> bool {
    unquoted(value).starts_with(SCHEME)
}

/// `value` as a reference; `None` when it is an ordinary value.
pub fn parse(value: &str) -> Option<Result<SecretReference, SecretProblem>> {
    is_reference(value).then(|| SecretReference::read(unquoted(value)))
}

/// What a key field keeps: the reference in its saved form, or `value` as it is.
pub fn saved_form(value: &str) -> Result<String, SecretProblem> {
    match parse(value) {
        Some(reference) => reference.map(|reference| reference.to_string()),
        None => Ok(value.to_owned()),
    }
}

/// `value` when it is a reference that may be shown.
pub fn shown(value: &str) -> Option<String> {
    parse(value)?.ok().map(|reference| reference.to_string())
}

/// Splits `Bearer op://vault/item/field` before the reference, so a header or
/// variable can hold the scheme next to it. Any other value has no first part.
pub fn split_scheme(value: &str) -> (&str, &str) {
    match value.split_once(' ') {
        Some((scheme, rest)) if is_word(scheme) && is_reference(rest) => {
            value.split_at(scheme.len() + 1)
        }
        _ => ("", value),
    }
}

/// Whether a header or variable holds a reference, after a scheme or not.
pub fn holds_reference(value: &str) -> bool {
    is_reference(split_scheme(value).1)
}

/// 1Password copies a reference with quotes around it.
fn unquoted(value: &str) -> &str {
    let value = value.trim();
    value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(value)
}

/// A well-formed reference. Not a secret: it may be saved and shown.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SecretReference {
    path: String,
    account: Option<String>,
}

impl SecretReference {
    fn read(text: &str) -> Result<Self, SecretProblem> {
        let malformed = SecretProblem::Malformed;
        if text.len() > MAX_LEN {
            return Err(malformed);
        }
        let (names, query) = match text.split_once('?') {
            Some((names, query)) => (names, Some(query)),
            None => (text, None),
        };
        let segments: Vec<&str> = names[SCHEME.len()..].split('/').collect();
        if !(3..=4).contains(&segments.len()) || !segments.iter().all(|s| is_name(s)) {
            return Err(malformed);
        }
        let mut account = None;
        let mut attributes = Vec::new();
        for pair in query.into_iter().flat_map(|query| query.split('&')) {
            match pair.split_once('=') {
                Some(("account", value)) if is_account(value) && account.is_none() => {
                    account = Some(value.to_owned());
                }
                Some((key, value)) if key != "account" && is_word(key) && is_word(value) => {
                    attributes.push(pair);
                }
                _ => return Err(malformed),
            }
        }
        let mut path = names.to_owned();
        if !attributes.is_empty() {
            path = format!("{path}?{}", attributes.join("&"));
        }
        Ok(Self { path, account })
    }

    /// The reference as the 1Password tool takes it.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Which 1Password account to ask, from `?account=`: a computer signed in
    /// to several has no other way to tell.
    pub fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }
}

/// The text a settings file keeps.
impl fmt::Display for SecretReference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.path)?;
        match &self.account {
            Some(account) => {
                let joint = if self.path.contains('?') { '&' } else { '?' };
                write!(f, "{joint}account={account}")
            }
            None => Ok(()),
        }
    }
}

/// 1Password wants the item's id for names with any other character.
fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'_' | b'-'))
}

fn is_word(word: &str) -> bool {
    !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// A shorthand, sign-in address or id. It becomes a command argument, so it
/// can't start with `-`.
fn is_account(account: &str) -> bool {
    account.starts_with(|c: char| c.is_ascii_alphanumeric())
        && account
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Why a reference gave no value. Never says anything about the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretProblem {
    Malformed,
    NotInstalled,
    Locked,
    SignedOut,
    /// Several accounts are signed in and the reference names none.
    SeveralAccounts,
    NoAccess,
    NotFound,
    Empty,
    TimedOut,
    #[serde(other)]
    Failed,
}

impl SecretProblem {
    pub fn message(self) -> &'static str {
        match self {
            Self::Malformed => {
                "Write the reference as op://vault/item/field. For names with special characters, use the ID."
            }
            Self::NotInstalled => {
                "The 1Password command-line tool (op) isn't installed on the agent's computer."
            }
            Self::Locked => "1Password is locked. Unlock it on the agent's computer.",
            Self::SignedOut => {
                "The 1Password command-line tool isn't signed in. Turn on its integration in the 1Password app, or set a service account token."
            }
            Self::SeveralAccounts => {
                "Several 1Password accounts are signed in. Add ?account= and the account's sign-in address to the reference."
            }
            Self::NoAccess => "This 1Password account isn't allowed to read that item.",
            Self::NotFound => "This 1Password account has no such vault, item or field.",
            Self::Empty => "That 1Password field is empty.",
            Self::TimedOut => {
                "1Password didn't answer. Approve the request on the agent's computer and try again."
            }
            Self::Failed => "1Password couldn't read that reference.",
        }
    }
}

impl fmt::Display for SecretProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for SecretProblem {}

/// `{reference}` for [`crate::methods::CHECK_SECRET_REFERENCE`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckSecretReference {
    pub reference: String,
}

/// What the check found: nothing when the value can be read. The value itself
/// is never in the reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretReferenceCheck {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<SecretProblem>,
    /// The problem in English, for a client without words for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl From<Result<(), SecretProblem>> for SecretReferenceCheck {
    fn from(result: Result<(), SecretProblem>) -> Self {
        let problem = result.err();
        Self {
            problem,
            message: problem.map(|problem| problem.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(text: &str) -> SecretReference {
        parse(text).expect("a reference").expect("well formed")
    }

    #[test]
    fn ordinary_values_are_not_references() {
        for value in ["", "sk-made-up", "https://example.com/op://", "op:/a/b/c"] {
            assert!(parse(value).is_none(), "{value}");
        }
    }

    #[test]
    fn references_keep_names_sections_and_attributes() {
        for text in [
            "op://Work/Kimi/credential",
            "op://My Vault/API keys/production/key_1",
            "op://Work/Login/one-time password?attribute=otp",
        ] {
            assert_eq!(reference(text).path(), text);
            assert_eq!(reference(text).to_string(), text);
        }
        assert_eq!(
            reference(" \"op://Work/Kimi/credential\" ").path(),
            "op://Work/Kimi/credential"
        );
    }

    #[test]
    fn an_account_is_taken_out_of_the_path_and_kept_in_the_text() {
        let read = reference("op://Work/Kimi/key?account=example.1password.com&attribute=otp");
        assert_eq!(read.account(), Some("example.1password.com"));
        assert_eq!(read.path(), "op://Work/Kimi/key?attribute=otp");
        assert_eq!(reference(&read.to_string()), read);
    }

    #[test]
    fn malformed_references_are_refused_instead_of_used_as_values() {
        for text in [
            "op://",
            "op://vault/item",
            "op://vault/item/section/field/more",
            "op://vault//field",
            "op://vault/ item/field",
            "op://vault/item/field\n--account",
            "op://vault/item/{{field}}",
            "op://vault/item/field?account=-x",
            "op://vault/item/field?account=a&account=b",
            "op://vault/item/field?attribute",
        ] {
            assert_eq!(parse(text), Some(Err(SecretProblem::Malformed)), "{text}");
        }
    }

    #[test]
    fn a_reference_can_follow_an_authorization_scheme() {
        for (value, parts) in [
            ("Bearer op://a/b/c", ("Bearer ", "op://a/b/c")),
            ("op://My Vault/b/c", ("", "op://My Vault/b/c")),
            ("Bearer made-up", ("", "Bearer made-up")),
            ("see https://x op://a/b/c", ("", "see https://x op://a/b/c")),
        ] {
            assert_eq!(split_scheme(value), parts);
        }
    }

    #[test]
    fn a_newer_engines_problem_still_reads() {
        let check: SecretReferenceCheck =
            serde_json::from_str(r#"{"problem":"onFire","message":"It is on fire."}"#).unwrap();
        assert_eq!(check.problem, Some(SecretProblem::Failed));
    }
}
