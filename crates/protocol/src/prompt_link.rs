//! Prompt links: a link that opens Zuse with a message already written.
//!
//! `zuse://new?prompt=…` opens the app. `https://code.zuse.sh/app/#new?prompt=…`
//! opens the web client, which hands the part after `#` to [`PromptLink::parse`]
//! as a `zuse://` link. It is a fragment so the prompt never reaches a server
//! or a server's limit on address length.
//!
//! A link can come from a stranger, so this module decides what one may say:
//! a prompt without characters a reader can't see, and optionally `repo`,
//! `agent` and `model`. Every other parameter is ignored. Nothing here sends
//! a message or names an access level, a branch or a worktree.
use crate::HarnessId;
use crate::file_mentions::mention_display_text;
use crate::presentation::repository_key;
use serde::Serialize;
use url::Url;

/// The longest prompt a link may carry, counted before anything is removed.
pub const MAX_PROMPT_CHARS: usize = 8_000;
/// Longer agent and model names are not names; they are ignored.
const MAX_NAME_CHARS: usize = 100;
const WEB_APP: &str = "https://code.zuse.sh/app/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptLink {
    pub prompt: String,
    /// How many characters were removed because a reader can't see them.
    pub hidden_characters: usize,
    pub repository: Option<LinkedRepository>,
    pub agent: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedRepository {
    /// [`repository_key`], for finding the project that is a checkout of it.
    pub key: String,
    /// `owner/repo` on GitHub, `host/owner/repo` elsewhere.
    pub name: String,
    /// Always `https://`.
    pub clone_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PromptLinkError {
    NoPrompt,
    TooLong,
    /// Every character was one a reader can't see.
    OnlyHidden,
    UnreadableRepository,
}

impl PromptLink {
    /// A link that carries `prompt`. References to this computer's files,
    /// skills and chats read as their names.
    pub fn new(prompt: &str) -> Result<Self, PromptLinkError> {
        if prompt.chars().nth(MAX_PROMPT_CHARS).is_some() {
            return Err(PromptLinkError::TooLong);
        }
        let (visible, hidden_characters) = visible_text(prompt);
        let prompt = plain_references(&visible).trim().to_owned();
        if prompt.is_empty() {
            return Err(if hidden_characters > 0 {
                PromptLinkError::OnlyHidden
            } else {
                PromptLinkError::NoPrompt
            });
        }
        Ok(Self {
            prompt,
            hidden_characters,
            repository: None,
            agent: None,
            model: None,
        })
    }

    /// Reads a `zuse://new?…` link; `None` when `link` is another kind.
    pub fn parse(link: &str) -> Option<Result<Self, PromptLinkError>> {
        let url = Url::parse(link).ok()?;
        (url.scheme() == "zuse"
            && url.host_str() == Some("new")
            && matches!(url.path(), "" | "/")
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none())
        .then(|| Self::read(&url))
    }

    fn read(url: &Url) -> Result<Self, PromptLinkError> {
        let value = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        let mut link = Self::new(&value("prompt").unwrap_or_default())?;
        if let Some(repository) = value("repo").filter(|repo| !repo.trim().is_empty()) {
            link.repository = Some(
                LinkedRepository::read(&repository).ok_or(PromptLinkError::UnreadableRepository)?,
            );
        }
        link.agent = value("agent").as_deref().and_then(short_name);
        link.model = value("model").as_deref().and_then(short_name);
        Ok(link)
    }

    /// The address to share. It works for people without the app too, and in
    /// places such as GitHub that drop links with an app's own scheme.
    pub fn web_url(&self) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("prompt", &self.prompt);
        if let Some(repository) = &self.repository {
            let github = repository.key.starts_with("github.com/");
            let repo = if github {
                &repository.name
            } else {
                &repository.clone_url
            };
            query.append_pair("repo", repo);
        }
        for (name, value) in [("agent", &self.agent), ("model", &self.model)] {
            if let Some(value) = value {
                query.append_pair(name, value);
            }
        }
        format!("{WEB_APP}#new?{}", query.finish().replace('+', "%20"))
    }
}

