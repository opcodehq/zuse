//! Chats linked to Slack threads.
//!
//! The cloud service owns the Slack installation and posts on our behalf; this
//! engine decides what to post. It keeps a small per-profile record of which of
//! its chats are linked, posts each newly finished reply of a synced chat into
//! its thread (as the chat's Intern when it belongs to one), and turns replies
//! written in a linked thread into ordinary queued messages of that chat.
//!
//! Only chats hosted on this engine are mirrored. Delivery is idempotent on
//! both sides: posts are keyed by the completed turn, and inbound messages by
//! their Slack event, so a crash between steps never duplicates either.

use crate::chat_runtime::{Delivery, Wake, key};
use crate::cloud::identity::CloudIdentity;
use crate::{ChatRuntime, DocHost, SessionsEngine, WorkspaceHost};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use zuse_model::{MessagePart, MessageRole};
use zuse_policy::Policy;
use zuse_protocol::managed_policy::Capability;
use zuse_protocol::slack::{ChatLink, InboxMessage, Persona};
use zuse_protocol::{SessionStatus, methods};

/// How often the inbox is checked while at least one chat is synced.
const INBOX_EVERY: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct SlackLinks {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    state: Mutex<State>,
    interns: crate::interns::Interns,
    workspace: WorkspaceHost,
    docs: DocHost,
    chats: ChatRuntime,
    sessions: SessionsEngine,
    policy: Policy,
    identity: Mutex<Option<CloudIdentity>>,
    started: OnceLock<()>,
    wake: Arc<tokio::sync::Notify>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Intern worker chats whose automatic link failed this session; retried after restart.
    auto_link_failed: Mutex<HashSet<String>>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    #[serde(default)]
    chats: BTreeMap<String, Local>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Local {
    team_id: String,
    channel_id: String,
    sync: bool,
    /// The last completed turn already posted (or present when the link was made).
    #[serde(default)]
    posted_turn: Option<String>,
}

fn chat_key(chat_id: &str) -> String {
    format!("chat:{chat_id}")
}

fn chat_id_param(params: &Value) -> Result<String> {
    params["chatId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 200)
        .map(str::to_owned)
        .context("Choose a chat to link.")
}

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::SLACK_CHANNELS
            | methods::SLACK_CHAT_LINK
            | methods::SLACK_CHAT_LINK_CREATE
            | methods::SLACK_CHAT_LINK_UPDATE
            | methods::SLACK_CHAT_LINK_REMOVE
    )
}

impl SlackLinks {
    pub fn new(
        store_root: &std::path::Path,
        interns: crate::interns::Interns,
        workspace: WorkspaceHost,
        docs: DocHost,
        chats: ChatRuntime,
        sessions: SessionsEngine,
        policy: Policy,
    ) -> Self {
        let path = store_root.join("slack-links.json");
        let state = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let links = Self {
            inner: Arc::new(Inner {
                path,
                state: Mutex::new(state),
                interns,
                workspace,
                docs,
                chats,
                sessions,
                policy,
                identity: Mutex::new(None),
                started: OnceLock::new(),
                wake: Arc::new(tokio::sync::Notify::new()),
                task: Mutex::new(None),
                auto_link_failed: Mutex::new(HashSet::new()),
            }),
        };
        links
            .inner
            .interns
            .set_slack(Arc::new(LinkedChannel(Arc::downgrade(&links.inner))));
        links
    }

    /// Give the mirror the account it acts for and start it once.
    pub fn attach(&self, identity: CloudIdentity) {
        *lock(&self.inner.identity) = Some(identity);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self.inner.started.set(()).is_err() {
            return;
        }
        let inner = Arc::downgrade(&self.inner);
        let wake = self.inner.wake.clone();
        let statuses = self.inner.sessions.watch_sessions();
        *lock(&self.inner.task) = Some(runtime.spawn(Self::run(inner, wake, statuses)));
    }

    pub async fn shutdown(&self) {
        let task = lock(&self.inner.task).take();
        if let Some(task) = task {
            task.abort();
            let _ = task.await;
        }
    }

