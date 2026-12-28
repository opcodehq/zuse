//! Values that a name calls secret: `DB_PASSWORD=…`, `"apiKey": "…"`,
//! `X-Api-Key: …`, `--token …`. Next to such a name, code mostly holds a
//! type, a variable or a label, so the value has to look like a secret too.

use crate::{Kind, Match, run, token};
use std::ops::Range;

/// What a name says about its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Name {
    /// `password`: a person may have chosen it, so it can be a word.
    Password,
    /// `token`, `api_key`: generated, so it does not read as words.
    Generated,
    /// `FAL_KEY`, but also `CACHE_KEY=linux`: the value has to read as
    /// generated.
    Key,
    /// `Authorization`: the credential comes after a scheme.
    Authorization,
    /// `total_cost_usd`: an amount of that currency.
    Amount,
}

/// What comes before `key` when the key is a credential and not a place in a
/// table or a cache.
const KEY_KINDS: &[&str] = &[
    "api",
    "access",
    "secret",
    "private",
    "auth",
    "app",
    "service",
    "role",
    "signing",
    "encryption",
    "master",
    "license",
    "subscription",
    "deploy",
];

impl Name {
    fn of(name: &str) -> Option<Self> {
        let is =
            |word: &str, names: &[&str]| names.iter().any(|name| word.eq_ignore_ascii_case(name));
        let (qualifiers, last) = last_word(name);
        let kind = last_word(qualifiers).1;
        if is(last, &["password", "passwd", "passphrase", "passcode"]) {
            return Some(Self::Password);
        }
        // Alone, `PWD` is the working directory. In code, a pass is a step:
        // `render_pass`.
        if !kind.is_empty() && (is(last, &["pwd"]) || last == "PASS") {
            return Some(Self::Password);
        }
        // `SECRET_KEY_BASE`, which Rails and Phoenix sign with.
        if is(last, &["base"]) {
            return Self::of(qualifiers);
        }
        if is(last, &["authorization"]) {
            return Some(Self::Authorization);
        }
        if is(last, &["usd", "eur", "gbp"]) {
            return Some(Self::Amount);
        }
        let generated = is(
            last,
            &["token", "secret", "credential", "credentials", "apikey"],
        ) || is(last, &["key"]) && is(kind, KEY_KINDS);
        if generated {
            return Some(Self::Generated);
        }
        // An env file names a key after its service. In code, `sort_key` and
        // `cacheKey` are places.
        (last == "KEY" && !matches!(kind, "" | "PUBLIC")).then_some(Self::Key)
    }
}

/// Splits the last word off a name, whichever way it joins words: `API_KEY`,
/// `x-api-key`, `apiKey`, `APIKey`. A trailing number is not a word.
fn last_word(name: &str) -> (&str, &str) {
    let name = name.trim_end_matches(|c: char| !c.is_ascii_alphabetic());
    let lower = run::start(name, name.len(), |byte| byte.is_ascii_lowercase());
    let capital = run::start(name, lower, |byte| byte.is_ascii_uppercase());
    let start = if lower == name.len() {
        capital
    } else {
        lower - usize::from(capital < lower)
    };
    name.split_at(start)
}

/// The sensitive value behind the `=` or `:` at `at`.
pub(crate) fn value(line: &str, at: usize) -> Option<Match> {
    if line[at..].starts_with("://") {
        return url_password(line, at + 3);
    }
    let behind = separator_end(line, at)?;
    let (name, joined) = name_before(line, at)?;
    let kind = Name::of(name)?;
    let quote = line.as_bytes().get(behind).filter(|byte| is_quote(byte));
    // A quoted `password=` is a name without a value.
    if joined && quote.is_some() && run::before(line, at - name.len()).as_ref() == quote {
        return None;
    }
    let mut value = Value::at(line, behind);
    if kind == Name::Amount {
        return value.is_number(line).then(|| Match {
            range: value.range,
            kind: Kind::Money,
        });
    }
    // `NAME=value` in a shell or an env file can only be a value.
    let joined = joined && line.as_bytes()[at] == b'=' && value.start == behind;
    let environment = joined && !name.bytes().any(|byte| byte.is_ascii_lowercase());
    if environment {
        value.take_rest_of_line(line, at - name.len());
    }
    let range = match kind {
        Name::Authorization => value.credentials(line)?,
        // `MAX_TOKEN=4096` counts tokens.
        _ if environment
            && kind != Name::Key
            && value.is_literal(line)
            && (kind == Name::Password || !value.is_number(line)) =>
        {
            value.with_ending(line)
        }
        _ if value.is_secret(line, kind, joined) => value.with_ending(line),
        _ => return None,
    };
    Some(Match {
        range,
        kind: Kind::Credential,
    })
}

