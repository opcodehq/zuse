//! Links that let someone without an account watch a chat on this computer
//! (`internal-docs/shared-chats.md`).
//!
//! While a chat has a link, this computer keeps one outbound connection to the
//! relay. Nothing connects to this computer, and a link can only show the chat.
mod connection;
mod present;
mod seal;
mod sender;
mod store;
#[cfg(test)]
mod tests;

use crate::{
    DocHost, WorkspaceHost, account::AccountError, cloud::CloudHttpFailure,
    cloud::identity::CloudIdentity,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use store::{Link, Store};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::Request};
use uuid::Uuid;
use zuse_protocol::{
    methods,
    shared_chats::{
        Audience, Create, Created, DEFAULT_HOURS, HOST_PATH, HOST_PROTOCOL, KEPT_MS, MAX_GUESTS,
        Share, ShareStatus, Update, Updated, guest_hash,
    },
};
use zuse_rpc::TokenError;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
fn hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

#[derive(Clone)]
pub struct SharedChats(Arc<Inner>);

struct Inner {
    store: Store,
    docs: DocHost,
    workspace: WorkspaceHost,
    server: Mutex<Option<Arc<dyn Server>>>,
    /// The links, or who is signed in, may have changed.
    changed: watch::Sender<()>,
    /// Who is watching each link the relay has open for this computer.
    viewers: Mutex<HashMap<Uuid, Vec<String>>>,
    /// One change to the links at a time.
    turn: tokio::sync::Mutex<()>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

/// The cloud service, for the account signed in on this computer.
#[async_trait::async_trait]
trait Server: Send + Sync {
    fn account(&self) -> Option<String>;
    async fn create(&self, account: &str, request: Create) -> Result<Created>;
    async fn update(&self, account: &str, share: Uuid, update: Update) -> Result<Updated>;
    async fn stop(&self, account: &str, share: Uuid) -> Result<()>;
    /// The request that opens this computer's connection to the relay.
    async fn connect(&self, account: &str) -> Result<Request<()>>;
}
#[async_trait::async_trait]
impl Server for CloudIdentity {
    fn account(&self) -> Option<String> {
        self.user_id()
    }
    async fn create(&self, account: &str, request: Create) -> Result<Created> {
        let value = crate::cloud::own_account_request(
            self,
            account,
            reqwest::Method::POST,
            &["v1", "shared-chats"],
            Some(serde_json::to_value(request)?),
        )
        .await?;
        Ok(serde_json::from_value(value)?)
    }
    async fn update(&self, account: &str, share: Uuid, update: Update) -> Result<Updated> {
        let value = crate::cloud::own_account_request(
            self,
            account,
            reqwest::Method::PATCH,
            &["v1", "shared-chats", &share.to_string()],
            Some(serde_json::to_value(update)?),
        )
        .await?;
        Ok(serde_json::from_value(value)?)
    }
    async fn stop(&self, account: &str, share: Uuid) -> Result<()> {
        crate::cloud::own_account_request(
            self,
            account,
            reqwest::Method::DELETE,
            &["v1", "shared-chats", &share.to_string()],
            None,
        )
        .await?;
        Ok(())
    }
    async fn connect(&self, account: &str) -> Result<Request<()>> {
        let url = crate::cloud::socket_url(HOST_PATH)?;
        let mut request = url.as_str().into_client_request()?;
        let bearer = format!("Bearer {}", self.access_token().await?);
        anyhow::ensure!(
            self.user_id().as_deref() == Some(account),
            "Your account changed."
        );
        let headers = request.headers_mut();
        headers.insert("Authorization", bearer.parse()?);
        headers.insert("Sec-WebSocket-Protocol", HOST_PROTOCOL.parse()?);
        Ok(request)
    }
}

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::CHAT_LINK_STATUS | methods::SHARE_CHAT_LINK | methods::STOP_CHAT_LINK
    )
}

