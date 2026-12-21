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
/// Workspace member directory for resolving outbound `@Name` mentions.
const DIRECTORY_TTL_MS: i64 = 15 * 60 * 1000;
const DIRECTORY_CACHE: usize = 256;
const DIRECTORY_MAX_PAGES: usize = 10;
/// Bounded: cleared whole when it fills.
const NAME_CACHE: usize = 4096;
/// A message with more distinct mentions than this resolves the rest as
/// "someone", so one message never fans out into many Slack calls.
const LOOKUPS: usize = 20;

type NameKey = (String, char, String);
type DirectoryEntry = (String, String); // (lowercased alias, user_id)
static NAMES: Mutex<Option<HashMap<NameKey, (Option<String>, i64)>>> = Mutex::new(None);
static DIRECTORIES: Mutex<Option<HashMap<String, (Vec<DirectoryEntry>, i64)>>> = Mutex::new(None);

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

/// Record a known Slack user's display name in the in-memory cache so outbound
/// `@Name` resolution can still resolve recently seen people if `users.list` fails.
pub(super) fn remember_user(team: &str, user_id: &str, name: &str) {
    let now = chrono::Utc::now().timestamp_millis();
    remember(
        (team.to_owned(), '@', user_id.to_owned()),
        Some(name.to_owned()),
        now,
    );
}

fn cached_directory(team: &str, now: i64) -> Option<Vec<DirectoryEntry>> {
    let dirs = DIRECTORIES.lock().ok()?;
    let (entries, at) = dirs.as_ref()?.get(team)?;
    (now - at < DIRECTORY_TTL_MS).then(|| entries.clone())
}

fn remember_directory(team: String, entries: Vec<DirectoryEntry>, now: i64) {
    if let Ok(mut dirs) = DIRECTORIES.lock() {
        let dirs = dirs.get_or_insert_with(HashMap::new);
        if dirs.len() >= DIRECTORY_CACHE {
            dirs.clear();
        }
        dirs.insert(team, (entries, now));
    }
}

fn fallback_directory_from_names(team: &str, now: i64) -> Vec<DirectoryEntry> {
    let Ok(names) = NAMES.lock() else {
        return Vec::new();
    };
    let Some(map) = names.as_ref() else {
        return Vec::new();
    };
    let mut members: Vec<(String, Vec<String>)> = Vec::new();
    for ((t, kind, user_id), (name, at)) in map {
        if t == team
            && *kind == '@'
            && now - at < NAME_TTL_MS
            && let Some(name) = name
        {
            members.push((user_id.clone(), vec![name.clone()]));
        }
    }
    build_directory_entries(&members)
}

/// Build a deduplicated, longest-first `(lowercase_alias, user_id)` lookup table.
/// Ambiguous aliases shared by two active people are dropped so we never tag the
/// wrong person.
fn build_directory_entries(members: &[(String, Vec<String>)]) -> Vec<DirectoryEntry> {
    let mut full: HashMap<String, Option<String>> = HashMap::new();
    let mut first_names: HashMap<String, Option<String>> = HashMap::new();
    let record = |map: &mut HashMap<String, Option<String>>, alias: String, user_id: &str| {
        if alias.is_empty() {
            return;
        }
        map.entry(alias)
            .and_modify(|existing| {
                if existing.as_deref() != Some(user_id) {
                    *existing = None;
                }
            })
            .or_insert_with(|| Some(user_id.to_owned()));
    };

    for (user_id, raw_aliases) in members {
        for raw in raw_aliases {
            let clean = raw.trim();
            if clean.is_empty() {
                continue;
            }
            let lower = clean.to_lowercase();
            record(&mut full, lower.clone(), user_id);
            if let Some(first) = lower.split_whitespace().next()
                && first.len() != lower.len()
                && first.chars().count() >= 2
            {
                record(&mut first_names, first.to_owned(), user_id);
            }
        }
    }

    let mut entries: Vec<DirectoryEntry> = Vec::new();
    for (alias, user_id) in &full {
        if let Some(uid) = user_id {
            entries.push((alias.clone(), uid.clone()));
        }
    }
    for (alias, user_id) in first_names {
        if !full.contains_key(&alias)
            && let Some(uid) = user_id
        {
            entries.push((alias, uid));
        }
    }
    // Longest alias first so `@Diogo Costa` matches before `@Diogo`.
    entries.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    entries
}