    pub async fn handle(
        &self,
        identity: &CloudIdentity,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        if let (Some(workspace), Some(intern)) = (
            params["cloudWorkspaceId"].as_str(),
            params["internId"]
                .as_str()
                .or_else(|| params[zuse_protocol::interns::legacy::ID_FIELD].as_str()),
        ) {
            // Pre-rename route and field: the deployed server only knows these.
            let query = vec![
                ("workspaceId".into(), workspace.to_owned()),
                (
                    zuse_protocol::interns::legacy::ID_FIELD.into(),
                    intern.to_owned(),
                ),
            ];
            let (verb, path, body, query) = match method {
                methods::SLACK_CHANNELS => (
                    reqwest::Method::GET,
                    vec!["v1", "cloud", "slack", "channels"],
                    None,
                    vec![],
                ),
                methods::SLACK_CHAT_LINK => (
                    reqwest::Method::GET,
                    vec!["v1", "cloud", "slack", "zappers"],
                    None,
                    query,
                ),
                methods::SLACK_CHAT_LINK_CREATE
                | methods::SLACK_CHAT_LINK_REMOVE
                | methods::SLACK_CHAT_LINK_UPDATE => {
                    let remove =
                        method == methods::SLACK_CHAT_LINK_REMOVE || params["sync"] == false;
                    (
                        reqwest::Method::POST,
                        vec!["v1", "cloud", "slack", "zappers"],
                        Some(
                            json!({"workspaceId":workspace,"zapperId":intern,"teamId":params["teamId"],"channelId":params["channelId"],"remove":remove}),
                        ),
                        vec![],
                    )
                }
                _ => anyhow::bail!("Unknown Slack operation."),
            };
            let data = crate::cloud::link_request(identity, verb, &path, body, &query).await?;
            return Ok(
                json!({"accountId":identity.user_id(),"organizationId":identity.state().org_id(),"data":data}),
            );
        }
        self.attach(identity.clone());
        let account = identity.user_id();
        let organization = identity.state().org_id().map(str::to_owned);
        let data = match method {
            methods::SLACK_CHANNELS => {
                crate::cloud::link_request(
                    identity,
                    reqwest::Method::GET,
                    &["v1", "cloud", "slack", "channels"],
                    None,
                    &[],
                )
                .await?
            }
            methods::SLACK_CHAT_LINK => {
                let chat = chat_id_param(&params)?;
                let value = crate::cloud::link_request(
                    identity,
                    reqwest::Method::GET,
                    &["v1", "cloud", "slack", "links"],
                    None,
                    &[("chatKey".into(), chat_key(&chat))],
                )
                .await?;
                // The cloud record wins: a link removed elsewhere stops mirroring here.
                match serde_json::from_value::<Option<ChatLink>>(value["link"].clone())? {
                    Some(link) => self.remember(&chat, &link, false),
                    None => self.forget(&chat),
                }
                value
            }
            methods::SLACK_CHAT_LINK_CREATE => {
                let chat = chat_id_param(&params)?;
                let team = params["teamId"]
                    .as_str()
                    .context("Choose a Slack channel.")?;
                let channel = params["channelId"]
                    .as_str()
                    .context("Choose a Slack channel.")?;
                let link = self.create(identity, &chat, team, channel).await?;
                json!({ "link": link })
            }
            methods::SLACK_CHAT_LINK_UPDATE => {
                let chat = chat_id_param(&params)?;
                let sync = params["sync"].as_bool().context("Missing sync setting.")?;
                let value = crate::cloud::link_request(
                    identity,
                    reqwest::Method::POST,
                    &["v1", "cloud", "slack", "links", "update"],
                    Some(json!({ "chatKey": chat_key(&chat), "sync": sync })),
                    &[],
                )
                .await?;
                let link: ChatLink = serde_json::from_value(value["link"].clone())?;
                // Turning sync back on must not post the replies written while it was off.
                self.remember(&chat, &link, sync);
                value
            }
            methods::SLACK_CHAT_LINK_REMOVE => {
                let chat = chat_id_param(&params)?;
                let value = crate::cloud::link_request(
                    identity,
                    reqwest::Method::POST,
                    &["v1", "cloud", "slack", "links", "remove"],
                    Some(json!({ "chatKey": chat_key(&chat) })),
                    &[],
                )
                .await?;
                self.forget(&chat);
                value
            }
            _ => anyhow::bail!("Unknown Slack operation."),
        };
        self.inner.wake.notify_one();
        Ok(json!({ "accountId": account, "organizationId": organization, "data": data }))
    }