/// The addresses as they are kept: each once, the way the person wrote it.
fn addressed(audience: Audience) -> Result<Audience> {
    let Audience::People { guests } = audience else {
        return Ok(Audience::Anyone);
    };
    let mut people: Vec<String> = Vec::new();
    for guest in guests {
        let guest = guest.trim();
        let valid = guest.len() <= 254
            && !guest.contains(char::is_whitespace)
            && guest
                .split_once('@')
                .is_some_and(|(name, domain)| !name.is_empty() && domain.contains('.'));
        anyhow::ensure!(valid, "{guest} isn't an email address.");
        if !people.iter().any(|known| known.eq_ignore_ascii_case(guest)) {
            people.push(guest.to_owned());
        }
    }
    anyhow::ensure!(!people.is_empty(), "Add the people this link is for.");
    anyhow::ensure!(
        people.len() <= MAX_GUESTS,
        "A link can be for {MAX_GUESTS} people at most."
    );
    Ok(Audience::People { guests: people })
}
/// The same for the server, which doesn't learn the addresses.
fn hashed(share: Uuid, audience: &Audience) -> Audience {
    match audience {
        Audience::Anyone => Audience::Anyone,
        Audience::People { guests } => Audience::People {
            guests: guests.iter().map(|g| guest_hash(&share, g)).collect(),
        },
    }
}

/// What to tell the person when the server refused to make or change a link.
/// `None` when it may have done it anyway.
fn refusal(error: &anyhow::Error) -> Option<&'static str> {
    const SIGN_IN: &str = "Sign in to Zuse again to share a link.";
    // Nothing was sent.
    match (error.downcast_ref(), error.downcast_ref()) {
        (Some(AccountError::SignedOut), _) | (_, Some(TokenError::SignedOut)) => {
            return Some(SIGN_IN);
        }
        (Some(AccountError::Changed), _) => return Some("Your account changed. Try again."),
        _ => {}
    }
    let failure = error.downcast_ref::<CloudHttpFailure>()?;
    Some(match (failure.code(), failure.status()) {
        (Some("shared_chat_limit"), _) => {
            "You've shared as many chats as you can. Stop sharing one, then try again."
        }
        (Some("shared_chat_people_unavailable"), _) => {
            "This cloud service can't share with certain people yet. Anyone with the link can watch instead."
        }
        (Some("shared_chat_ended"), _) => {
            "This link was stopped. Share the chat again for a new one."
        }
        (Some("shared_chats_disabled"), _) | (_, 404) => {
            "Sharing a link isn't available on this cloud service yet."
        }
        (_, 401 | 403) => SIGN_IN,
        (_, 400..=499) => "Zuse couldn't make a link for this chat.",
        _ => return None,
    })
}

impl SharedChats {
    pub fn open(root: &Path, docs: DocHost, workspace: WorkspaceHost) -> Result<Self> {
        let store = Store::open(root)?;
        // Being made when the app last closed: nobody has its address, and
        // the server may know of it.
        for link in store.all()? {
            if link.origin.is_empty() {
                store.change(link.id, &link.chat, |link| link.stopping = true)?;
            }
        }
        Ok(Self(Arc::new(Inner {
            store,
            docs,
            workspace,
            server: Mutex::new(None),
            changed: watch::Sender::new(()),
            viewers: Mutex::default(),
            turn: Default::default(),
            tasks: Mutex::default(),
        })))
    }

    /// Act for this account: (re)start sending what it shares.
    pub fn attach(&self, auth: CloudIdentity) {
        // Signing out stops sending at once; the links wait for the account.
        let mut account = auth.watch_state();
        let inner = self.0.clone();
        self.start(Arc::new(auth), async move {
            while account.changed().await.is_ok() {
                inner.changed.send_replace(());
            }
        });
    }
    fn start(&self, server: Arc<dyn Server>, account: impl Future<Output = ()> + Send + 'static) {
        *lock(&self.0.server) = Some(server);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut tasks = lock(&self.0.tasks);
        for old in tasks.drain(..) {
            old.abort();
        }
        tasks.push(runtime.spawn(account));
        tasks.push(runtime.spawn(connection::run(self.0.clone())));
        tasks.push(runtime.spawn(connection::stop_unusable_links(self.0.clone())));
        tasks.push(runtime.spawn(connection::finish_stops(self.0.clone())));
    }

    /// A chat went to the cloud, which its row doesn't say.
    pub(crate) fn chat_moved(&self) {
        self.0.changed.send_replace(());
    }

    pub async fn shutdown(&self) {
        let tasks = std::mem::take(&mut *lock(&self.0.tasks));
        for task in tasks {
            task.abort();
            let _ = task.await;
        }
    }