fn directory_from_slack_members(members: &[serde_json::Value]) -> Vec<DirectoryEntry> {
    let mut rows: Vec<(String, Vec<String>)> = Vec::new();
    for user in members {
        if user["deleted"].as_bool().unwrap_or(false)
            || user["is_bot"].as_bool().unwrap_or(false)
            || user["is_app_user"].as_bool().unwrap_or(false)
        {
            continue;
        }
        let Some(uid) = user["id"].as_str() else {
            continue;
        };
        if uid == "USLACKBOT" || !id(uid) {
            continue;
        }
        let mut aliases = Vec::new();
        for candidate in [
            user["profile"]["display_name_normalized"].as_str(),
            user["profile"]["display_name"].as_str(),
            user["profile"]["real_name_normalized"].as_str(),
            user["profile"]["real_name"].as_str(),
            user["real_name"].as_str(),
            user["name"].as_str(),
        ]
        .into_iter()
        .flatten()
        {
            let trimmed = candidate.trim();
            if !trimmed.is_empty() {
                aliases.push(trimmed.to_owned());
            }
        }
        if !aliases.is_empty() {
            rows.push((uid.to_owned(), aliases));
        }
    }
    build_directory_entries(&rows)
}

fn match_alias_prefix(rest: &str, alias_lower: &str) -> Option<usize> {
    let mut rest_indices = rest.char_indices();
    let mut alias_chars = alias_lower.chars();
    let mut end = 0;
    while let Some(expected) = alias_chars.next() {
        let (_, ch) = rest_indices.next()?;
        let mut lowered = ch.to_lowercase();
        let first = lowered.next()?;
        if first != expected {
            return None;
        }
        for extra in lowered {
            if alias_chars.next()? != extra {
                return None;
            }
        }
        end = match rest_indices.clone().next() {
            Some((next_idx, _)) => next_idx,
            None => rest.len(),
        };
    }
    if let Some((_, next_ch)) = rest_indices.next()
        && (next_ch.is_alphanumeric() || next_ch == '_')
    {
        return None;
    }
    Some(end)
}

