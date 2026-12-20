mod form;
mod vault;

use form::Form;
pub use form::{Field, Order};
use reqwest::{Client, ClientBuilder, Url, header};

use std::{
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use tokio::{
    sync::{oneshot, watch},
    time::Instant,
};
use tokio_util::sync::CancellationToken;
pub(crate) use vault::Desktop;
pub use vault::{Item, Vault, local_vault};

#[async_trait::async_trait]
pub trait Connector: Send + Sync {
    async fn connect(&self, url: &Url) -> Option<ClientBuilder>;
}

pub(crate) struct PublicHttps;

#[async_trait::async_trait]
impl Connector for PublicHttps {
    async fn connect(&self, url: &Url) -> Option<ClientBuilder> {
        crate::secret_broker::public_client(url).await.ok()
    }
}

pub type Secret = zeroize::Zeroizing<String>;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Prompt {
    pub intern_id: String,
    pub purpose: String,
    pub url: String,
    pub kind: String,
    #[serde(default)]
    pub fields: Vec<form::Requested>,
}

pub struct Site {
    pub(crate) store: crate::interns::Interns,
    pub(crate) cancel: CancellationToken,
    pub(crate) profile: String,
    pub(crate) device: String,
    pub(crate) requested: Vec<form::Requested>,
    pub owner: Option<String>,
    pub intern_id: String,
    pub name: String,
    pub chat: String,
    pub url: Url,
    pub purpose: String,
    pub kind: String,
}

pub struct Request {
    pub id: uuid::Uuid,
    pub site: Arc<Site>,
    item: Option<Item>,
    form: Form,
    vault: Vault,
    approval: Mutex<Approval>,
    expires: Instant,
}

struct Approval {
    answer: Option<oneshot::Sender<Confirmation>>,
    dispatched: bool,
}

struct Confirmation {
    entry: Submission,
    result: watch::Sender<&'static str>,
}

pub struct Receipt {
    vault: Vault,
    chat: String,
    pub checkout: bool,
    result: watch::Receiver<&'static str>,
}

impl Receipt {
    pub fn current(&self) -> bool {
        self.vault.identity_current()
    }

    pub fn matches(&self, vault: &Vault, chat: &str) -> bool {
        self.chat == chat && self.vault.same_scope(vault)
    }

    pub async fn outcome(&mut self) -> &'static str {
        while self.result.changed().await.is_ok() {}
        *self.result.borrow()
    }
}

pub struct Saved {
    request: uuid::Uuid,
    values: Vec<Option<Secret>>,
}

impl Saved {
    pub fn fills(&self, index: usize) -> bool {
        self.values.get(index).is_some_and(Option::is_some)
    }
}

pub struct Submission {
    request: uuid::Uuid,
    reusing: bool,
    values: Vec<Secret>,
    save: Option<(Secret, zeroize::Zeroizing<Vec<u8>>)>,
}

fn valid_passphrase(value: &str) -> bool {
    use unicode_segmentation::UnicodeSegmentation;
    (12..=1024).contains(&value.graphemes(true).take(1025).count())
}

fn resembles_card(digits: &[u8]) -> bool {
    if digits.len() < 12 {
        return false;
    }
    if digits.len() > 19 {
        return digits.windows(16).any(resembles_card);
    }
    if digits.contains(&u8::MAX)
        || matches!(
            (digits, digits.len()),
            ([4, ..], 13 | 16 | 19)
                | ([3, 4 | 7, ..], 15)
                | ([5, 1..=5, ..] | [6, 0, 1, 1, ..] | [6, 5, ..], 16)
        )
    {
        return true;
    }
    let checksum: u16 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &digit)| {
            let n = if i % 2 == 0 { digit } else { digit * 2 };
            u16::from(if n > 9 { n - 9 } else { n })
        })
        .sum();
    checksum.is_multiple_of(10)
}

fn numeric_digits(text: &str) -> impl Iterator<Item = u8> {
    text.chars()
        .filter(|ch| ch.is_numeric())
        .map(|ch| ch.to_digit(10).map_or(u8::MAX, |digit| digit as u8))
}