    pub async fn handle(&self, method: &str, params: Value) -> Result<Value> {
        let chat = params["chatId"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 200)
            .context("Choose a chat.")?;
        match method {
            methods::CHAT_LINK_STATUS => {}
            methods::SHARE_CHAT_LINK => {
                let mut wanted: Update =
                    serde_json::from_value(params.clone()).context("Choose who can watch.")?;
                wanted.audience = wanted.audience.map(addressed).transpose()?;
                self.share(chat, wanted).await?
            }
            methods::STOP_CHAT_LINK => self.stop(chat).await?,
            _ => anyhow::bail!("Unknown chat link operation."),
        }
        Ok(json!(self.0.status(chat)?))
    }

    /// Makes the chat's link, or changes the one it has.
    async fn share(&self, chat: &str, wanted: Update) -> Result<()> {
        let inner = &self.0;
        let _turn = inner.turn.lock().await;
        let server = inner.server()?;
        let account = server
            .account()
            .context("Sign in to Zuse to share a link.")?;
        anyhow::ensure!(!inner.has_left(chat), "This chat isn't on this computer.");
        if let Some(link) = inner.store.get(chat)? {
            if link.active() && link.account == account {
                return self.change(&link, wanted).await;
            }
            inner.owned(&link)?;
            // The old link has to be gone before this chat gets a new one.
            inner.finish_stop(&link).await.map_err(|_| {
                anyhow::anyhow!("The previous link is still being stopped. Try again shortly.")
            })?;
        }
        let audience = wanted.audience.unwrap_or_default();
        let secret = seal::random()?;
        let mut link = Link {
            id: Uuid::new_v4(),
            chat: chat.to_owned(),
            account,
            host_token: seal::random()?.to_string(),
            secret: secret.to_string(),
            origin: String::new(),
            created_at: chrono::Utc::now().timestamp_millis(),
            expires_at: 0,
            audience,
            stopping: false,
            kept: None,
        };
        // Saved first: whatever happens to the answer, this computer knows of
        // the link and can stop it.
        inner.store.put(&link)?;
        let made = server
            .create(
                &link.account,
                Create {
                    id: link.id,
                    view_hash: hash(&seal::view_token(&link.secret)?),
                    host_hash: hash(&link.host_token),
                    hours: wanted.hours.unwrap_or(DEFAULT_HOURS),
                    audience: hashed(link.id, &link.audience),
                },
            )
            .await;
        match made {
            Ok(made) => {
                // It may have been stopped while it was being made.
                inner.store.change(link.id, chat, |link| {
                    link.origin = made.origin;
                    link.expires_at = made.expires_at;
                })?;
                inner.changed.send_replace(());
                Ok(())
            }
            Err(error) => {
                if let Some(refusal) = refusal(&error) {
                    inner.store.remove(link.id, chat)?;
                    anyhow::bail!(refusal);
                }
                link.stopping = true;
                inner.store.put(&link)?;
                inner.changed.send_replace(());
                Err(error.context("Couldn't reach Zuse to make a link. Try again."))
            }
        }
    }

    async fn change(&self, link: &Link, wanted: Update) -> Result<()> {
        if wanted.hours.is_none() && wanted.audience.is_none() {
            return Ok(());
        }
        let inner = &self.0;
        let update = Update {
            hours: wanted.hours,
            audience: wanted.audience.as_ref().map(|a| hashed(link.id, a)),
        };
        let updated = inner
            .server()?
            .update(&link.account, link.id, update)
            .await
            .map_err(|error| match refusal(&error) {
                Some(refusal) => anyhow::anyhow!(refusal),
                None => error.context("Couldn't reach Zuse to change the link. Try again."),
            })?;
        inner.store.change(link.id, &link.chat, |link| {
            link.expires_at = updated.expires_at;
            if let Some(audience) = wanted.audience {
                link.audience = audience;
            }
        })?;
        inner.changed.send_replace(());
        Ok(())
    }

    async fn stop(&self, chat: &str) -> Result<()> {
        let inner = &self.0;
        let Some(link) = inner.store.get(chat)? else {
            return Ok(());
        };
        inner.owned(&link)?;
        // This computer stops sending now, before anything that can wait.
        inner.mark_stopped(&link)?;
        let _turn = inner.turn.lock().await;
        if let Err(error) = inner.finish_stop(&link).await {
            tracing::warn!(%error, "A shared chat link is still being stopped");
        }
        Ok(())
    }
}