/// Replace `@Name` mentions in outbound text with Slack's `<@USER_ID>` syntax,
/// skipping fenced code blocks, inline code spans, email addresses, and
/// existing `<…>` Slack tokens.
fn replace_mentions(text: &str, directory: &[DirectoryEntry]) -> String {
    if directory.is_empty() || !text.contains('@') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    for (line_idx, line) in text.split_inclusive('\n').enumerate() {
        let _ = line_idx;
        let trimmed = line.trim_start();
        if let Some(marker) = fence {
            out.push_str(line);
            let stripped = trimmed.trim_end_matches(['\r', '\n']);
            if stripped.starts_with(marker)
                && stripped
                    .trim_end()
                    .trim_end_matches(marker.as_bytes()[0] as char)
                    .is_empty()
            {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let marker_byte = trimmed.as_bytes()[0];
            let len = trimmed.bytes().take_while(|b| *b == marker_byte).count();
            fence = Some(&trimmed[..len]);
            out.push_str(line);
            continue;
        }
        replace_mentions_in_line(line, directory, &mut out);
    }
    out
}

fn replace_mentions_in_line(line: &str, directory: &[DirectoryEntry], out: &mut String) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut prev_char: Option<char> = None;
    while i < line.len() {
        let ch = line[i..].chars().next().expect("valid char boundary");
        // Skip inline code spans (`...` or ``...``).
        if ch == '`' {
            let ticks = bytes[i..].iter().take_while(|b| **b == b'`').count();
            let delim = &line[i..i + ticks];
            if let Some(close_rel) = line[i + ticks..].find(delim) {
                let end = i + ticks + close_rel + ticks;
                out.push_str(&line[i..end]);
                prev_char = Some('`');
                i = end;
                continue;
            }
        }
        // Skip existing `<...>` Slack tokens (mentions, links, etc.).
        if ch == '<'
            && let Some(close_rel) = line[i + 1..].find('>')
        {
            let inner = &line[i + 1..i + 1 + close_rel];
            if inner.starts_with('@')
                || inner.starts_with('#')
                || inner.starts_with('!')
                || inner.starts_with("http://")
                || inner.starts_with("https://")
                || inner.starts_with("mailto:")
            {
                let end = i + 1 + close_rel + 1;
                out.push_str(&line[i..end]);
                prev_char = Some('>');
                i = end;
                continue;
            }
        }
        if ch == '@' {
            let boundary_ok = prev_char
                .is_none_or(|p| !p.is_alphanumeric() && !matches!(p, '_' | '.' | '-' | '+'));
            if boundary_ok {
                let rest = &line[i + 1..];
                if let Some((uid, matched_len)) = directory.iter().find_map(|(alias, uid)| {
                    match_alias_prefix(rest, alias).map(|len| (uid.as_str(), len))
                }) {
                    out.push_str("<@");
                    out.push_str(uid);
                    out.push('>');
                    prev_char = Some('>');
                    i += 1 + matched_len;
                    continue;
                }
            }
        }
        out.push(ch);
        prev_char = Some(ch);
        i += ch.len_utf8();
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

    /// Resolve `@DisplayName` / `@username` mentions in outbound agent text to
    /// Slack's `<@USER_ID>` syntax using a cached workspace member directory.
    pub(super) async fn resolve_mentions(&self, token: &str, team: &str, text: &str) -> String {
        if !text.contains('@') {
            return text.to_owned();
        }
        let now = chrono::Utc::now().timestamp_millis();
        let directory = match cached_directory(team, now) {
            Some(entries) => entries,
            None => {
                let fetched = self.fetch_member_directory(token).await;
                let entries = match fetched {
                    Some(entries) => {
                        remember_directory(team.to_owned(), entries.clone(), now);
                        entries
                    }
                    None => fallback_directory_from_names(team, now),
                };
                entries
            }
        };
        replace_mentions(text, &directory)
    }

    async fn fetch_member_directory(&self, token: &str) -> Option<Vec<DirectoryEntry>> {
        let mut all = Vec::new();
        let mut cursor = String::new();
        for _ in 0..DIRECTORY_MAX_PAGES {
            let mut params = json!({"limit": 200});
            if !cursor.is_empty() {
                params["cursor"] = json!(cursor);
            }
            let response = self.api(token, "users.list", params).await.ok()?;
            if let Some(members) = response["members"].as_array() {
                all.extend(members.iter().cloned());
            }
            let next = response["response_metadata"]["next_cursor"]
                .as_str()
                .unwrap_or("")
                .trim();
            if next.is_empty() {
                break;
            }
            cursor = next.to_owned();
        }
        Some(directory_from_slack_members(&all))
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

    #[test]
    fn outbound_mentions_resolve_names_and_skip_code_emails_and_ambiguous_first_names() {
        let dir = directory_from_slack_members(&[
            json!({
                "id": "U01DIOGO",
                "name": "diogo",
                "real_name": "Diogo Costa",
                "profile": { "display_name": "Diogo Costa" }
            }),
            json!({
                "id": "U02VOLODYMYR",
                "name": "volodymyr",
                "real_name": "Volodymyr K.",
                "profile": { "display_name": "Volodymyr" }
            }),
            json!({
                "id": "U03TOMAZ",
                "name": "tomaz",
                "real_name": "Tomaž",
                "profile": { "display_name": "Tomaž" }
            }),
            json!({
                "id": "U04ALEX1",
                "name": "alex.r",
                "real_name": "Alex Rivera",
                "profile": { "display_name": "Alex Rivera" }
            }),
            json!({
                "id": "U05ALEX2",
                "name": "alex.c",
                "real_name": "Alex Chen",
                "profile": { "display_name": "Alex Chen" }
            }),
            json!({
                "id": "U06BOT",
                "name": "wiz",
                "is_bot": true,
                "profile": { "display_name": "Wiz" }
            }),
            json!({
                "id": "U07GONE",
                "name": "former",
                "deleted": true,
                "profile": { "display_name": "Former" }
            }),
        ]);

        let input = concat!(
            "thing @Volodymyr / @Diogo Costa hit — also @tomaž and @Diogo Costa's fix.\n",
            "Ambiguous @Alex stays plain, but @Alex Rivera and @Alex Chen resolve.\n",
            "Skip emails diogo@example.com, inline `@Volodymyr`, bot @Wiz, deleted @Former, and existing <@U01DIOGO>.\n",
            "```ts\n",
            "// @Diogo Costa inside code fence\n",
            "```\n",
            "After fence: @diogo!"
        );
        let resolved = replace_mentions(input, &dir);
        assert_eq!(
            resolved,
            concat!(
                "thing <@U02VOLODYMYR> / <@U01DIOGO> hit — also <@U03TOMAZ> and <@U01DIOGO>'s fix.\n",
                "Ambiguous @Alex stays plain, but <@U04ALEX1> and <@U05ALEX2> resolve.\n",
                "Skip emails diogo@example.com, inline `@Volodymyr`, bot @Wiz, deleted @Former, and existing <@U01DIOGO>.\n",
                "```ts\n",
                "// @Diogo Costa inside code fence\n",
                "```\n",
                "After fence: <@U01DIOGO>!"
            )
        );
    }
}