/// The value behind the option that starts at `at`: `--token abc123`.
pub(crate) fn flag_value(line: &str, at: usize) -> Option<Range<usize>> {
    let name = line[at..].strip_prefix("--")?;
    let name = &name[..run::end(name, 0, run::url_safe)];
    let kind = Name::of(name)?;
    let end = at + 2 + name.len();
    let value = line[end..].starts_with(' ').then(|| Value::at(line, end))?;
    value.is_secret(line, kind, true).then_some(value.range)
}

/// The password in `scheme://user:password@host`, from behind the slashes.
fn url_password(line: &str, start: usize) -> Option<Match> {
    let end = run::end(line, start, |byte| {
        !byte.is_ascii_whitespace() && !b"/?#\"'`<>()".contains(&byte)
    });
    let (login, _) = line[start..end].rsplit_once('@')?;
    let (user, password) = login.split_once(':')?;
    let start = start + user.len() + 1;
    (!password.is_empty() && !is_placeholder(password)).then(|| Match {
        range: start..start + password.len(),
        kind: Kind::Credential,
    })
}

/// Behind the separator at `at`: `=`, `:`, `=>` or `:=`. A comparison or a
/// path separates no name from a value.
fn separator_end(line: &str, at: usize) -> Option<usize> {
    let separator = &line[at..];
    if separator.starts_with("==") || separator.starts_with("::") {
        return None;
    }
    if run::before(line, at).is_some_and(|byte| b"=!<>:~+".contains(&byte)) {
        return None;
    }
    let long = separator.starts_with("=>") || separator.starts_with(":=");
    Some(at + if long { 2 } else { 1 })
}

/// The name before the separator at `at` and whether the two touch. The name
/// may be quoted or an index: `"apiKey":`, `headers["X-Api-Key"] =`.
fn name_before(line: &str, at: usize) -> Option<(&str, bool)> {
    let mut end = run::start(line, at, |byte| byte == b' ');
    end -= usize::from(run::before(line, end) == Some(b']'));
    if run::before(line, end).as_ref().is_some_and(is_quote) {
        end -= 1;
        // JSON inside a string.
        end -= usize::from(run::before(line, end) == Some(b'\\'));
    }
    let mut start = run::start(line, end, |byte| run::url_safe(byte) || byte == b'.');
    // People write `API key: …`.
    if line[start..end].eq_ignore_ascii_case("key") && run::before(line, start) == Some(b' ') {
        start = run::start(line, start - 1, run::url_safe);
    }
    // `${TOKEN:?message}` is a shell's own syntax.
    let expansion = line[..start].ends_with("${");
    (start < end && !expansion).then(|| (&line[start..end], end == at))
}

fn is_quote(byte: &u8) -> bool {
    matches!(byte, b'"' | b'\'' | b'`')
}

struct Value {
    /// Where it starts, its quote included.
    start: usize,
    /// The value itself, without quotes.
    range: Range<usize>,
    quoted: bool,
}

impl Value {
    fn at(line: &str, behind: usize) -> Self {
        let bytes = line.as_bytes();
        let start = run::end(line, behind, |byte| byte == b' ');
        let escaped = bytes.get(start) == Some(&b'\\');
        let open = start + usize::from(escaped);
        let quote = bytes.get(open).copied();
        let Some(quote) = quote.filter(is_quote) else {
            // Bytes of longer characters stay together, so no part shows.
            let end = run::end(line, start, |byte| {
                !byte.is_ascii_whitespace() && !b",;&|\"'`()[]{}<>\\".contains(&byte)
            });
            let text = &line[start..end];
            // `sk_live_...` stands for a key. Any other dot ends a sentence.
            let text = if text.ends_with("...") {
                text
            } else {
                text.trim_end_matches(['.', ':'])
            };
            return Self {
                start,
                range: start..start + text.len(),
                quoted: false,
            };
        };
        let mut end = open + 1;
        while let Some(byte) = bytes.get(end).filter(|byte| **byte != quote) {
            if escaped && *byte == b'\\' {
                break;
            }
            end += if *byte == b'\\' { 2 } else { 1 };
        }
        // An escape may be cut off at the end of the line.
        let end = line.ceil_char_boundary(end.min(line.len()));
        Self {
            start,
            range: open + 1..end,
            quoted: true,
        }
    }

