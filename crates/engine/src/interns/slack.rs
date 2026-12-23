//! The Slack channel an Intern is linked to. The cloud service owns the Slack
//! installation and enforces how often an Intern may post without being asked;
//! this side says whether someone asked.
use super::*;
use futures::future::BoxFuture;
use zuse_protocol::discord::{InternDiscordAction, InternDiscordRequest};
use zuse_protocol::slack::{
    InternSlackAction, InternSlackRequest, SLACK_FILE_BYTES, SLACK_FILES_FAILED,
    SLACK_FILES_PER_POST, SlackFile, slack_file_refusal,
};

/// Event ids of scheduled check-ins start with this.
pub(crate) const CHECK_IN_EVENT: &str = "automation-checkin-";

/// Where an automation's event stands.
pub(crate) struct EventProgress {
    pub acknowledged: bool,
    /// The coordinator chat and message that carry it.
    pub turn: Option<(String, String)>,
}

/// Calls the cloud service for an Intern: with the account on a computer of
/// the user's, with the runtime credential on a cloud computer.
pub trait RemoteSlack: Send + Sync {
    fn call(
        &self,
        intern: &Intern,
        request: InternSlackRequest,
    ) -> BoxFuture<'static, Result<serde_json::Value>>;
}

/// Calls the cloud service for an Intern's Discord connection on a cloud computer.
pub trait RemoteDiscord: Send + Sync {
    fn call(
        &self,
        intern: &Intern,
        request: InternDiscordRequest,
    ) -> BoxFuture<'static, Result<serde_json::Value>>;
}

/// The coordinator turn a Slack or Discord post comes from.
pub(crate) struct PostTurn {
    pub message_id: String,
    pub unprompted: bool,
}

impl Interns {
    /// The latest one wins: a cloud computer replaces the account's client.
    pub fn set_slack(&self, slack: Arc<dyn RemoteSlack>) {
        *self
            .inner
            .slack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(slack);
    }

    pub fn set_discord(&self, discord: Arc<dyn RemoteDiscord>) {
        *self
            .inner
            .discord
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(discord);
    }

    /// The turn `chat` is in, from its transcript, and whether a person asked
    /// for it. Engine wakes, other agents and GitHub activity are not people.
    pub(crate) fn post_turn(
        &self,
        chat: &str,
        entries: &[zuse_model::SessionMessageEntry],
    ) -> Option<PostTurn> {
        use zuse_model::{MessagePart, MessageRole};
        use zuse_protocol::slack::MessageSource;
        let entry = entries.iter().rfind(|e| e.role == MessageRole::User)?;
        let mut sources = entry.parts.iter().filter_map(|part| match part {
            MessagePart::MessageSource { source, .. } => Some(source),
            _ => None,
        });
        let by_agent = sources.any(|source| {
            matches!(
                source,
                MessageSource::Intern { typed: false, .. }
                    | MessageSource::GitHub { .. }
                    | MessageSource::Review { .. }
            )
        });
        Some(PostTurn {
            unprompted: by_agent || self.engine_queued_turn(chat, &entry.id),
            message_id: entry.id.clone(),
        })
    }

    pub(crate) async fn slack_call(
        &self,
        intern: &Intern,
        action: InternSlackAction,
        turn: Option<PostTurn>,
    ) -> Result<serde_json::Value> {
        let slack = self
            .inner
            .slack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(slack) = slack else {
            return Ok(serde_json::json!({"linked":false}));
        };
        let (message_id, unprompted) = match (&action, turn) {
            // One post for a turn nobody asked for, whatever it says.
            (InternSlackAction::Post { .. }, Some(turn)) if turn.unprompted => (
                supervision::event_id(&["slack-turn", &turn.message_id]),
                true,
            ),
            (
                InternSlackAction::Post {
                    channel,
                    text,
                    thread,
                    files,
                    ..
                },
                Some(turn),
            ) => {
                let mut parts = vec![
                    "slack-post",
                    &turn.message_id,
                    channel.as_deref().unwrap_or_default(),
                    thread.as_deref().unwrap_or_default(),
                    text,
                ];
                parts.extend(files.iter().map(String::as_str));
                (supervision::event_id(&parts), false)
            }
            (InternSlackAction::Post { .. }, None) => {
                bail!("Slack posts need a running conversation")
            }
            (InternSlackAction::PrepareFiles { .. }, _) => {
                bail!("Attach files by passing their paths in files on a post")
            }
            _ => (String::new(), false),
        };
        let action = match action {
            InternSlackAction::Post {
                channel,
                text,
                thread,
                files,
                ..
            } => {
                let (text, uploads) = if files.is_empty() {
                    (text, vec![])
                } else {
                    attach(&*slack, intern, channel.as_deref(), &files, text).await?
                };
                InternSlackAction::Post {
                    channel,
                    text,
                    thread,
                    files: vec![],
                    uploads,
                }
            }
            other => other,
        };
        let request = InternSlackRequest {
            intern_id: None,
            chat_key: None,
            request: action,
            message_id,
            unprompted,
            persona: None,
        };
        slack.call(intern, request).await
    }

