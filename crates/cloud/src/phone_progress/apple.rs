//! Apple's push service: the Live Activity and, for the widgets, a silent
//! push the app updates them from.
use super::{
    Carrier, Delivered,
    plan::{Push, Step},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tokio_rustls::rustls;
use zuse_protocol::phone_progress::{Phone, ProgressState, RESULT_MS, STALE_MS};

const APP: &str = "com.zuse.sh";
/// Apple takes a signed token for an hour and refuses new ones made too often.
const TOKEN_MS: i64 = 45 * 60_000;
const TIMEOUT: Duration = Duration::from_secs(15);
/// The type the app gives its Live Activity.
const ATTRIBUTES: &str = "ProgressAttributes";

pub(super) struct Apple {
    key: EncodingKey,
    key_id: String,
    team: String,
    token: Mutex<Option<(i64, String)>>,
    production: Connection,
    sandbox: Connection,
}

/// Which of a phone's tokens a push goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    App,
    Start,
    Activity,
}

#[derive(Debug, PartialEq)]
struct Request<'a> {
    target: Target,
    token: &'a str,
    urgent: bool,
    expires_at: i64,
    payload: Value,
}

impl Apple {
    /// `ZUSE_APNS_KEY_FILE` is the `.p8` file as Apple gives it out.
    pub(super) fn from_env() -> anyhow::Result<Option<Self>> {
        let Some(key) = super::secret_file("ZUSE_APNS_KEY_FILE")? else {
            return Ok(None);
        };
        let var = |name: &str| {
            std::env::var(name).map_err(|_| anyhow::anyhow!("ZUSE_APNS_KEY_FILE requires {name}"))
        };
        Self::new(&key, var("ZUSE_APNS_KEY_ID")?, var("ZUSE_APNS_TEAM_ID")?).map(Some)
    }

    fn new(pem: &str, key_id: String, team: String) -> anyhow::Result<Self> {
        let body: String = pem.lines().filter(|line| !line.starts_with("--")).collect();
        let der = STANDARD
            .decode(body.trim())
            .map_err(|_| anyhow::anyhow!("Invalid Apple push key"))?;
        let apple = Self {
            key: EncodingKey::from_ec_der(&der),
            key_id,
            team,
            token: Mutex::default(),
            production: Connection::to("api.push.apple.com"),
            sandbox: Connection::to("api.sandbox.push.apple.com"),
        };
        apple.sign(0)?;
        Ok(apple)
    }

    fn sign(&self, now: i64) -> anyhow::Result<String> {
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some(self.key_id.clone());
        let claims = json!({"iss": self.team, "iat": now / 1000});
        jsonwebtoken::encode(&header, &claims, &self.key)
            .map_err(|_| anyhow::anyhow!("Invalid Apple push key"))
    }

    async fn token(&self, now: i64) -> anyhow::Result<String> {
        let mut held = self.token.lock().await;
        if let Some((made, token)) = held.as_ref()
            && now - made < TOKEN_MS
        {
            return Ok(token.clone());
        }
        let token = self.sign(now)?;
        *held = Some((now, token.clone()));
        Ok(token)
    }