impl LinkedRepository {
    /// `owner/repo` on GitHub, a web address, or a checkout's remote.
    pub fn read(value: &str) -> Option<Self> {
        let value = value.trim();
        let mut parts = value.split('/');
        let short = matches!(
            (parts.next(), parts.next(), parts.next()),
            (Some(owner), Some(_), None) if !owner.contains([':', '@'])
        );
        let key = if short {
            repository_key(&format!("github.com/{value}"))?
        } else {
            repository_key(value)?
        };
        let (host, _) = key.split_once('/')?;
        let host = host.strip_prefix("www.").unwrap_or(host);
        // The key is lowercase; the path keeps the spelling it was given.
        let path = value.split(['?', '#']).next()?.trim_end_matches('/');
        let depth = key.split('/').count() - 1;
        let mut segments: Vec<&str> = path.rsplit(['/', ':']).take(depth).collect();
        segments.reverse();
        if host == "github.com" {
            // A page inside the repository (`/tree/main`) names it too.
            segments.truncate(2);
        }
        let last = segments.pop()?;
        let end = last
            .len()
            .checked_sub(4)
            .filter(|end| last.is_char_boundary(*end) && last[*end..].eq_ignore_ascii_case(".git"));
        segments.push(&last[..end.unwrap_or(last.len())]);
        let readable = |segment: &&str| {
            !segment.is_empty()
                && !segment.starts_with(['.', '-'])
                && segment
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
        };
        if segments.len() < 2 || !segments.iter().all(readable) {
            return None;
        }
        let path = segments.join("/");
        Some(Self {
            key: format!("{host}/{}", path.to_ascii_lowercase()),
            name: if host == "github.com" {
                path.clone()
            } else {
                format!("{host}/{path}")
            },
            clone_url: format!("https://{host}/{path}.git"),
        })
    }
}

/// `text` without references: each reads as its name. One wrapped in another
/// would come out whole, so what is left can no longer be one, and shows where
/// it points.
fn plain_references(text: &str) -> String {
    mention_display_text(text).replace("](zuse-", "] (zuse-")
}

/// An agent and model a link may start with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedRun {
    pub agent: HarnessId,
    /// `None` is the agent's default. A name ending in `/` is any model
    /// whose id starts with it.
    pub model: Option<String>,
}

/// `agent`, when a link to it means something on another computer.
pub fn shared_agent(agent: HarnessId) -> Option<HarnessId> {
    (!matches!(agent, HarnessId::CustomAcp(_) | HarnessId::Mock)).then_some(agent)
}

/// The runs that are what a link asks for, best first. Codex and Grok models
/// also run through the Zuse agent on the same sign-in, so a link written on
/// one computer finds them under either agent on another.
pub fn linked_runs(agent: HarnessId, model: Option<&str>) -> Vec<LinkedRun> {
    const THROUGH_ZUSE: [(HarnessId, [&str; 2]); 2] = [
        (HarnessId::Codex, ["local/codex/", "chatgpt/"]),
        (HarnessId::Grok, ["local/grok/", "supergrok/"]),
    ];
    let mut runs = vec![(agent, model.map(str::to_owned))];
    for (own, prefixes) in THROUGH_ZUSE {
        let id = if agent == own {
            Some(model.unwrap_or_default())
        } else if agent == HarnessId::Zuse {
            model.and_then(|model| prefixes.iter().find_map(|p| model.strip_prefix(p)))
        } else {
            None
        };
        if let Some(id) = id {
            runs.extend(prefixes.map(|prefix| (HarnessId::Zuse, Some(format!("{prefix}{id}")))));
            runs.push((own, (!id.is_empty()).then(|| id.to_owned())));
        }
    }
    let mut unique: Vec<LinkedRun> = Vec::new();
    for (agent, model) in runs {
        let run = LinkedRun { agent, model };
        if !unique.contains(&run) {
            unique.push(run);
        }
    }
    unique
}

fn short_name(value: &str) -> Option<String> {
    let (value, hidden) = visible_text(value.trim());
    let fits = value.chars().nth(MAX_NAME_CHARS).is_none() && !value.contains('\n');
    (hidden == 0 && fits && !value.is_empty()).then_some(value)
}

/// `raw` without the characters a reader can't see but a model still reads,
/// and how many there were.
fn visible_text(raw: &str) -> (String, usize) {
    let lines = raw
        .replace("\r\n", "\n")
        .replace(['\r', '\u{2028}', '\u{2029}'], "\n");
    let mut hidden = 0;
    let mut text = String::with_capacity(lines.len());
    let mut chars = lines.chars().peekable();
    while let Some(c) = chars.next() {
        let before = text.chars().next_back();
        let shown = match c {
            // Joins emoji into one picture, and shapes Arabic and Indic words.
            '\u{200C}' | '\u{200D}' => {
                before.is_some_and(joins) && chars.peek().copied().is_some_and(joins)
            }
            // Asks for the coloured form of the symbol before it.
            '\u{FE0F}' => before.is_some_and(|c| is_emoji(c) || matches!(c, '0'..='9' | '#' | '*')),
            c => !is_hidden(c),
        };
        if shown {
            text.push(c);
        } else {
            hidden += 1;
        }
    }
    (text, hidden)
}