    pub(crate) async fn discord_call(
        &self,
        intern: &Intern,
        action: InternDiscordAction,
        turn: Option<PostTurn>,
    ) -> Result<serde_json::Value> {
        let discord = self
            .inner
            .discord
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(discord) = discord else {
            return Ok(serde_json::json!({"linked":false}));
        };
        let (message_id, unprompted) = match (&action, turn) {
            (InternDiscordAction::Post { .. }, Some(turn)) if turn.unprompted => (
                supervision::event_id(&["discord-turn", &turn.message_id]),
                true,
            ),
            (
                InternDiscordAction::Post {
                    channel,
                    text,
                    thread,
                },
                Some(turn),
            ) => (
                supervision::event_id(&[
                    "discord-post",
                    &turn.message_id,
                    channel,
                    thread.as_deref().unwrap_or_default(),
                    text,
                ]),
                false,
            ),
            (InternDiscordAction::Post { .. }, None) => {
                bail!("Discord posts need a running conversation")
            }
            _ => (String::new(), false),
        };
        let request = InternDiscordRequest {
            intern_id: None,
            request: action,
            message_id,
            unprompted,
        };
        discord.call(intern, request).await
    }
}

/// The files at `paths` checked on this computer, before anything is sent.
async fn slack_files(paths: &[String]) -> Result<Vec<SlackFile>> {
    ensure!(
        paths.len() <= SLACK_FILES_PER_POST,
        "A Slack post can carry at most {SLACK_FILES_PER_POST} files."
    );
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let path = std::path::Path::new(path);
        ensure!(
            path.is_absolute(),
            "{}: pass the file's absolute path.",
            path.display()
        );
        let meta = tokio::fs::metadata(path)
            .await
            .with_context(|| format!("{} can't be read.", path.display()))?;
        ensure!(meta.is_file(), "{} is not a file.", path.display());
        let file = SlackFile {
            name: path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_owned(),
            size: meta.len(),
        };
        if let Some(reason) = slack_file_refusal(&file) {
            bail!(reason);
        }
        files.push(file);
    }
    Ok(files)
}