    async fn send(&self, sandbox: bool, request: &Request<'_>, now: i64) -> anyhow::Result<Answer> {
        let connection = if sandbox {
            &self.sandbox
        } else {
            &self.production
        };
        let (kind, topic) = match request.target {
            Target::App => ("background", APP.to_owned()),
            Target::Start | Target::Activity => {
                ("liveactivity", format!("{APP}.push-type.liveactivity"))
            }
        };
        let head = axum::http::Request::post(format!(
            "https://{}/3/device/{}",
            connection.host, request.token
        ))
        .header(
            "authorization",
            format!("bearer {}", self.token(now).await?),
        )
        .header("apns-push-type", kind)
        .header("apns-topic", topic)
        .header("apns-priority", if request.urgent { "10" } else { "5" })
        .header("apns-expiration", (request.expires_at / 1000).to_string())
        .body(())?;
        let body = request.payload.to_string().into_bytes();
        let (status, answer) =
            tokio::time::timeout(TIMEOUT, connection.request(head, body)).await??;
        Ok(answer_of(status, &answer))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Sent,
    /// The token no longer reaches anything.
    Gone,
    /// This push can never succeed; the next one may.
    Refused,
    Later,
}

fn answer_of(status: u16, body: &[u8]) -> Answer {
    let reason = serde_json::from_slice::<Value>(body).unwrap_or_default();
    match (status, reason["reason"].as_str()) {
        (200, _) => Answer::Sent,
        (410, _) | (400, Some("BadDeviceToken" | "DeviceTokenNotForTopic")) => Answer::Gone,
        (429 | 500.., _) => Answer::Later,
        (_, reason) => {
            tracing::warn!(status, reason, "Apple refused a push");
            Answer::Refused
        }
    }
}

#[async_trait::async_trait]
impl Carrier for Apple {
    async fn deliver(&self, phone: &Phone, push: &Push, now: i64) -> Delivered {
        let mut delivered = Delivered::default();
        for request in requests(phone, push, now) {
            match self.send(phone.sandbox, &request, now).await {
                Ok(Answer::Sent) => {
                    // The activity ended with this push.
                    if push.step == Step::End && request.target == Target::Activity {
                        delivered.lost.push(Target::Activity);
                    }
                }
                Ok(Answer::Gone) => delivered.lost.push(request.target),
                Ok(Answer::Refused) => {}
                Ok(Answer::Later) => delivered.later = true,
                Err(error) => {
                    tracing::warn!(%error, "Apple push not sent");
                    delivered.later = true;
                }
            }
        }
        delivered
    }
}

/// The pushes that bring `push` to an iPhone.
fn requests<'a>(phone: &'a Phone, push: &Push, now: i64) -> Vec<Request<'a>> {
    let mut requests = Vec::new();
    let expires_at = now + STALE_MS;
    let mut activity = |target, token, payload| {
        requests.push(Request {
            target,
            token,
            urgent: push.buzz.is_some() || push.step != Step::Update,
            expires_at,
            payload,
        });
    };
    match (&phone.activity_token, &phone.start_token, push.step) {
        (Some(token), ..) => activity(Target::Activity, token, activity_payload(push, now)),
        (None, Some(token), Step::Start) => {
            let mut payload = activity_payload(push, now);
            payload["aps"]["event"] = json!("start");
            payload["aps"]["attributes-type"] = json!(ATTRIBUTES);
            payload["aps"]["attributes"] = json!({});
            // Apple hands the app a token to update it with.
            payload["aps"]["input-push-token"] = json!(1);
            // Apple asks for an alert with a start.
            if push.buzz.is_none() {
                payload["aps"]["alert"] = json!({"title": "Zuse", "body": "Working"});
            }
            activity(Target::Start, token, payload);
        }
        // The phone shows no Live Activity.
        (None, ..) => {}
    }
    if push.news {
        requests.push(Request {
            target: Target::App,
            token: &phone.push_token,
            urgent: false,
            expires_at,
            payload: json!({"aps": {"content-available": 1}, "progress": push.progress(now)}),
        });
    }
    requests
}

fn activity_payload(push: &Push, now: i64) -> Value {
    let mut aps = json!({
        "timestamp": now / 1000,
        "event": if push.step == Step::End { "end" } else { "update" },
        "content-state": push.picture,
        "stale-date": (now + STALE_MS) / 1000,
    });
    if push.step == Step::End {
        // A result stays readable; a computer that went away leaves nothing.
        let shown_for = if push.picture.chats.is_empty() {
            0
        } else {
            RESULT_MS
        };
        aps["dismissal-date"] = json!((now + shown_for) / 1000);
    }
    if let Some(chat) = &push.buzz {
        aps["alert"] = json!({
            "title": chat.texts.title.as_deref().filter(|_| !chat.sealed).unwrap_or("Zuse"),
            "body": match chat.state {
                ProgressState::Waiting => "Waiting on your input",
                ProgressState::Failed => "Run failed",
                ProgressState::Working | ProgressState::Done => "Run finished",
            },
            "sound": "default",
        });
    }
    json!({ "aps": aps })
}