fn contains_card_number(values: &[Secret]) -> bool {
    for (index, value) in values.iter().enumerate() {
        let mut digits = zeroize::Zeroizing::new(Vec::with_capacity(value.len().max(20)));
        for run in value.split(char::is_alphabetic) {
            digits.clear();
            digits.extend(numeric_digits(run));
            if resembles_card(&digits) {
                return true;
            }
        }
        if value.contains(char::is_alphabetic) || !matches!(digits.len(), 4 | 8) {
            continue;
        }
        for next in values[index + 1..].iter().filter(|next| !next.is_empty()) {
            if next.contains(char::is_alphabetic) {
                break;
            }
            let before = digits.len();
            digits.extend(numeric_digits(next).take(20 - before));
            if !matches!(
                (before, digits.len() - before),
                (4, 4 | 6) | (8, 4 | 8) | (10, 4 | 5) | (12, 1..=4) | (16, 1..=3)
            ) {
                break;
            }
            if resembles_card(&digits) {
                return true;
            }
        }
    }
    false
}

#[derive(Default)]
pub struct Requests {
    loading: Vec<Arc<Site>>,
    ready: Vec<Arc<Request>>,
}

impl std::ops::Deref for Requests {
    type Target = [Arc<Request>];

    fn deref(&self) -> &Self::Target {
        &self.ready
    }
}

impl Requests {
    pub fn decline(
        &self,
        profile: &str,
        chat: &str,
        owner: Option<&str>,
        device: &str,
        intern: &str,
    ) {
        self.decline_matching(|site| {
            site.intern_id == intern && site.matches(profile, chat, owner, device)
        });
    }

    fn decline_matching(&self, matches: impl Fn(&Site) -> bool) {
        for site in self.loading.iter().filter(|site| matches(site)) {
            site.cancel.cancel();
        }
        for request in self.ready.iter().filter(|r| matches(&r.site) && r.live()) {
            request.decline();
        }
    }
}

static PENDING: LazyLock<watch::Sender<Requests>> =
    LazyLock::new(|| watch::channel(Requests::default()).0);

pub fn watch_requests() -> watch::Receiver<Requests> {
    PENDING.subscribe()
}

pub(crate) fn revoke(store: &crate::interns::Interns, intern: &str) {
    PENDING
        .borrow()
        .decline_matching(|site| site.intern_id == intern && site.store.same_store(store));
}

pub(crate) struct Registration(Arc<Site>);

type Dispatch = Result<tokio::task::JoinHandle<&'static str>, &'static str>;

impl Registration {
    async fn send(
        self,
        dispatch: impl FnOnce() -> Dispatch + Send + 'static,
    ) -> Result<&'static str, &'static str> {
        let (response, _registration) = tokio::task::spawn_blocking(move || (dispatch(), self))
            .await
            .map_err(|_| "blocked")?;
        Ok(response?.await.unwrap_or("uncertain"))
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        PENDING.send_modify(|pending| {
            pending.loading.retain(|site| !Arc::ptr_eq(site, &self.0));
            pending.ready.retain(|r| !Arc::ptr_eq(&r.site, &self.0));
        });
    }
}

impl Request {
    pub fn matches(&self, profile: &str, chat: &str, owner: Option<&str>, device: &str) -> bool {
        self.site.matches(profile, chat, owner, device) && self.live()
    }

    fn live(&self) -> bool {
        self.stopped().is_none()
    }