    /// Alone on its line, as in an env file, an assignment that starts at
    /// `name` gives the value all that is left, whatever characters it has.
    /// Only a comment may follow.
    fn take_rest_of_line(&mut self, line: &str, name: usize) {
        let before = line[..name].trim_matches(['+', '-', ' ', '\t']);
        let rest = &line[self.start..];
        let (value, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let after = after.trim_start();
        let alone = before.is_empty() && (after.is_empty() || after.starts_with('#'));
        if alone && !self.quoted {
            self.range = self.start..self.start + value.len();
        }
    }

    /// The value of a secret with what sticks to its end, so that no part of
    /// `hunter2&3` shows. What starts another name, a tag or a call is not
    /// the value's: `token=abc123&lang=en`, `hunter2</b>`.
    fn with_ending(&self, line: &str) -> Range<usize> {
        let end = run::end(line, self.range.end, |byte| {
            !byte.is_ascii_whitespace() && !b"=:<>([{\\\"'`".contains(&byte)
        });
        let next = line.as_bytes().get(end);
        if next.is_some_and(|byte| b"=:([{".contains(byte)) {
            return self.range.clone();
        }
        let ending = &line[self.range.end..end];
        // Punctuation goes with the text around the value.
        let ending = ending.trim_end_matches(|c: char| c.is_ascii_punctuation());
        self.range.start..self.range.end + ending.len()
    }

    fn text<'a>(&self, line: &'a str) -> &'a str {
        &line[self.range.clone()]
    }

    /// Whether an unquoted value is code: `getToken(…)`, `Vec<u8>`,
    /// `keys::Signing`, `form.password2.data`. In `hunter2</b>`, a tag ends.
    fn is_code(&self, line: &str) -> bool {
        let text = self.text(line);
        let after = &line[self.range.end..];
        let opens = after.starts_with(['(', '<', '[', '{']) && !after.starts_with("</");
        let brackets = text.contains(['(', '<', '[', '{']) && text.ends_with([')', '>', ']', '}']);
        !self.quoted
            && (opens
                || brackets
                || text.contains("::")
                || is_member_access(text.split('=').next().unwrap_or(text)))
    }

    /// `4096`, `0x1f`, `22528u16`.
    fn is_number(&self, line: &str) -> bool {
        let text = self.text(line);
        let types = ["u8", "u16", "u32", "u64", "i32", "i64"];
        let typed = types.iter().find_map(|name| text.strip_suffix(*name));
        typed.unwrap_or(text).parse::<f64>().is_ok() || text.starts_with("0x")
    }

    /// Whether this is a value and not something that stands for one or says
    /// where it is: `$TOKEN`, `~/.ssh/token`, `op://vault/token`.
    fn is_literal(&self, line: &str) -> bool {
        let text = self.text(line);
        let place = text.contains("://") || text.starts_with(['/', '~', '.']) && !is_random(text);
        !text.is_empty() && !place && !is_placeholder(text) && !self.is_code(line)
    }

    /// Whether this looks like a secret. `joined`: the value touches its
    /// name, as in `token=abc123`, where code puts no type.
    fn is_secret(&self, line: &str, name: Name, joined: bool) -> bool {
        let text = self.text(line);
        let sentence = text.contains(|c: char| c.is_ascii_whitespace());
        // `*mut c_char`, `?string`, `!password1`.
        let operator = !self.quoted && text.starts_with(['*', '!', '@', '?']);
        if sentence || operator || !self.is_literal(line) {
            return false;
        }
        let digits = text.bytes().filter(u8::is_ascii_digit).count();
        match name {
            // A code may be all digits, but so are constants.
            Name::Password if self.is_number(line) => (joined || self.quoted) && digits >= 4,
            Name::Password if !joined && !self.quoted && is_type(text) => false,
            Name::Password => {
                // Behind a type, a symbol belongs to the code: `String?`.
                let inner = &text.as_bytes()[..text.len() - usize::from(!self.quoted)];
                let symbol = |byte: &u8| byte.is_ascii_punctuation() && !b"-_./:".contains(byte);
                text.len() >= 4 && (digits > 0 || inner.iter().any(symbol))
            }
            _ if self.is_number(line) => false,
            Name::Key => is_random(text),
            // Two digits or fewer number a variable: `token=token1`.
            _ => is_random(text) || joined && digits > 2 && text.len() >= 6,
        }
    }

    /// The credentials of an `Authorization` header: the word behind the
    /// scheme, or the only word.
    fn credentials(&self, line: &str) -> Option<Range<usize>> {
        let word = |start| start..token::end_behind_scheme(line, start);
        let first = word(self.range.start);
        let second = word(run::end(line, first.end, |byte| byte == b' '));
        // `Basic` goes before base64, which may have no digit.
        let basic = line[first.clone()].eq_ignore_ascii_case("basic");
        let is_credential = |range: &Range<usize>| {
            let text = &line[range.clone()];
            let digit = text.bytes().any(|byte| byte.is_ascii_digit());
            let encoded = text
                .as_bytes()
                .windows(2)
                .any(|pair| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase());
            text.len() >= 8
                && (digit || basic && encoded || is_random(text))
                && !text.contains("://")
                && !line[range.end..].starts_with('(')
        };
        [second, first].into_iter().find(is_credential)
    }
}