    async fn create(
        &self,
        identity: &CloudIdentity,
        chat: &str,
        team: &str,
        channel: &str,
    ) -> Result<ChatLink> {
        ensure!(
            self.inner.workspace.chat(chat)?.is_some(),
            "This chat is not on this computer."
        );
        let persona = self.persona(chat);
        let title = self.title(chat, persona.as_ref());
        let value = crate::cloud::link_request(
            identity,
            reqwest::Method::POST,
            &["v1", "cloud", "slack", "links"],
            Some(json!({
                "chatKey": chat_key(chat),
                "teamId": team,
                "channelId": channel,
                "title": title,
                "persona": persona,
            })),
            &[],
        )
        .await?;
        let link: ChatLink = serde_json::from_value(value["link"].clone())?;
        self.remember(chat, &link, true);
        Ok(link)
    }

    /// Record a link. `fresh` marks everything already finished as posted, so
    /// linking (or re-enabling sync) only mirrors replies from now on.
    fn remember(&self, chat: &str, link: &ChatLink, fresh: bool) {
        let current = self.completed_turn(chat);
        let mut state = lock(&self.inner.state);
        let previous = state.chats.get(chat).cloned();
        let posted_turn = match previous {
            Some(previous) if !fresh => previous.posted_turn,
            _ => current,
        };
        state.chats.insert(
            chat.to_owned(),
            Local {
                team_id: link.team_id.clone(),
                channel_id: link.channel_id.clone(),
                sync: link.sync,
                posted_turn,
            },
        );
        self.save(&state);
    }

    fn forget(&self, chat: &str) {
        let mut state = lock(&self.inner.state);
        if state.chats.remove(chat).is_some() {
            self.save(&state);
        }
    }

    fn save(&self, state: &State) {
        let Ok(bytes) = serde_json::to_vec_pretty(state) else {
            return;
        };
        let temp = self.inner.path.with_extension("json.tmp");
        if std::fs::write(&temp, bytes)
            .and_then(|()| std::fs::rename(&temp, &self.inner.path))
            .is_err()
        {
            tracing::warn!("Slack link state could not be saved");
        }
    }

    /// Chats that belong to an Intern post under its name and avatar.
    fn persona(&self, chat: &str) -> Option<Persona> {
        let intern = self.intern_of(chat)?;
        Some(Persona {
            name: intern.config.name.chars().take(80).collect(),
            avatar: Some(intern.config.avatar.clone().unwrap_or_else(|| {
                zuse_protocol::presentation::intern_mascots::default_avatar(&intern.id)
            })),
            // A local Intern's picture never leaves this device.
            picture: None,
        })
    }

    fn intern_of(&self, chat: &str) -> Option<zuse_protocol::interns::Intern> {
        self.inner.interns.list().ok()?.into_iter().find(|intern| {
            intern.coordinator_chat_id == chat || intern.workers.iter().any(|w| w.chat_id == chat)
        })
    }

    fn title(&self, chat: &str, persona: Option<&Persona>) -> String {
        let row = self.inner.workspace.chat(chat).ok().flatten();
        let title = row
            .as_ref()
            .and_then(|c| c.title.clone())
            .filter(|t| !t.trim().is_empty())
            .or_else(|| {
                self.intern_of(chat)
                    .filter(|intern| intern.coordinator_chat_id == chat)
                    .map(|intern| intern.config.name)
            })
            .unwrap_or_else(|| "Zuse chat".into());
        match persona {
            Some(persona) if persona.name != title => format!("{title} · {}", persona.name),
            _ => title,
        }
    }