impl Inner {
    fn server(&self) -> Result<Arc<dyn Server>> {
        lock(&self.server)
            .clone()
            .context("Sign in to Zuse to share a link.")
    }
    fn account(&self) -> Option<String> {
        lock(&self.server).as_ref()?.account()
    }
    /// A link and its secret belong to the account that made it.
    fn owned(&self, link: &Link) -> Result<()> {
        anyhow::ensure!(
            self.account().as_ref() == Some(&link.account),
            "Another account shared this chat. Sign in to it to change that link."
        );
        Ok(())
    }
    fn status(&self, chat: &str) -> Result<ShareStatus> {
        // One that is still being made has no address to show.
        let link = self
            .store
            .get(chat)?
            .filter(|link| !link.origin.is_empty() && self.owned(link).is_ok());
        let viewers = lock(&self.viewers);
        Ok(ShareStatus {
            share: link.map(|link| Share {
                url: link.url(),
                created_at: link.created_at,
                expires_at: link.expires_at,
                watching: viewers.get(&link.id).cloned().unwrap_or_default(),
                connected: viewers.contains_key(&link.id),
                stopping: link.stopping,
                audience: link.audience,
            }),
        })
    }

    fn links(&self, wanted: impl Fn(&Link) -> bool) -> Vec<Link> {
        let mut links = self.store.all().unwrap_or_else(|error| {
            tracing::warn!(%error, "Shared chat links could not be read");
            vec![]
        });
        links.retain(wanted);
        links
    }
    /// Links this computer should be sending for an account.
    fn links_to_send(&self, account: Option<&str>) -> Vec<Link> {
        self.links(|link| {
            link.active() && !link.expired() && account == Some(link.account.as_str())
        })
    }

    fn about(&self, chat: &str) -> Result<sender::About> {
        let row = self.workspace.chat(chat)?.context("The chat was deleted")?;
        Ok(sender::About {
            title: row.title.unwrap_or_default(),
            agent: row
                .config
                .as_ref()
                .and_then(|config| serde_json::to_value(&config.harness).ok())
                .and_then(|harness| harness.as_str().map(str::to_owned))
                .unwrap_or_default(),
        })
    }

    async fn finish_stop(&self, link: &Link) -> Result<()> {
        self.owned(link)?;
        self.server()?.stop(&link.account, link.id).await?;
        self.store.remove(link.id, &link.chat)
    }
    /// Stops the server hasn't confirmed. `true` when some are left.
    async fn finish_stops(&self) -> bool {
        let mut left = false;
        for link in self.links(|link| link.stopping && self.owned(link).is_ok()) {
            // One turn each, so whoever changes a link waits for one at most,
            // and tells the server about it too.
            let Ok(_turn) = self.turn.try_lock() else {
                return true;
            };
            if !matches!(self.store.get(&link.chat), Ok(Some(now)) if now.id == link.id) {
                continue;
            }
            if let Err(error) = self.finish_stop(&link).await {
                tracing::debug!(%error, "A shared chat link is still being stopped");
                left = true;
            }
        }
        left
    }
    /// Deleted, or running on another computer or in the cloud now.
    fn has_left(&self, chat: &str) -> bool {
        match self.workspace.chat(chat) {
            Ok(Some(row)) => {
                let moved = self
                    .docs
                    .sessions()
                    .and_then(|sessions| sessions.chat_move(chat));
                row.device_id != self.workspace.device_id()
                    || moved.is_some_and(|moved| !moved.moving)
            }
            Ok(None) => true,
            // Not known to have.
            Err(_) => false,
        }
    }
    /// A chat that leaves takes its link with it: only this computer can stop
    /// the link, and nobody would look for it here.
    ///
    /// One that ran out can be extended for a while. Then it goes too, with the
    /// copy kept for it.
    fn stop_unusable_links(&self) {
        let forgotten = chrono::Utc::now().timestamp_millis() - KEPT_MS;
        for link in self.links(Link::active) {
            if (self.has_left(&link.chat) || link.expires_at < forgotten)
                && let Err(error) = self.mark_stopped(&link)
            {
                tracing::warn!(%error, "The link of a chat that left could not be stopped");
            }
        }
    }
    /// Marks a link to be stopped, and stops sending it.
    fn mark_stopped(&self, link: &Link) -> Result<()> {
        self.store
            .change(link.id, &link.chat, |link| link.stopping = true)?;
        self.changed.send_replace(());
        Ok(())
    }
}