/// Upload the files at `paths` from this computer straight to the upload URLs
/// Slack hands out through the cloud service, so their bytes never pass
/// through Zuse's servers. Returns the text to post and the tickets of the
/// files that reached Slack. Files that can't go never stop the post: its text
/// says so instead.
async fn attach(
    slack: &dyn RemoteSlack,
    intern: &Intern,
    channel: Option<&str>,
    paths: &[String],
    text: String,
) -> Result<(String, Vec<String>)> {
    let files = slack_files(paths).await?;
    let noted = |note: &str| format!("{}\n\n{note}", text.trim_end());
    let request = InternSlackRequest {
        intern_id: None,
        chat_key: None,
        request: InternSlackAction::PrepareFiles {
            channel: channel.map(str::to_owned),
            files,
        },
        message_id: String::new(),
        unprompted: false,
        persona: None,
    };
    let prepared = match slack.call(intern, request).await {
        Ok(prepared) => prepared,
        // A server from before files refuses the request it doesn't know.
        Err(error) => {
            tracing::warn!(error = %error, "Slack upload URLs unavailable");
            return Ok((noted(SLACK_FILES_FAILED), vec![]));
        }
    };
    if prepared["linked"] == false {
        return Ok((text, vec![]));
    }
    if let Some(note) = prepared["note"].as_str() {
        return Ok((noted(note), vec![]));
    }
    let uploads = prepared["uploads"].as_array().cloned().unwrap_or_default();
    if uploads.len() != paths.len() {
        return Ok((noted(SLACK_FILES_FAILED), vec![]));
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut tickets = Vec::with_capacity(uploads.len());
    for (path, upload) in paths.iter().zip(&uploads) {
        let (Some(url), Some(ticket)) = (upload["uploadUrl"].as_str(), upload["ticket"].as_str())
        else {
            return Ok((noted(SLACK_FILES_FAILED), vec![]));
        };
        if let Err(error) = upload_to_slack(&client, url, path).await {
            tracing::warn!(error = %error, "Slack file upload failed");
            return Ok((noted(SLACK_FILES_FAILED), vec![]));
        }
        tickets.push(ticket.to_owned());
    }
    Ok((text, tickets))
}

/// One file's bytes to Slack's own upload URL; nothing else is sent there.
async fn upload_to_slack(client: &reqwest::Client, url: &str, path: &str) -> Result<()> {
    let url = reqwest::Url::parse(url)?;
    ensure!(
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|host| host == "slack.com" || host.ends_with(".slack.com")),
        "not a Slack upload URL"
    );
    let bytes = tokio::fs::read(path).await?;
    ensure!(
        bytes.len() as u64 <= SLACK_FILE_BYTES,
        "file grew too large"
    );
    client
        .post(url)
        .header("content-type", "application/octet-stream")
        .body(bytes)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interns::tests::create;
    use serde_json::json;

    #[test]
    fn only_people_ask_for_a_post() {
        let dir = tempfile::tempdir().unwrap();
        let interns = Interns::open(dir.path(), "local").unwrap();
        create(&interns, "release");
        let chat = interns.get("release").unwrap().coordinator_chat_id;
        let unprompted = |source: serde_json::Value| {
            let mut parts = vec![json!({"id":"t0","kind":"text","text":"hi"})];
            if !source.is_null() {
                parts.push(json!({"id":"source","kind":"messageSource","source":source}));
            }
            let entries = serde_json::from_value::<Vec<_>>(json!([
                {"id":"m","role":"user","createdAt":1,"deviceId":"local","parts":parts},
                {"id":"r","role":"assistant","createdAt":2,"deviceId":"local","parts":[]}
            ]))
            .unwrap();
            interns.post_turn(&chat, &entries).unwrap().unprompted
        };
        let intern = |typed: bool| {
            serde_json::to_value(zuse_protocol::slack::MessageSource::Intern {
                text: "hi".into(),
                sender: zuse_protocol::presentation::intern_message::InternSender {
                    intern_id: "other".into(),
                    chat_id: "other".into(),
                    name: "Other".into(),
                    avatar: None,
                    activity: false,
                    person: None,
                },
                typed,
            })
            .unwrap()
        };
        let slack = zuse_protocol::slack::MessageSource::Slack {
            text: "hi".into(),
            author: None,
            channel: None,
        };
        assert!(!unprompted(serde_json::Value::Null));
        assert!(!unprompted(intern(true)));
        assert!(!unprompted(serde_json::to_value(slack).unwrap()));
        assert!(unprompted(intern(false)));
        // What the engine queued stays unasked, whatever it looks like.
        interns.record_turn_summary("m", "Check-in").unwrap();
        assert!(unprompted(intern(true)));
    }

    #[tokio::test]
    async fn files_are_checked_on_the_computer_before_anything_is_sent() {
        let dir = tempfile::tempdir().unwrap();
        let card = dir.path().join("card.png");
        std::fs::write(&card, b"png").unwrap();
        let tool = dir.path().join("tool.exe");
        std::fs::write(&tool, b"exe").unwrap();
        let path = |p: &std::path::Path| p.to_str().unwrap().to_owned();
        assert_eq!(
            slack_files(&[path(&card)]).await.unwrap(),
            [SlackFile {
                name: "card.png".into(),
                size: 3
            }]
        );
        for refused in [
            vec![path(&tool)],
            vec!["card.png".into()],
            vec![path(&dir.path().join("missing.png"))],
            vec![path(dir.path())],
            vec![path(&card); SLACK_FILES_PER_POST + 1],
        ] {
            assert!(slack_files(&refused).await.is_err(), "{refused:?}");
        }
        let client = reqwest::Client::new();
        for url in [
            "http://files.slack.com/upload",
            "https://example.com/upload",
        ] {
            assert!(upload_to_slack(&client, url, &path(&card)).await.is_err());
        }
    }

    /// Answers every upload request with `prepared` and records the requests.
    struct Uploads {
        prepared: serde_json::Value,
        calls: std::sync::Mutex<Vec<InternSlackRequest>>,
    }
    impl RemoteSlack for Uploads {
        fn call(
            &self,
            _: &Intern,
            request: InternSlackRequest,
        ) -> BoxFuture<'static, Result<serde_json::Value>> {
            self.calls.lock().unwrap().push(request);
            let prepared = self.prepared.clone();
            Box::pin(async move { Ok(prepared) })
        }
    }

    #[tokio::test]
    async fn files_slack_cant_take_leave_the_text_with_a_note() {
        let dir = tempfile::tempdir().unwrap();
        let interns = Interns::open(dir.path(), "local").unwrap();
        create(&interns, "release");
        let intern = interns.get("release").unwrap();
        let card = dir.path().join("card.png");
        std::fs::write(&card, b"png").unwrap();
        let paths = [card.to_str().unwrap().to_owned()];
        let note = zuse_protocol::slack::SLACK_FILES_NEED_REINSTALL;
        let slack = Uploads {
            prepared: json!({"linked":true,"uploads":[],"files":"needsReinstall","note":note}),
            calls: Default::default(),
        };
        let (text, uploads) = attach(&slack, &intern, None, &paths, "Today's card".into())
            .await
            .unwrap();
        assert_eq!(text, format!("Today's card\n\n{note}"));
        assert!(uploads.is_empty());
        // Only the name and size leave the computer, never the path or bytes.
        let calls = slack.calls.lock().unwrap();
        assert_eq!(
            serde_json::to_value(&calls[0].request).unwrap(),
            json!({"action":"prepareFiles","files":[{"name":"card.png","size":3}]})
        );
        drop(calls);
        // An upload URL that isn't Slack's is never sent the bytes.
        let elsewhere = Uploads {
            prepared: json!({"linked":true,"uploads":[{"name":"card.png","uploadUrl":"https://example.com/x","ticket":"t"}]}),
            calls: Default::default(),
        };
        let (text, uploads) = attach(&elsewhere, &intern, None, &paths, "Today's card".into())
            .await
            .unwrap();
        assert_eq!(text, format!("Today's card\n\n{SLACK_FILES_FAILED}"));
        assert!(uploads.is_empty());
    }
}