/// `self.token2`, `form.password1.data`: names joined by dots.
fn is_member_access(text: &str) -> bool {
    let is_name = |part: &str| {
        part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && part.bytes().all(run::word)
    };
    text.contains('.') && text.split('.').all(is_name)
}

/// `Uint8Array`, `WIN32_ERROR`, `__u32`: more than one capital or none first.
fn is_type(text: &str) -> bool {
    let capitals = text.bytes().filter(u8::is_ascii_uppercase).count();
    text.bytes().all(run::word) && (text.starts_with('_') || capitals > 1)
}

/// Whether `text` stands for a value: `$TOKEN`, `<token>`, `{{ token }}`,
/// `your-api-key`, `xxxx`, `None`.
fn is_placeholder(text: &str) -> bool {
    const WORDS: &[&str] = &[
        "none",
        "null",
        "nil",
        "undefined",
        "true",
        "false",
        "string",
        "value",
        "token",
        "secret",
        "key",
        "password",
        "pass",
        "changeme",
        "redacted",
    ];
    let first = text.chars().next();
    // `value6` and `token1` are variables.
    let digits = run::start(text, text.len(), |byte| byte.is_ascii_digit());
    let word = if text.len() - digits > 2 {
        text
    } else {
        &text[..digits]
    };
    text.starts_with(['$', '<', '{', '%', '[', '…', '•'])
        || text.contains("${")
        || text.contains("...")
        || text.chars().all(|c| Some(c) == first)
        || text
            .get(..4)
            .is_some_and(|start| start.eq_ignore_ascii_case("your"))
        || WORDS.iter().any(|known| word.eq_ignore_ascii_case(known))
}

/// Whether `text` reads as generated and not as words, a version or a date.
fn is_random(text: &str) -> bool {
    let groups = |part: &str, wanted: fn(&u8) -> bool| {
        let bytes = part.as_bytes();
        let starts = bytes.iter().enumerate();
        starts
            .filter(|(at, byte)| wanted(byte) && (*at == 0 || !wanted(&bytes[at - 1])))
            .count()
    };
    let count =
        |part: &str, wanted: fn(&u8) -> bool| part.as_bytes().iter().filter(|b| wanted(b)).count();
    let (digit, lower, upper): (fn(&u8) -> bool, fn(&u8) -> bool, fn(&u8) -> bool) = (
        u8::is_ascii_digit,
        u8::is_ascii_lowercase,
        u8::is_ascii_uppercase,
    );
    // Digits between letters more than once: `9f8e7d6c`, `abc123def456`.
    // One group of digits still counts in a long part of one case.
    let scattered = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| {
            let digits = count(part, digit);
            let one_case = count(part, lower) == 0 || count(part, upper) == 0;
            digits > 0
                && digits < part.len()
                && (part.len() >= 6 && groups(part, digit) > 1 || part.len() >= 16 && one_case)
        });
    // Words in a name have longer runs of small letters: `Ed25519PrivateKey`.
    let mixed = text.len() >= 16
        && [digit, lower, upper]
            .iter()
            .all(|wanted| count(text, *wanted) > 0)
        && count(text, lower) * 2 <= groups(text, lower) * 5;
    // Names, versions and paths have no such signs: `7*&_x0(3k=5v!`.
    let signs = text.len() >= 16
        && groups(text, digit) > 2
        && count(text, |byte| b"!@#$%^&*(=+)".contains(byte)) > 2;
    text.len() >= 8 && (scattered || mixed || signs)
}
