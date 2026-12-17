//! Who a Slack message is addressed to, and its mentions as people read them.
//!
//! Slack sends mentions as ids (`<@U0…>`, `<#C0…|name>`, `<!subteam^S0…>`).
//! A thread reply that mentions someone and not Zuse is a message between
//! people: it never starts a turn. Before a message becomes chat text (the
//! transcript and what the agent reads), its ids become names (`@shashank`,
//! `#engineering`), and a raw id never leaks: an unknown person reads as
//! `@someone`.
use super::Slack;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Mutex;

/// A name lookup is cached this long; people rarely rename.
const NAME_TTL_MS: i64 = 60 * 60 * 1000;
/// Bounded: cleared whole when it fills.
const NAME_CACHE: usize = 4096;
/// A message with more distinct mentions than this resolves the rest as
/// "someone", so one message never fans out into many Slack calls.
const LOOKUPS: usize = 20;

type NameKey = (String, char, String);
static NAMES: Mutex<Option<HashMap<NameKey, (Option<String>, i64)>>> = Mutex::new(None);

/// One mention in Slack's message format.
#[derive(Debug, PartialEq, Eq)]
enum Mention<'a> {
    /// `<@U…>` or `<@U…|label>`.
    User(&'a str),
    /// `<#C…>` or `<#C…|name>`.
    Channel(&'a str, Option<&'a str>),
    /// `<!subteam^S…>` or `<!subteam^S…|@group>`.
    Group(Option<&'a str>),
    /// `<!here>`, `<!channel>`, `<!everyone>`.
    Broadcast(&'a str),
}

fn id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The mention a `<…>` span holds, if it is one.
fn mention(inner: &str) -> Option<Mention<'_>> {
    let (target, label) = match inner.split_once('|') {
        Some((target, label)) => (target, Some(label).filter(|l| !l.trim().is_empty())),
        None => (inner, None),
    };
    if let Some(user) = target.strip_prefix('@') {
        return id(user).then_some(Mention::User(user));
    }
    if let Some(channel) = target.strip_prefix('#') {
        return id(channel).then_some(Mention::Channel(channel, label));
    }
    if let Some(group) = target.strip_prefix("!subteam^") {
        return id(group).then_some(Mention::Group(label));
    }
    match target {
        "!here" | "!channel" | "!everyone" => Some(Mention::Broadcast(&target[1..])),
        _ => None,
    }
}

/// Every `<…>` span in `text`, with its byte range.
fn spans(text: &str) -> impl Iterator<Item = (usize, usize, &str)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let mut start = at + text[at..].find('<')?;
        let end = start + text[start..].find('>')?;
        // A stray `<` before a mention: the span is the innermost one.
        start += text[start..end].rfind('<').unwrap_or(0);
        at = end + 1;
        Some((start, end + 1, &text[start + 1..end]))
    })
}

/// A thread reply that mentions a person, bot or group but not Zuse is a
/// message between people, not a request. A reply that mentions no one, or
/// Zuse along with others, is for Zuse.
pub(super) fn addressed_to_others(text: &str, bot: &str) -> bool {
    let mut others = false;
    for (_, _, inner) in spans(text) {
        match mention(inner) {
            Some(Mention::User(user)) if user == bot => return false,
            Some(Mention::User(_) | Mention::Group(_)) => others = true,
            _ => {}
        }
    }
    others
}