    fn completed_turn(&self, chat: &str) -> Option<String> {
        self.inner
            .sessions
            .watch_sessions()
            .borrow()
            .iter()
            .find(|s| s.chat_id == chat)
            .and_then(|s| s.last_completed_turn.clone())
    }

    /// Everything the assistant wrote after the last person's message. A
    /// Intern's scheduled check-in has none: it posts on purpose or not at all.
    fn last_reply(&self, chat: &str) -> Option<String> {
        let entries = self
            .inner
            .docs
            .open(chat)
            .ok()?
            .doc_arc()
            .read_entries()
            .ok()?;
        let start = entries
            .iter()
            .rposition(|e| e.role == MessageRole::User)
            .map_or(0, |i| i + 1);
        if start > 0 && self.inner.interns.check_in_turn(&entries[start - 1].id) {
            return None;
        }
        let text = entries[start..]
            .iter()
            .filter(|e| e.role == MessageRole::Assistant)
            .flat_map(|e| e.parts.iter())
            .filter_map(|part| match part {
                MessagePart::Text { text, .. } => Some(text.trim()),
                _ => None,
            })
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        (!text.is_empty()).then_some(text)
    }

    async fn run(
        inner: Weak<Inner>,
        wake: Arc<tokio::sync::Notify>,
        mut statuses: tokio::sync::watch::Receiver<Vec<zuse_protocol::Session>>,
    ) {
        let mut tick = tokio::time::interval(INBOX_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let mut poll = false;
            tokio::select! {
                _ = tick.tick() => poll = true,
                _ = wake.notified() => poll = true,
                changed = statuses.changed() => if changed.is_err() { break },
            }
            let Some(inner) = inner.upgrade() else { break };
            let this = Self { inner };
            let identity = lock(&this.inner.identity).clone();
            let Some(identity) = identity else { continue };
            if !identity.state().is_signed_in() || lock(&this.inner.state).chats.is_empty() {
                continue;
            }
            if let Err(error) = this.mirror(&identity).await {
                tracing::debug!(%error, "Slack mirror deferred");
            }
            if poll {
                this.link_intern_workers(&identity).await;
                if let Err(error) = this.receive(&identity).await {
                    tracing::debug!(%error, "Slack inbox deferred");
                }
            }
        }
    }

    /// Whether the computer's policy lets chats post to Slack.
    fn may_share(&self) -> bool {
        let policy = self.inner.policy.current();
        policy.rules.allows(Capability::Sharing)
    }

