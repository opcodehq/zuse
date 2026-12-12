mod form;
mod vault;

use form::Form;
pub use form::{Field, Order};
use reqwest::{Client, ClientBuilder, Url, header};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;
use vault::Vault;

pub type Secret = zeroize::Zeroizing<String>;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Prompt {
    pub zapper_id: String,
    pub purpose: String,
    pub url: String,
    pub kind: String,
}

pub struct Site {
    pub profile: PathBuf,
    pub owner: Option<String>,
    pub zapper_id: String,
    pub name: String,
    pub chat: String,
    pub url: Url,
    pub purpose: String,
    pub kind: String,
}

pub struct Request {
    pub id: uuid::Uuid,
    pub site: Site,
    profile_id: String,
    form: Form,
    vault: Vault,
    answer: Mutex<Option<oneshot::Sender<Submission>>>,
    sending: AtomicBool,
    expires: Instant,
    cancel: CancellationToken,
}

pub struct Saved {
    request: uuid::Uuid,
    values: Vec<Option<Secret>>,
}

struct Submission {
    values: Vec<Secret>,
    save: Option<Secret>,
}

static PENDING: LazyLock<watch::Sender<Vec<Arc<Request>>>> =
    LazyLock::new(|| watch::channel(Vec::new()).0);

pub fn watch_requests() -> watch::Receiver<Vec<Arc<Request>>> {
    PENDING.subscribe()
}

struct Registration(Arc<Request>);

impl Drop for Registration {
    fn drop(&mut self) {
        self.0.cancel.cancel();
        PENDING.send_modify(|pending| pending.retain(|p| p.id != self.0.id));
    }
}

impl Request {
    pub fn matches(&self, profile: &str, chat: &str) -> bool {
        self.profile_id == profile && self.site.chat == chat && self.live()
    }

    fn live(&self) -> bool {
        !self.cancel.is_cancelled() && Instant::now() < self.expires
    }

    pub fn fields(&self) -> &[Field] {
        &self.form.fields
    }
    pub fn order(&self) -> Option<&Order> {
        self.form.order.as_ref()
    }

    pub fn decline(&self) {
        self.cancel.cancel();
    }

    pub fn has_saved(&self) -> bool {
        self.live() && self.vault.saved()
    }

    pub fn unlock(&self, passphrase: Secret) -> Option<Saved> {
        if !self.live() {
            return None;
        }
        let values = self.vault.unlock(&passphrase, self.fields())?;
        self.live().then_some(Saved {
            request: self.id,
            values,
        })
    }

    pub fn forget(&self) -> bool {
        self.live() && self.vault.forget()
    }

    pub fn submit(
        &self,
        mut values: Vec<Secret>,
        saved: Option<Saved>,
        save: Option<Secret>,
    ) -> bool {
        if !self.live() || values.len() != self.fields().len() {
            return false;
        }
        if let Some(saved) = saved {
            if saved.request != self.id || save.is_some() || !self.has_saved() {
                return false;
            }
            for (slot, stored) in values.iter_mut().zip(saved.values) {
                if let Some(value) = stored {
                    *slot = value;
                }
            }
        }
        if values
            .iter()
            .any(|value| value.is_empty() || value.len() > 4096)
            || save
                .as_ref()
                .is_some_and(|p| !(12..=1024).contains(&p.len()))
        {
            return false;
        }
        self.answer
            .lock()
            .ok()
            .and_then(|mut answer| answer.take())
            .is_some_and(|tx| tx.send(Submission { values, save }).is_ok())
    }
}

impl Site {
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

