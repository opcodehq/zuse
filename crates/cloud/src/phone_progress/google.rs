//! Google's push service. The app draws the notification and the widget from
//! the message, so it carries the picture and nothing to show by itself.
use super::{
    Carrier, Delivered,
    apple::Target,
    plan::{Push, Step},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::Mutex;
use zuse_protocol::phone_progress::{Phone, STALE_MS};

const APP: &str = "com.zuse.sh";
const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";

/// What an Android app needs to receive pushes. Public: every app that uses
/// Google's service ships it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Client {
    project: String,
    sender: String,
    app: String,
    api_key: String,
}

impl Client {
    /// From the `google-services.json` Google gives out for the app.
    fn parse(text: &str) -> Option<Self> {
        let file: Value = serde_json::from_str(text).ok()?;
        let app = file["client"]
            .as_array()?
            .iter()
            .find(|client| client["client_info"]["android_client_info"]["package_name"] == APP)?;
        let text = |value: &Value| value.as_str().map(str::to_owned);
        Some(Self {
            project: text(&file["project_info"]["project_id"])?,
            sender: text(&file["project_info"]["project_number"])?,
            app: text(&app["client_info"]["mobilesdk_app_id"])?,
            api_key: text(&app["api_key"][0]["current_key"])?,
        })
    }
}

#[derive(Deserialize)]
struct ServiceAccount {
    client_email: String,
    private_key: String,
    token_uri: String,
}

pub(super) struct Google {
    pub(super) client: Client,
    http: reqwest::Client,
    account: ServiceAccount,
    key: jsonwebtoken::EncodingKey,
    origin: String,
    token: Mutex<Option<(i64, String)>>,
}

#[derive(Deserialize)]
struct Access {
    access_token: String,
    expires_in: i64,
}

impl Google {
    /// `ZUSE_FCM_ACCOUNT_FILE` is the service account key and
    /// `ZUSE_FCM_CLIENT_FILE` the app's `google-services.json`, both as Google
    /// gives them out.
    pub(super) fn from_env() -> anyhow::Result<Option<Self>> {
        let Some(account) = super::secret_file("ZUSE_FCM_ACCOUNT_FILE")? else {
            return Ok(None);
        };
        let client = super::secret_file("ZUSE_FCM_CLIENT_FILE")?.ok_or_else(|| {
            anyhow::anyhow!("ZUSE_FCM_ACCOUNT_FILE requires ZUSE_FCM_CLIENT_FILE")
        })?;
        Self::new(&account, &client, "https://fcm.googleapis.com".into()).map(Some)
    }

    pub(super) fn new(account: &str, client: &str, origin: String) -> anyhow::Result<Self> {
        let account: ServiceAccount = serde_json::from_str(account)
            .map_err(|_| anyhow::anyhow!("Invalid Google service account"))?;
        Ok(Self {
            client: Client::parse(client)
                .ok_or_else(|| anyhow::anyhow!("google-services.json lacks {APP}"))?,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(15))
                .build()?,
            key: crate::github::native::signing_key(account.private_key.as_bytes())
                .map_err(|_| anyhow::anyhow!("Invalid Google service account key"))?,
            account,
            origin,
            token: Mutex::default(),
        })
    }

    async fn token(&self, now: i64) -> anyhow::Result<String> {
        let mut held = self.token.lock().await;
        if let Some((until, token)) = held.as_ref()
            && now < *until
        {
            return Ok(token.clone());
        }
        let seconds = now / 1000;
        let claim = jsonwebtoken::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256),
            &json!({
                "iss": self.account.client_email, "scope": SCOPE,
                "aud": self.account.token_uri, "iat": seconds, "exp": seconds + 3600,
            }),
            &self.key,
        )?;
        let access: Access = self
            .http
            .post(&self.account.token_uri)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", &claim),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        // Renewed well before it ends.
        let until = now + (access.expires_in - 300).max(0) * 1000;
        *held = Some((until, access.access_token.clone()));
        Ok(access.access_token)
    }

    async fn send(
        &self,
        phone: &Phone,
        push: &Push,
        now: i64,
    ) -> anyhow::Result<reqwest::Response> {
        let token = self.token(now).await?;
        let url = format!(
            "{}/v1/projects/{}/messages:send",
            self.origin, self.client.project
        );
        let answer = self.http.post(url).bearer_auth(token);
        Ok(answer.json(&message(phone, push, now)).send().await?)
    }
}

/// Data values are text, so what the app reads is one JSON value.
fn message(phone: &Phone, push: &Push, now: i64) -> Value {
    let urgent = push.buzz.is_some() || push.step != Step::Update;
    let progress = json!(push.progress(now));
    json!({"message": {
        "token": phone.push_token,
        "data": {"progress": progress.to_string()},
        "android": {
            "priority": if urgent { "HIGH" } else { "NORMAL" },
            "ttl": format!("{}s", STALE_MS / 1000),
            // Only the latest picture matters to a phone that was away.
            "collapse_key": "progress",
        },
    }})
}

#[async_trait::async_trait]
impl Carrier for Google {
    async fn deliver(&self, phone: &Phone, push: &Push, now: i64) -> Delivered {
        let mut delivered = Delivered::default();
        match self.send(phone, push, now).await {
            Ok(answer) => match answer.status().as_u16() {
                200 => {}
                404 => delivered.lost.push(Target::App),
                429 | 500.. => delivered.later = true,
                status => {
                    if status == 401 {
                        *self.token.lock().await = None;
                        delivered.later = true;
                    }
                    tracing::warn!(status, "Google refused a push");
                }
            },
            Err(error) => {
                tracing::warn!(error = %error.root_cause(), "Google push not sent");
                delivered.later = true;
            }
        }
        delivered
    }
}