/// One HTTP/2 connection to Apple, opened when needed and kept.
struct Connection {
    host: &'static str,
    sender: Mutex<Option<h2::client::SendRequest<axum::body::Bytes>>>,
}

impl Connection {
    fn to(host: &'static str) -> Self {
        Self {
            host,
            sender: Mutex::default(),
        }
    }

    async fn request(
        &self,
        head: axum::http::Request<()>,
        body: Vec<u8>,
    ) -> anyhow::Result<(u16, Vec<u8>)> {
        let mut sender = self.sender().await?;
        let (answer, mut stream) = sender.send_request(head, false)?;
        stream.send_data(body.into(), true)?;
        let answer = answer.await?;
        let status = answer.status().as_u16();
        let mut body = answer.into_body();
        let mut bytes = Vec::new();
        while let Some(chunk) = body.data().await {
            let chunk = chunk?;
            body.flow_control().release_capacity(chunk.len())?;
            bytes.extend_from_slice(&chunk);
            anyhow::ensure!(bytes.len() <= 4096, "Apple's answer is too long");
        }
        Ok((status, bytes))
    }

    async fn sender(&self) -> anyhow::Result<h2::client::SendRequest<axum::body::Bytes>> {
        let mut held = self.sender.lock().await;
        if let Some(sender) = held.take()
            && let Ok(ready) = sender.ready().await
        {
            *held = Some(ready.clone());
            return Ok(ready);
        }
        let tcp = tokio::net::TcpStream::connect((self.host, 443)).await?;
        let tls = tokio_rustls::TlsConnector::from(tls()?)
            .connect(self.host.try_into()?, tcp)
            .await?;
        let (sender, connection) = h2::client::handshake(tls).await?;
        tokio::spawn(async move {
            if let Err(error) = connection.await {
                tracing::debug!(%error, "Apple push connection closed");
            }
        });
        let sender = sender.ready().await?;
        *held = Some(sender.clone());
        Ok(sender)
    }
}