/// `text` with every mention as people read it; `name` gives a person's or
/// channel's name (`'@'` or `'#'` with its id), `None` when unknown.
fn render(text: &str, mut name: impl FnMut(char, &str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (start, end, inner) in spans(text) {
        let Some(found) = mention(inner) else {
            continue;
        };
        out.push_str(&text[at..start]);
        at = end;
        match found {
            Mention::User(user) => {
                out.push('@');
                out.push_str(&name('@', user).unwrap_or_else(|| "someone".into()));
            }
            Mention::Channel(channel, label) => {
                out.push('#');
                out.push_str(
                    &label
                        .map(str::to_owned)
                        .or_else(|| name('#', channel))
                        .unwrap_or_else(|| "channel".into()),
                );
            }
            Mention::Group(label) => {
                let label = label.unwrap_or("@group");
                if !label.starts_with('@') {
                    out.push('@');
                }
                out.push_str(label);
            }
            Mention::Broadcast(who) => {
                out.push('@');
                out.push_str(who);
            }
        }
    }
    out.push_str(&text[at..]);
    out
}

fn cached(key: &NameKey, now: i64) -> Option<Option<String>> {
    let names = NAMES.lock().ok()?;
    let (name, at) = names.as_ref()?.get(key)?;
    (now - at < NAME_TTL_MS).then(|| name.clone())
}

fn remember(key: NameKey, name: Option<String>, now: i64) {
    if let Ok(mut names) = NAMES.lock() {
        let names = names.get_or_insert_with(HashMap::new);
        if names.len() >= NAME_CACHE {
            names.clear();
        }
        names.insert(key, (name, now));
    }
}

impl Slack {
    /// `text` with its mentions as people read them, for chat text and the
    /// agent. Names come from Slack (`users:read`, `channels:read`), cached;
    /// a failed lookup reads as "someone", never the raw id.
    pub(super) async fn readable(&self, token: &str, team: &str, text: &str) -> String {
        let now = chrono::Utc::now().timestamp_millis();
        let mut wanted: Vec<(char, String)> = vec![];
        for (_, _, inner) in spans(text) {
            let key = match mention(inner) {
                Some(Mention::User(user)) => ('@', user.to_owned()),
                Some(Mention::Channel(channel, None)) => ('#', channel.to_owned()),
                _ => continue,
            };
            if !wanted.contains(&key) {
                wanted.push(key);
            }
        }
        let mut names: HashMap<(char, String), Option<String>> = HashMap::new();
        let mut lookups = 0;
        for (kind, id) in wanted {
            let key = (team.to_owned(), kind, id.clone());
            let name = match cached(&key, now) {
                Some(name) => name,
                None if lookups < LOOKUPS => {
                    lookups += 1;
                    let name = match kind {
                        '@' => self
                            .api(token, "users.info", json!({"user":id}))
                            .await
                            .ok()
                            .and_then(|v| super::links::display_name(&v["user"])),
                        _ => self
                            .api(token, "conversations.info", json!({"channel":id}))
                            .await
                            .ok()
                            .and_then(|v| v["channel"]["name"].as_str().map(str::to_owned)),
                    };
                    remember(key, name.clone(), now);
                    name
                }
                None => None,
            };
            names.insert((kind, id), name);
        }
        render(text, |kind, id| {
            names.get(&(kind, id.to_owned())).cloned().flatten()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_that_mentions_someone_else_is_between_people() {
        let bot = "U_ZUSE";
        assert!(addressed_to_others("<@U0CH5P4HC5C> brooooo", bot));
        assert!(addressed_to_others("cc <!subteam^S01|@oncall>", bot));
        assert!(addressed_to_others("<@U_BOT2|helper> run it", bot));
        // No mention: the conversation continues with Zuse.
        assert!(!addressed_to_others("also update the docs", bot));
        // Zuse along with others: for Zuse.
        assert!(!addressed_to_others("<@U_ZUSE> ask <@U_SAM> too", bot));
        assert!(!addressed_to_others("<@U_SAM> fyi <@U_ZUSE>", bot));
        // Channels, links and broadcasts don't address a person.
        assert!(!addressed_to_others(
            "see <#C01|eng> and <https://x.test|x>",
            bot
        ));
        assert!(!addressed_to_others("<!here> deploy is out", bot));
    }

    #[test]
    fn mentions_read_as_names_and_never_leak_an_id() {
        let names = |kind: char, id: &str| match (kind, id) {
            ('@', "U0CH5P4HC5C") => Some("shashank".to_owned()),
            ('#', "C02") => Some("ops".to_owned()),
            _ => None,
        };
        assert_eq!(render("<@U0CH5P4HC5C> brooooo", names), "@shashank brooooo");
        assert_eq!(
            render("ask <@U_GONE> in <#C01|engineering> or <#C02>", names),
            "ask @someone in #engineering or #ops"
        );
        assert_eq!(render("<#C09> now", names), "#channel now");
        assert_eq!(
            render("<!subteam^S01|@oncall> <!subteam^S02> <!here>", names),
            "@oncall @group @here"
        );
        // Links and stray brackets are left as they are.
        assert_eq!(
            render("<https://x.test|docs> a < b > c", names),
            "<https://x.test|docs> a < b > c"
        );
        assert!(!render("<@U0CH5P4HC5C|old-label>", names).contains("U0CH"));
        assert_eq!(
            render("if a < <@U0CH5P4HC5C> ok", names),
            "if a < @shashank ok"
        );
    }
}