    /// Post each synced chat's newly completed turn. One that completes while
    /// the policy forbids sharing counts as posted, so it isn't sent later.
    async fn mirror(&self, identity: &CloudIdentity) -> Result<()> {
        let sessions = self.inner.sessions.watch_sessions().borrow().clone();
        let due: Vec<(String, String)> = {
            let state = lock(&self.inner.state);
            state
                .chats
                .iter()
                .filter(|(_, local)| local.sync)
                .filter_map(|(chat, local)| {
                    let session = sessions.iter().find(|s| &s.chat_id == chat)?;
                    let turn = session.last_completed_turn.clone()?;
                    (session.status != SessionStatus::Working
                        && local.posted_turn.as_ref() != Some(&turn))
                    .then(|| (chat.clone(), turn))
                })
                .collect()
        };
        for (chat, turn) in due {
            if self.may_share()
                && let Some(text) = self.last_reply(&chat)
            {
                let value = crate::cloud::link_request(
                    identity,
                    reqwest::Method::POST,
                    &["v1", "cloud", "slack", "links", "post"],
                    Some(json!({
                        "chatKey": chat_key(&chat),
                        "messageId": key(&[&chat, &turn]),
                        "text": zuse_protocol::slack::mirror_text(&text),
                        "persona": self.persona(&chat),
                    })),
                    &[],
                )
                .await;
                match value {
                    Ok(_) => {}
                    // Unlinked elsewhere: stop mirroring instead of retrying forever.
                    Err(error) if error.to_string().contains("no longer linked") => {
                        self.forget(&chat);
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            let mut state = lock(&self.inner.state);
            if let Some(local) = state.chats.get_mut(&chat) {
                local.posted_turn = Some(turn);
                self.save(&state);
            }
        }
        Ok(())
    }

    /// Worker threads of a linked Intern get their own thread in the Intern's channel.
    async fn link_intern_workers(&self, identity: &CloudIdentity) {
        let Ok(interns) = self.inner.interns.list() else {
            return;
        };
        let device = self.inner.docs.device_id().to_owned();
        for intern in interns {
            let Some(home) = lock(&self.inner.state)
                .chats
                .get(&intern.coordinator_chat_id)
                .filter(|local| local.sync)
                .cloned()
            else {
                continue;
            };
            for worker in intern.workers.iter().filter(|w| w.device_id == device) {
                if !self.may_share() {
                    return;
                }
                if lock(&self.inner.state).chats.contains_key(&worker.chat_id)
                    || lock(&self.inner.auto_link_failed).contains(&worker.chat_id)
                {
                    continue;
                }
                if let Err(error) = self
                    .create(identity, &worker.chat_id, &home.team_id, &home.channel_id)
                    .await
                {
                    tracing::debug!(%error, "Intern worker could not be linked to Slack");
                    lock(&self.inner.auto_link_failed).insert(worker.chat_id.clone());
                }
            }
        }
    }

    /// Deliver replies written in linked threads, then acknowledge them.
    async fn receive(&self, identity: &CloudIdentity) -> Result<()> {
        if !lock(&self.inner.state).chats.values().any(|l| l.sync) {
            return Ok(());
        }
        let value = crate::cloud::link_request(
            identity,
            reqwest::Method::GET,
            &["v1", "cloud", "slack", "inbox"],
            None,
            &[],
        )
        .await?;
        let messages: Vec<InboxMessage> = serde_json::from_value(value["messages"].clone())?;
        let mut handled = Vec::new();
        for message in messages {
            let Some(chat) = message.chat_key.strip_prefix("chat:") else {
                continue;
            };
            // Another computer's chat: leave it for that engine.
            let synced = lock(&self.inner.state)
                .chats
                .get(chat)
                .is_some_and(|l| l.sync);
            if !synced {
                continue;
            }
            let delivered =
                delivery(chat, &message).and_then(|d| Ok(self.inner.chats.deliver(chat, d)?));
            match delivered {
                Ok(_) => handled.push(message.sequence),
                Err(error) => tracing::warn!(%error, "Slack reply could not be queued"),
            }
        }
        if !handled.is_empty() {
            crate::cloud::link_request(
                identity,
                reqwest::Method::POST,
                &["v1", "cloud", "slack", "inbox", "ack"],
                Some(json!({ "sequences": handled })),
                &[],
            )
            .await?;
        }
        Ok(())
    }
}

/// An Intern on this computer reaches the channel its conversation is linked to.
struct LinkedChannel(Weak<Inner>);
impl crate::interns::RemoteSlack for LinkedChannel {
    fn call(
        &self,
        intern: &zuse_protocol::interns::Intern,
        mut request: zuse_protocol::slack::InternSlackRequest,
    ) -> futures::future::BoxFuture<'static, Result<Value>> {
        let chat = intern.coordinator_chat_id.clone();
        let inner = self.0.upgrade();
        Box::pin(async move {
            let links = SlackLinks {
                inner: inner.context("The engine is stopping.")?,
            };
            let linked = lock(&links.inner.state)
                .chats
                .get(&chat)
                .is_some_and(|local| local.sync);
            if !linked {
                return Ok(json!({"linked":false}));
            }
            let identity = lock(&links.inner.identity).clone();
            let identity = identity.context("Sign in to Zuse to use Slack.")?;
            request.chat_key = Some(chat_key(&chat));
            request.persona = links.persona(&chat);
            crate::cloud::link_request(
                &identity,
                reqwest::Method::POST,
                &["v1", "cloud", "slack", "channel"],
                Some(serde_json::to_value(request)?),
                &[],
            )
            .await
        })
    }
}

/// A reply written in `chat`'s linked thread. It always starts a turn; an
/// archived chat refuses it and the inbox keeps it until the chat returns.
fn delivery(chat: &str, message: &InboxMessage) -> Result<Delivery> {
    let text = message.text.trim();
    ensure!(!text.is_empty(), "empty Slack reply");
    let source = zuse_protocol::slack::MessageSource::Slack {
        text: text.to_owned(),
        author: message.author.clone(),
        channel: message.channel.clone(),
    };
    Ok(Delivery {
        id: format!("slack-{}", key(&[chat, &message.event_id])),
        text: format!(
            "Reply from {} in this chat's linked Slack thread:\n\n{text}",
            source.sender_name()
        ),
        instruction: None,
        source: Some(source),
        wake: Wake::Always,
        worktree: None,
    })
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(task) = lock(&self.task).take() {
            task.abort();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interns::tests::{command, config, worker};
    use crate::signed_in_execution_tests::{CHAT, first_run, send_first_message_with};
    use zuse_protocol::interns::{InternAction, InternWorker};
    use zuse_protocol::managed_policy::{ManagedPolicy, Rules};

    #[tokio::test(flavor = "multi_thread")]
    async fn a_linked_chat_posts_nothing_while_sharing_is_off_nor_catches_up_later() {
        let dir = tempfile::tempdir().unwrap();
        let policy = Policy::fixed(ManagedPolicy {
            rules: Rules {
                blocked: vec![Capability::Sharing],
                ..Rules::default()
            },
            ..ManagedPolicy::default()
        });
        let registry = crate::HarnessRegistry::new().with_policy(policy.clone());
        let core = send_first_message_with(registry, &dir.path().join("data"), "alice", None).await;
        first_run(&core).await.unwrap();
        let links = &core.slack_links;
        let turn = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(turn) = links.completed_turn(CHAT) {
                    return turn;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        let mut home = config();
        home.home_device_id = core.device_id.clone();
        home.worker_device_id = core.device_id.clone();
        home.repositories[0].device_id = core.device_id.clone();
        let assigned = InternWorker {
            device_id: core.device_id.clone(),
            ..worker()
        };
        for (id, action) in [
            ("create", InternAction::Create { config: home }),
            ("adopt", InternAction::AdoptWorker { worker: assigned }),
        ] {
            core.interns
                .command(command("release", id, action))
                .unwrap();
        }
        let coordinator = core.interns.get("release").unwrap().coordinator_chat_id;
        let linked_before_the_rule = || Local {
            team_id: "team".into(),
            channel_id: "channel".into(),
            sync: true,
            posted_turn: None,
        };
        for chat in [CHAT, &coordinator] {
            lock(&links.inner.state)
                .chats
                .insert(chat.to_owned(), linked_before_the_rule());
        }
        // Signed out, so whatever is sent to Slack fails.
        let identity = CloudIdentity::new(crate::auth::AuthConfig::new(
            "http://127.0.0.1:9",
            dir.path(),
        ));
        identity.sign_out();
        let tried_to_link = || !lock(&links.inner.auto_link_failed).is_empty();

        links.mirror(&identity).await.unwrap();
        links.link_intern_workers(&identity).await;
        assert!(!tried_to_link());
        let posted = lock(&links.inner.state).chats[CHAT].posted_turn.clone();
        assert_eq!(posted, Some(turn));

        policy.replace(ManagedPolicy::default());
        links.mirror(&identity).await.unwrap();
        links.link_intern_workers(&identity).await;
        assert!(tried_to_link());
        // A reply that is new now does go out.
        lock(&links.inner.state)
            .chats
            .insert(CHAT.to_owned(), linked_before_the_rule());
        assert!(links.mirror(&identity).await.is_err());
        core.shutdown().await;
    }
}