/// Two TLS providers are linked into the server, so rustls has no default.
fn tls() -> anyhow::Result<Arc<rustls::ClientConfig>> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec()];
    Ok(Arc::new(config))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::phone_progress::{
        MAX_STEP, MAX_TITLE, Picture, Platform, ProgressChat, Run, STEPS, Texts,
    };

    const NOW: i64 = 1_800_000_000_000;

    fn phone(start: bool, activity: bool) -> Phone {
        Phone {
            platform: Platform::Ios,
            push_token: "app".into(),
            start_token: start.then(|| "start".into()),
            activity_token: activity.then(|| "activity".into()),
            sandbox: false,
            hide_names: false,
        }
    }

    fn push(step: Step, state: Option<ProgressState>) -> Push {
        let chat = state.map(|state| ProgressChat {
            id: "chat".into(),
            state,
            since: NOW,
            run: None,
            sealed: false,
            texts: Texts::of(Some("Fix the login page"), &[]),
        });
        Push {
            step,
            buzz: chat
                .clone()
                .filter(|chat| chat.state != ProgressState::Working),
            picture: Picture::of(chat.into_iter().collect()),
            news: true,
        }
    }

    #[test]
    fn a_run_opens_updates_and_closes_the_live_activity() {
        let start = push(Step::Start, Some(ProgressState::Working));
        let on = phone(true, false);
        let sent = requests(&on, &start, NOW);
        assert_eq!((sent[0].target, sent[0].token), (Target::Start, "start"));
        let aps = &sent[0].payload["aps"];
        assert_eq!(aps["event"], "start");
        assert_eq!(aps["attributes-type"], ATTRIBUTES);
        assert_eq!(aps["content-state"]["working"], 1);
        assert_eq!(aps["alert"]["body"], "Working");
        let needed = push(Step::Start, Some(ProgressState::Waiting));
        let sent = requests(&on, &needed, NOW);
        assert_eq!(
            sent[0].payload["aps"]["alert"]["body"],
            "Waiting on your input"
        );

        let shown = phone(true, true);
        let update = push(Step::Update, Some(ProgressState::Waiting));
        let sent = requests(&shown, &update, NOW);
        assert_eq!(sent[0].target, Target::Activity);
        assert!(sent[0].urgent);
        let aps = &sent[0].payload["aps"];
        assert_eq!(aps["event"], "update");
        assert_eq!(aps["alert"]["body"], "Waiting on your input");
        assert_eq!(aps["stale-date"], (NOW + STALE_MS) / 1000);

        let sent = requests(&shown, &push(Step::End, Some(ProgressState::Done)), NOW);
        assert_eq!(sent[0].payload["aps"]["event"], "end");
        let gone = requests(&shown, &push(Step::End, None), NOW);
        assert_eq!(gone[0].payload["aps"]["dismissal-date"], NOW / 1000);
    }

    #[test]
    fn a_phone_without_live_activities_still_updates_its_widgets() {
        let start = push(Step::Start, Some(ProgressState::Working));
        let targets = |phone: &Phone, push: &Push| -> Vec<Target> {
            requests(phone, push, NOW)
                .iter()
                .map(|r| r.target)
                .collect()
        };
        assert_eq!(targets(&phone(false, false), &start), [Target::App]);
        let mut same = push(Step::Update, Some(ProgressState::Working));
        same.news = false;
        assert_eq!(targets(&phone(true, true), &same), [Target::Activity]);
        assert_eq!(targets(&phone(true, false), &same), []);
    }

    #[test]
    fn every_payload_fits_what_apple_takes() {
        // The longest words, four bytes a character, sealed.
        let sealed = |characters: usize| Some("a".repeat((characters * 4 + 28).div_ceil(3) * 4));
        let chats = (0..9).map(|n| ProgressChat {
            id: format!("{n}{}", "a".repeat(40)),
            state: ProgressState::Working,
            since: NOW,
            run: Some(Run {
                began: NOW,
                agent: "claude-code".into(),
                steps: 100,
                done: 99,
                first: 95,
                added: 99_999,
                removed: 99_999,
                files: 999,
                ..Run::default()
            }),
            sealed: true,
            texts: Texts {
                title: sealed(MAX_TITLE),
                steps: sealed((MAX_STEP + 1) * STEPS),
            },
        });
        let mut push = push(Step::Start, Some(ProgressState::Working));
        push.picture = Picture::of(chats.collect());
        for request in requests(&phone(true, false), &push, NOW) {
            assert!(request.payload.to_string().len() <= 4096);
        }
    }

    #[test]
    fn answers_tell_a_lost_token_from_a_busy_service() {
        assert_eq!(answer_of(200, b""), Answer::Sent);
        assert_eq!(
            answer_of(410, b"{\"reason\":\"Unregistered\"}"),
            Answer::Gone
        );
        assert_eq!(
            answer_of(400, b"{\"reason\":\"BadDeviceToken\"}"),
            Answer::Gone
        );
        assert_eq!(answer_of(403, b"{}"), Answer::Refused);
        assert_eq!(answer_of(503, b""), Answer::Later);
        assert_eq!(answer_of(429, b""), Answer::Later);
    }

    #[test]
    fn signs_with_the_key_file_apple_gives_out() {
        use p256::pkcs8::{EncodePrivateKey, LineEnding};
        let key = p256::ecdsa::SigningKey::random(&mut rand::thread_rng());
        let pem = key.to_pkcs8_pem(LineEnding::LF).unwrap();
        let apple = Apple::new(&pem, "KEY".into(), "TEAM".into()).unwrap();
        let token = apple.sign(NOW).unwrap();
        assert_eq!(
            jsonwebtoken::decode_header(&token).unwrap().kid.as_deref(),
            Some("KEY")
        );
        let public = key.verifying_key().to_encoded_point(false);
        let mut rules = jsonwebtoken::Validation::new(Algorithm::ES256);
        rules.required_spec_claims.clear();
        rules.validate_exp = false;
        let decoded = jsonwebtoken::decode::<Value>(
            &token,
            &jsonwebtoken::DecodingKey::from_ec_der(public.as_bytes()),
            &rules,
        )
        .unwrap();
        assert_eq!(decoded.claims, json!({"iss": "TEAM", "iat": NOW / 1000}));
        assert!(Apple::new("not a key", "KEY".into(), "TEAM".into()).is_err());
    }
}