    fn stopped(&self) -> Option<&'static str> {
        if self.site.cancel.is_cancelled() || !self.vault.current() {
            Some("cancelled")
        } else if Instant::now() >= self.expires {
            Some("expired")
        } else {
            None
        }
    }

    pub fn destination(&self) -> &Url {
        &self.form.action
    }

    pub fn fields(&self) -> &[Field] {
        &self.form.fields
    }
    pub fn order(&self) -> Option<&Order> {
        self.form.order.as_ref()
    }

    pub fn merchant_text(&self) -> &str {
        &self.form.text
    }

    pub fn decline(&self) {
        let approval = self.approval.lock().unwrap_or_else(|e| e.into_inner());
        if !approval.dispatched {
            self.site.cancel.cancel();
        }
    }

    pub fn waiting_for_input(&self) -> bool {
        self.approval
            .lock()
            .is_ok_and(|approval| approval.answer.is_some())
    }

    pub fn has_saved(&self) -> bool {
        self.item.is_some() && self.live()
    }

    pub fn unlock(&self, passphrase: Secret) -> Option<Saved> {
        if !self.live() {
            return None;
        }
        let values = self
            .vault
            .unlock(self.item.as_ref()?, &passphrase, self.fields())?;
        self.live().then_some(Saved {
            request: self.id,
            values,
        })
    }

    pub fn forget(&self) -> bool {
        self.live()
            && self
                .item
                .as_ref()
                .is_some_and(|item| self.vault.forget(item))
    }

    pub fn prepare(
        &self,
        mut values: Vec<Secret>,
        saved: Option<&Saved>,
        save: Option<Secret>,
    ) -> Result<Submission, &'static str> {
        if !self.live() || values.len() != self.fields().len() {
            return Err("This request has ended.");
        }
        if let Some(saved) = saved {
            if saved.request != self.id || save.is_some() || !self.has_saved() {
                return Err("This saved item is no longer available.");
            }
            for (slot, stored) in values.iter_mut().zip(&saved.values) {
                if let Some(value) = stored {
                    *slot = value.clone();
                }
            }
        }
        if values
            .iter()
            .zip(self.fields())
            .any(|(value, field)| (field.required && value.is_empty()) || value.len() > 4096)
            || values.iter().all(|v| v.is_empty())
        {
            return Err("Fill the required fields before continuing.");
        }
        if self.order().is_none() && contains_card_number(&values) {
            return Err("This looks like a card number. Card details need a verified checkout.");
        }
        let save = if let Some(passphrase) = save {
            if !valid_passphrase(&passphrase) {
                return Err("Choose a local passphrase of 12 to 1,024 characters.");
            }
            Some((passphrase, Vault::encode(self.fields(), &values)?))
        } else {
            None
        };
        Ok(Submission {
            request: self.id,
            reusing: saved.is_some(),
            values,
            save,
        })
    }

    pub fn submit(&self, entry: Submission, confirmed: bool) -> Receipt {
        let (result, receiver) = watch::channel("not_sent");
        if self.live() && entry.request == self.id && confirmed {
            let mut approval = self.approval.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tx) = approval.answer.take() {
                let _ = tx.send(Confirmation { entry, result });
            }
        } else {
            self.decline();
        }
        Receipt {
            vault: self.vault.clone(),
            chat: self.site.chat.clone(),
            checkout: self.order().is_some(),
            result: receiver,
        }
    }
}

impl Site {
    pub(crate) fn admission(
        &self,
        current: impl FnOnce() -> bool,
    ) -> Option<std::sync::MutexGuard<'_, ()>> {
        let guard = self.store.admission().ok()?;
        (current() && !self.cancel.is_cancelled()).then_some(guard)
    }

    fn matches(&self, profile: &str, chat: &str, owner: Option<&str>, device: &str) -> bool {
        self.profile == profile
            && self.chat == chat
            && self.owner.as_deref() == owner
            && self.device == device
    }

    pub(crate) fn register(self: &Arc<Self>) -> Option<Registration> {
        PENDING
            .send_if_modified(|pending| {
                let busy = |site: &Site| site.profile == self.profile && site.chat == self.chat;
                if pending.loading.iter().any(|site| busy(site))
                    || pending.ready.iter().any(|r| busy(&r.site))
                {
                    return false;
                }
                pending.loading.push(self.clone());
                true
            })
            .then(|| Registration(self.clone()))
    }

    pub fn parse_url(input: &str) -> Option<Url> {
        let url = Url::parse(input).ok()?;
        (url.scheme() == "https"
            && url.domain().is_some_and(|host| {
                host != "localhost" && !host.ends_with(".localhost") && !host.ends_with('.')
            })
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.as_str() == input
            && input.len() <= 200
            && url
                .path()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-._~".contains(&b)))
        .then_some(url)
    }

    pub(crate) async fn request(
        self: Arc<Self>,
        builder: ClientBuilder,
        current: impl Fn() -> bool + Send + 'static,
        registration: Registration,
    ) -> &'static str {
        if PENDING.receiver_count() == 0
            || !form::request_text(&self.purpose, 160)
            || self.name.trim().is_empty()
            || self.name.chars().any(char::is_control)
            || Self::parse_url(self.url.as_str()).is_none()
            || !current()
        {
            return "unavailable";
        }
        let Some(vault) = local_vault(
            &self.profile,
            &self.device,
            self.owner.as_deref(),
            &self.intern_id,
        ) else {
            return "unavailable";
        };
        let Ok(client) = builder
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(20))
            .build()
        else {
            return "unavailable";
        };
        let Some(form) = (tokio::select! {
            biased;
            _ = self.cancel.cancelled() => return "cancelled",
            page = Form::fetch(&client, &self.url, &self.kind, &self.requested) => page,
        }) else {
            return "unsupported";
        };
        if !current() {
            return "cancelled";
        }
        let store = vault.clone();
        let origin = self.url.origin().ascii_serialization();
        let kind = self.kind.clone();
        let Ok(item) = (tokio::select! {
            biased;
            _ = self.cancel.cancelled() => return "cancelled",
            item = tokio::task::spawn_blocking(move || store.saved(&origin, &kind)) => item,
        }) else {
            return "unavailable";
        };
        if self.cancel.is_cancelled() || !current() {
            return "cancelled";
        }
        let (tx, rx) = oneshot::channel();
        let expires = Instant::now() + Duration::from_secs(600);
        let request = Arc::new(Request {
            id: uuid::Uuid::new_v4(),
            site: self.clone(),
            item,
            form,
            vault,
            approval: Mutex::new(Approval {
                answer: Some(tx),
                dispatched: false,
            }),
            expires,
        });
        if !PENDING.send_if_modified(|pending| {
            if self.cancel.is_cancelled() {
                return false;
            }
            pending.loading.retain(|site| !Arc::ptr_eq(site, &self));
            pending.ready.push(request.clone());
            true
        }) {
            return "cancelled";
        }
        let (answer, fresh) = tokio::select! {
            biased;
            _ = self.cancel.cancelled() => return "cancelled",
            _ = tokio::time::sleep_until(expires) => return "expired",
            reviewed = request.recheck(&client, rx) => match reviewed {
                Ok(pair) => pair,
                Err(reason) => return reason,
            },
        };
        let approved = request.clone();
        registration
            .send(move || approved.dispatch(client, answer, fresh, current))
            .await
            .unwrap_or_else(|reason| request.stopped().unwrap_or(reason))
    }
}