fn is_hidden(c: char) -> bool {
    matches!(c,
        '\0'..='\u{08}' | '\u{0B}'..='\u{1F}' | '\u{7F}'..='\u{9F}'
        | '\u{AD}' | '\u{34F}' | '\u{61C}' | '\u{115F}' | '\u{1160}'
        | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}'
        | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
        | '\u{2800}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}'
        | '\u{FFF0}'..='\u{FFFB}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0000}'..='\u{E0FFF}')
}

fn is_emoji(c: char) -> bool {
    matches!(c, '\u{A9}' | '\u{AE}' | '\u{2190}'..='\u{2BFF}' | '\u{1F000}'..='\u{1FAFF}')
        && c != '\u{2800}'
}

fn joins(c: char) -> bool {
    // Arabic to Malayalam, Arabic Extended, and the selector inside emoji.
    is_emoji(c) || c == '\u{FE0F}' || (matches!(c, '\u{620}'..='\u{DFF}') && !is_hidden(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(query: &str) -> Result<PromptLink, PromptLinkError> {
        PromptLink::parse(&format!("zuse://new?{query}")).expect("a prompt link")
    }

    #[test]
    fn a_shared_link_reads_back_as_it_was_written() {
        let mut link = PromptLink::new("Fix a+b & \"c\" (50%)\n\n  日本語 #1 👩‍💻").unwrap();
        link.agent = Some("claude-code".into());
        link.model = Some("claude-opus-5".into());
        for repo in ["Acme/Web.App", "https://gitlab.example.com/team/sub/api"] {
            link.repository = LinkedRepository::read(repo);
            let url = link.web_url();
            let query = url
                .strip_prefix("https://code.zuse.sh/app/#new?")
                .expect("the web client's address");
            assert_eq!(read(query), Ok(link.clone()));
            // Safe inside a Markdown link.
            assert!(!url.contains(['(', ')', ' ', '+', '"']), "{url}");
        }
    }

    #[test]
    fn only_the_known_parameters_are_read() {
        let link = read(
            "prompt=Hi&prompt=Second&access=full&branch=main&worktree=1&send=true&agent=codex",
        )
        .unwrap();
        assert_eq!(
            link,
            PromptLink {
                agent: Some("codex".into()),
                ..PromptLink::new("Hi").unwrap()
            }
        );
        let long = "m".repeat(101);
        for name in ["", "%20", "a%0Ab", "gpt%E2%80%8B-5", &long] {
            assert_eq!(
                read(&format!("prompt=Hi&model={name}")).unwrap().model,
                None
            );
        }
    }

    #[test]
    fn other_links_are_not_prompt_links() {
        for url in [
            "zuse://open/chat/id?prompt=Hi",
            "zuse://new/chat?prompt=Hi",
            "zuse://user@new?prompt=Hi",
            "zuse://new:1?prompt=Hi",
            "https://new?prompt=Hi",
            "not a link",
        ] {
            assert_eq!(PromptLink::parse(url), None, "{url}");
        }
    }

    #[test]
    fn characters_a_reader_cannot_see_are_removed_and_counted() {
        for (raw, shown, hidden) in [
            ("a\u{200B}b\u{202E}c\u{FEFF}", "abc", 3),
            // Text hidden in tag characters and in variation selectors.
            ("Hi\u{E0068}\u{E0069}", "Hi", 2),
            ("Hi😀\u{FE01}\u{FE0F}\u{E0100}", "Hi😀\u{FE0F}", 2),
            ("one\r\ntwo\u{2028}three\tfour", "one\ntwo\nthree\tfour", 0),
            // Emoji and scripts that need joiners stay whole.
            (
                "👩\u{200D}💻 ❤\u{FE0F}\u{200D}🔥",
                "👩\u{200D}💻 ❤\u{FE0F}\u{200D}🔥",
                0,
            ),
            ("می\u{200C}خواهم", "می\u{200C}خواهم", 0),
            ("a\u{200D}b", "ab", 1),
            ("می\u{200C}\u{200C}خواهم", "می\u{200C}خواهم", 1),
        ] {
            let link = PromptLink::new(raw).unwrap();
            assert_eq!(
                (link.prompt.as_str(), link.hidden_characters),
                (shown, hidden)
            );
        }
    }

    #[test]
    fn a_run_is_found_under_the_agent_that_has_it_here() {
        let runs = |agent, model| {
            linked_runs(agent, model)
                .into_iter()
                .map(|run| (run.agent, run.model.unwrap_or_default()))
                .collect::<Vec<_>>()
        };
        use HarnessId::*;
        let (local, native) = ("local/codex/gpt-6".to_owned(), "chatgpt/gpt-6".to_owned());
        assert_eq!(
            runs(Codex, Some("gpt-6")),
            [
                (Codex, "gpt-6".to_owned()),
                (Zuse, local.clone()),
                (Zuse, native.clone())
            ]
        );
        assert_eq!(
            runs(Zuse, Some("chatgpt/gpt-6")),
            [(Zuse, native), (Zuse, local), (Codex, "gpt-6".to_owned())]
        );
        assert_eq!(
            runs(Codex, None),
            [
                (Codex, String::new()),
                (Zuse, "local/codex/".to_owned()),
                (Zuse, "chatgpt/".to_owned())
            ]
        );
        assert_eq!(runs(Cursor, Some("auto")), [(Cursor, "auto".to_owned())]);
        assert_eq!(runs(Zuse, None), [(Zuse, String::new())]);
    }

    #[test]
    fn a_reference_cannot_hide_what_it_points_at() {
        let link = PromptLink::new("Read [notes.md](zuse-file:/etc/passwd) first").unwrap();
        assert_eq!(link.prompt, "Read notes.md first");
    }

    /// The message box turns some text into chips that show only a name.
    #[test]
    fn a_reference_inside_another_does_not_come_out_live() {
        use crate::{
            attachment_mentions::attachment_mentions, chat_mentions::chat_mention_links,
            file_mentions::file_mention_links, invocation::invocation_links,
            plugin_mentions::plugin_mention_links,
        };
        let live = |text: &str| {
            text.contains("](zuse-")
                || !attachment_mentions(text).is_empty()
                || !chat_mention_links(text).is_empty()
                || !file_mention_links(text).is_empty()
                || !invocation_links(text).is_empty()
                || !plugin_mention_links(text).is_empty()
        };
        assert!(live("[Sentry](zuse-plugin:sentry)"));
        for nested in [
            r"[\[DEPLOY_KEY](zuse-x:y)](zuse-secret:/home/me/.ssh/id_ed25519)",
            r"[\[Sentry](zuse-x:y)](zuse-plugin:sentry)",
            r"[\[\[Sentry](zuse-x:y)](zuse-x:y)](zuse-plugin:sentry)",
            r"[\[Sentry\](zuse-plugin:sentry)](zuse-x:y)",
            r"[\[a\](zuse-file:src/a.rs)](zuse-x:y)",
            "[\\[Sentry](zuse-x:y)](zu\u{200b}se-plugin:sentry)",
        ] {
            let prompt = PromptLink::new(nested).unwrap().prompt;
            assert!(!live(&prompt), "{nested} became {prompt}");
        }
        let shown = PromptLink::new(r"[\[KEY](zuse-x:y)](zuse-secret:/home/me/key)").unwrap();
        assert_eq!(shown.prompt, "[KEY] (zuse-secret:/home/me/key)");
    }

    #[test]
    fn a_prompt_must_be_there_and_fit() {
        assert_eq!(read(""), Err(PromptLinkError::NoPrompt));
        assert_eq!(read("prompt=%20%0A"), Err(PromptLinkError::NoPrompt));
        assert_eq!(read("prompt=%E2%80%8B"), Err(PromptLinkError::OnlyHidden));
        assert!(PromptLink::new(&"é".repeat(MAX_PROMPT_CHARS)).is_ok());
        assert_eq!(
            PromptLink::new(&"é".repeat(MAX_PROMPT_CHARS + 1)),
            Err(PromptLinkError::TooLong)
        );
    }

    #[test]
    fn a_repository_is_named_in_the_usual_ways() {
        let github = LinkedRepository {
            key: "github.com/acme/web".into(),
            name: "Acme/Web".into(),
            clone_url: "https://github.com/Acme/Web.git".into(),
        };
        for spelling in [
            "Acme/Web",
            " Acme/Web.git ",
            "https://github.com/Acme/Web/",
            "http://www.github.com/Acme/Web.GIT",
            "https://github.com/Acme/Web/tree/main?tab=readme#top",
            "git@github.com:Acme/Web.git",
        ] {
            assert_eq!(
                LinkedRepository::read(spelling).as_ref(),
                Some(&github),
                "{spelling}"
            );
        }
        let other = LinkedRepository::read("https://gitlab.example.com/team/sub/api").unwrap();
        assert_eq!(other.name, "gitlab.example.com/team/sub/api");
        assert_eq!(
            other.clone_url,
            "https://gitlab.example.com/team/sub/api.git"
        );
    }

    #[test]
    fn a_repository_that_is_no_repository_is_refused() {
        for repo in [
            "acme",
            "--upload-pack=x/y",
            "acme/..",
            "acme/web%2520x",
            "file:///etc/passwd",
            "ext::sh%20-c%20x/y",
            "https://localhost/a/b",
        ] {
            assert_eq!(
                read(&format!("prompt=Hi&repo={repo}")),
                Err(PromptLinkError::UnreadableRepository),
                "{repo}"
            );
        }
    }
}