    pub async fn request(
        self,
        builder: ClientBuilder,
        cancel: CancellationToken,
        current: impl Fn() -> bool,
    ) -> &'static str {
        if !form::display(&self.purpose, 160)
            || self.name.trim().is_empty()
            || self.name.chars().any(char::is_control)
            || Self::parse_url(self.url.as_str()).is_none()
            || !current()
        {
            return "unavailable";
        }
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
            _ = cancel.cancelled() => return "cancelled",
            page = Form::fetch(&client, &self.url, &self.kind) => page,
        }) else {
            return "unsupported";
        };
        if !current() {
            return "cancelled";
        }
        let profile_id = format!(
            "{:x}",
            Sha256::digest(self.profile.to_string_lossy().as_bytes())
        );
        let names: Vec<_> = form
            .fields
            .iter()
            .filter(|f| f.reusable)
            .map(|f| &f.name)
            .collect();
        let scope = serde_json::json!([
            profile_id,
            self.owner,
            self.zapper_id,
            self.url.origin().ascii_serialization(),
            self.kind,
            names
        ]);
        let vault = Vault {
            path: self.profile.join("website-vault.sqlite"),
            item: Sha256::digest(scope.to_string()).into(),
        };
        let (tx, rx) = oneshot::channel();
        let expires = Instant::now() + Duration::from_secs(600);
        let request = Arc::new(Request {
            id: uuid::Uuid::new_v4(),
            site: self,
            profile_id,
            form,
            vault,
            answer: Mutex::new(Some(tx)),
            sending: AtomicBool::new(false),
            expires,
            cancel: cancel.clone(),
        });
        if !PENDING.send_if_modified(|pending| {
            if pending
                .iter()
                .any(|p| p.profile_id == request.profile_id && p.site.chat == request.site.chat)
            {
                return false;
            }
            pending.push(request.clone());
            true
        }) {
            return "busy";
        }
        let _registration = Registration(request.clone());
        tokio::select! {
            biased;
            _ = cancel.cancelled() => request.interrupted("cancelled"),
            _ = tokio::time::sleep_until(expires.into()) => request.interrupted("expired"),
            result = async {
                let Ok(submission) = rx.await else { return "cancelled" };
                request.deliver(client, submission, current).await
            } => result,
        }
    }
}

impl Request {
    fn interrupted(&self, outcome: &'static str) -> &'static str {
        if self.sending.load(Ordering::Acquire) {
            "uncertain"
        } else {
            outcome
        }
    }

    async fn deliver(
        self: &Arc<Self>,
        client: Client,
        submission: Submission,
        current: impl Fn() -> bool,
    ) -> &'static str {
        let url = &self.site.url;
        let Some(fresh) = Form::fetch(&client, url, &self.site.kind).await else {
            return "unavailable";
        };
        if fresh.etag != self.form.etag || fresh.digest != self.form.digest {
            return "changed";
        }
        if !self.live() || !current() {
            return "cancelled";
        }
        let request = self.clone();
        let Ok(Some(values)) = tokio::task::spawn_blocking(move || {
            if let Some(passphrase) = submission.save {
                request
                    .vault
                    .save(&passphrase, request.fields(), &submission.values, || {
                        request.live()
                    })?;
            }
            if let Some(order) = request.order() {
                if !request.live()
                    || !request
                        .vault
                        .reserve(&request.site.url.origin().ascii_serialization(), &order.id)
                {
                    return None;
                }
            }
            Some(submission.values)
        })
        .await
        else {
            return "blocked";
        };
        let fields: Vec<_> = self
            .fields()
            .iter()
            .zip(&values)
            .map(|(field, value)| (field.name.as_str(), value.as_str()))
            .collect();
        let mut post = client
            .post(url.clone())
            .header(header::IF_MATCH, &self.form.etag)
            .form(&fields);
        if let Some(order) = self.order() {
            post = post.header("Idempotency-Key", &order.id);
        }
        if !self.live() || !current() {
            return "cancelled";
        }
        self.sending.store(true, Ordering::Release);
        let Ok(response) = post.send().await else {
            return "uncertain";
        };
        if !response.status().is_success() {
            return "unconfirmed";
        }
        if let Some(order) = self.order() {
            if response.status() == reqwest::StatusCode::CREATED
                && response
                    .headers()
                    .get("Zuse-Completed-Order")
                    .and_then(|v| v.to_str().ok())
                    == Some(order.id.as_str())
            {
                return "completed";
            }
        }
        "submitted"
    }
}