impl Request {
    async fn recheck(
        &self,
        client: &Client,
        confirmation: oneshot::Receiver<Confirmation>,
    ) -> Result<(Confirmation, Form), &'static str> {
        let answer = confirmation.await.map_err(|_| "cancelled")?;
        let fresh = Form::fetch(
            client,
            &self.site.url,
            &self.site.kind,
            &self.site.requested,
        )
        .await
        .ok_or("unavailable")?;
        if fresh.fields != self.form.fields
            || fresh.text != self.form.text
            || fresh.action != self.form.action
            || fresh.etag != self.form.etag
            || fresh.digest != self.form.digest
        {
            return Err("changed");
        }
        Ok((answer, fresh))
    }

    fn dispatch(
        &self,
        client: Client,
        confirmation: Confirmation,
        fresh: Form,
        current: impl Fn() -> bool,
    ) -> Dispatch {
        if !self.live() || !current() {
            return Err("cancelled");
        }
        let Confirmation {
            entry: submission,
            result,
        } = confirmation;
        let url = &self.site.url;
        let origin = url.origin().ascii_serialization();
        if let Some((passphrase, data)) = submission.save {
            self.vault
                .save(&origin, &self.site.kind, &passphrase, data, || self.live())
                .ok_or("blocked")?;
        }
        let mut reservation = match self.order() {
            Some(order) => Some(self.vault.reserve(&origin, &order.id).ok_or("blocked")?),
            None => None,
        };
        if submission.reusing {
            let item = self.item.as_ref().ok_or("blocked")?;
            if self.vault.saved(&item.origin, &item.kind).as_ref() != Some(item) {
                return Err("blocked");
            }
        }
        let fields: Vec<_> = self
            .fields()
            .iter()
            .zip(&submission.values)
            .filter(|(_, value)| !value.is_empty())
            .map(|(field, value)| (field.name.as_str(), value.as_str()))
            .chain(
                fresh
                    .state
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str())),
            )
            .collect();
        let mut post = client
            .post(fresh.action.clone())
            .header(header::ORIGIN, origin)
            .form(&fields);
        if let Some(etag) = self.form.etag.as_ref().filter(|_| &fresh.action == url) {
            post = post.header(header::IF_MATCH, etag);
        }
        if let Some(order) = self.order() {
            post = post.header("Idempotency-Key", &order.id);
        }
        let post = post.build().map_err(|_| "blocked")?;
        let order_id = self.order().map(|order| order.id.clone());
        {
            let _admission = self.site.admission(current).ok_or("cancelled")?;
            let mut approval = self.approval.lock().map_err(|_| "cancelled")?;
            vault::Reservation::authorize(&mut reservation, || self.live())?;
            approval.dispatched = true;
        }
        result.send_replace("uncertain");
        Ok(tokio::spawn(async move {
            let status = match client.execute(post).await {
                Err(_) => "uncertain",
                Ok(response) if !response.status().is_success() => "unconfirmed",
                Ok(response)
                    if response.status() == reqwest::StatusCode::CREATED
                        && order_id.is_some()
                        && response
                            .headers()
                            .get("Zuse-Completed-Order")
                            .and_then(|v| v.to_str().ok())
                            == order_id.as_deref() =>
                {
                    "completed"
                }
                Ok(_) => "submitted",
            };
            result.send_replace(status);
            status
        }))
    }
}
