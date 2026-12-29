//! Running chats on phones (`zuse_protocol::phone_progress`): takes the
//! reports of people's computers, adds their cloud chats and pushes the
//! picture to their phones.
//!
//! Nothing is queued. A change adds a wake; the worker reads the picture as
//! it is by then and compares it with what the phone was last told
//! ([`plan`]), so a phone that was slow to reach only ever hears the latest.
mod apple;
mod google;
mod plan;
#[cfg(test)]
mod tests;
mod worker;

use crate::{
    access::AccessKind, account_deletion::lock_active_account, error::ApiError, routes::AppState,
};
use apple::Target;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::HeaderMap,
    routing::{get, post, put},
};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use zuse_protocol::phone_progress::{
    LOST_MS, MAX_CHATS, Phone, Picture, Platform, Progress, ProgressChat, RESULT_MS, Report,
    Reported, ReportedChat, Texts, valid_id,
};

/// Phones one account keeps; the one unused for longest leaves first.
const MAX_PHONES: i64 = 8;

/// Takes a push to a phone.
#[async_trait::async_trait]
trait Carrier: Send + Sync {
    async fn deliver(&self, phone: &Phone, push: &plan::Push, now: i64) -> Delivered;
}

#[derive(Debug, Default, PartialEq)]
struct Delivered {
    /// Tokens that reach nothing any more.
    lost: Vec<Target>,
    /// Something did not go out and may later.
    later: bool,
}

#[derive(Clone)]
pub struct PhoneProgress {
    app: AppState,
    pool: PgPool,
    apple: Option<Arc<dyn Carrier>>,
    google: Option<Arc<dyn Carrier>>,
    setup: Setup,
    locks: Arc<crate::db::session_lock::SessionLocks>,
    lock_key: crate::db::session_lock::SchemaKey,
}

/// What a phone asks before it offers live progress.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Setup {
    ios: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    android: Option<google::Client>,
}

/// A file named by an environment variable that others can not read.
fn secret_file(name: &str) -> anyhow::Result<Option<String>> {
    let Some(path) = std::env::var_os(name) else {
        return Ok(None);
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        anyhow::ensure!(
            std::fs::metadata(&path)?.permissions().mode() & 0o037 == 0,
            "{name} must not be readable by others"
        );
    }
    Ok(Some(std::fs::read_to_string(path)?))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn invalid() -> ApiError {
    ApiError::bad_request("phone_progress_invalid")
}

impl PhoneProgress {
    /// `None` when the server has neither push service.
    pub fn from_env(app: AppState, pool: PgPool) -> anyhow::Result<Option<Self>> {
        let apple = apple::Apple::from_env()?;
        let google = google::Google::from_env()?;
        if apple.is_none() && google.is_none() {
            return Ok(None);
        }
        let setup = Setup {
            ios: apple.is_some(),
            android: google.as_ref().map(|google| google.client.clone()),
        };
        Ok(Some(Self {
            apple: apple.map(|apple| Arc::new(apple) as _),
            google: google.map(|google| Arc::new(google) as _),
            setup,
            app,
            locks: crate::db::session_lock::SessionLocks::shared(&pool),
            lock_key: Default::default(),
            pool,
        }))
    }

    pub fn router(&self) -> Router {
        Router::new()
            .route("/v1/cloud/phone-progress", get(setup))
            .route(
                "/v1/cloud/phone-progress/report",
                post(report).layer(DefaultBodyLimit::max(256 * 1024)),
            )
            .route(
                "/v1/cloud/phone-progress/phones/{phone}",
                put(save_phone)
                    .delete(remove_phone)
                    .layer(DefaultBodyLimit::max(16 * 1024)),
            )
            .with_state(self.clone())
    }

    async fn person(&self, headers: &HeaderMap) -> Result<String, ApiError> {
        let access = self.app.access(headers, AccessKind::Membership).await?;
        Ok(access.actor.account_id)
    }

    fn carrier(&self, platform: Platform) -> Option<&Arc<dyn Carrier>> {
        match platform {
            Platform::Ios => self.apple.as_ref(),
            Platform::Android => self.google.as_ref(),
        }
    }

    async fn save(&self, person: &str, id: &str, phone: &Phone) -> Result<(), ApiError> {
        let tokens = [
            Some(&phone.push_token),
            phone.start_token.as_ref(),
            phone.activity_token.as_ref(),
        ];
        // Tokens become part of an address.
        let valid = |token: &String| (1..=4096).contains(&token.len()) && token_like(token);
        if !valid_id(id) || !tokens.into_iter().flatten().all(valid) {
            return Err(invalid());
        }
        if self.carrier(phone.platform).is_none() {
            return Err(ApiError::unavailable("phone_progress_unavailable"));
        }
        let mut tx = self.pool.begin().await?;
        lock_active_account(&mut tx, person).await?;
        // The phone signed in to another account, or the app was installed again.
        sqlx::query("DELETE FROM zuse_rust_progress_phones WHERE push_token=$1 AND (account_id,phone_id)<>($2,$3)")
            .bind(&phone.push_token)
            .bind(person)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO zuse_rust_progress_phones(account_id,phone_id,phone,push_token,due_at,updated_at) VALUES($1,$2,$3,$4,$5,$5)
             ON CONFLICT(account_id,phone_id) DO UPDATE SET phone=EXCLUDED.phone,push_token=EXCLUDED.push_token,due_at=EXCLUDED.due_at,updated_at=EXCLUDED.updated_at",
        )
        .bind(person)
        .bind(id)
        .bind(sqlx::types::Json(phone))
        .bind(&phone.push_token)
        .bind(now())
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM zuse_rust_progress_phones WHERE account_id=$1 AND phone_id NOT IN (SELECT phone_id FROM zuse_rust_progress_phones WHERE account_id=$1 ORDER BY updated_at DESC LIMIT $2)")
            .bind(person)
            .bind(MAX_PHONES)
            .execute(&mut *tx)
            .await?;
        wake(&mut tx, person).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn remove(&self, person: &str, id: &str) -> Result<(), ApiError> {
        sqlx::query("DELETE FROM zuse_rust_progress_phones WHERE account_id=$1 AND phone_id=$2")
            .bind(person)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn report(&self, person: &str, report: Report) -> Result<Reported, ApiError> {
        let fits = |chat: &ReportedChat| {
            let fits = |text: &Option<String>| text.as_ref().is_none_or(|text| text.len() <= 1536);
            valid_id(&chat.id)
                && chat.run.as_ref().is_none_or(|run| run.agent.len() <= 256)
                && chat
                    .texts
                    .values()
                    .all(|texts| fits(&texts.title) && fits(&texts.steps))
        };
        if !valid_id(&report.computer)
            || report.chats.len() > MAX_CHATS
            || !report.chats.iter().all(fits)
        {
            return Err(invalid());
        }
        let phones: Vec<String> = sqlx::query_scalar(
            "SELECT phone_id FROM zuse_rust_progress_phones WHERE account_id=$1",
        )
        .bind(person)
        .fetch_all(&self.pool)
        .await?;
        if phones.is_empty() {
            return Ok(Reported::default());
        }
        let mut tx = self.pool.begin().await?;
        lock_active_account(&mut tx, person).await?;
        let before: Option<sqlx::types::Json<Vec<ReportedChat>>> = sqlx::query_scalar(
            "SELECT chats FROM zuse_rust_progress_reports WHERE account_id=$1 AND computer_id=$2 AND reported_at>$3",
        )
        .bind(person)
        .bind(&report.computer)
        .bind(now() - LOST_MS)
        .fetch_optional(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO zuse_rust_progress_reports(account_id,computer_id,chats,reported_at) VALUES($1,$2,$3,$4) ON CONFLICT(account_id,computer_id) DO UPDATE SET chats=EXCLUDED.chats,reported_at=EXCLUDED.reported_at")
            .bind(person)
            .bind(&report.computer)
            .bind(sqlx::types::Json(&report.chats))
            .bind(now())
            .execute(&mut *tx)
            .await?;
        // A repeated report only says that the computer is still there.
        let says = |chats: &[ReportedChat]| -> Vec<_> {
            chats
                .iter()
                .map(|c| (c.id.clone(), c.state, c.since, c.run.clone()))
                .collect()
        };
        if says(before.as_deref().map_or(&[], |chats| chats)) != says(&report.chats) {
            wake(&mut tx, person).await?;
        }
        tx.commit().await?;
        Ok(Reported { phones })
    }

    /// What `phone` shows at `now`, and when that changes by itself.
    async fn picture(
        &self,
        person: &str,
        phone: &str,
        now: i64,
    ) -> Result<(Picture, Option<i64>), ApiError> {
        let hide_names: Option<bool> = sqlx::query_scalar(
            "SELECT COALESCE((phone->>'hideNames')::boolean,false) FROM zuse_rust_progress_phones WHERE account_id=$1 AND phone_id=$2",
        )
        .bind(person)
        .bind(phone)
        .fetch_optional(&self.pool)
        .await?;
        let reports: Vec<(sqlx::types::Json<Vec<ReportedChat>>, i64)> = sqlx::query_as(
            "SELECT chats,reported_at FROM zuse_rust_progress_reports WHERE account_id=$1 AND reported_at>$2",
        )
        .bind(person)
        .bind(now - RESULT_MS)
        .fetch_all(&self.pool)
        .await?;
        let own = reports.into_iter().flat_map(|(chats, reported_at)| {
            chats.0.into_iter().map(move |mut chat| {
                let shown = ProgressChat {
                    sealed: true,
                    texts: chat.texts.remove(phone).unwrap_or_default(),
                    id: chat.id,
                    state: chat.state,
                    since: chat.since,
                    run: chat.run,
                };
                (shown, reported_at + LOST_MS)
            })
        });
        let cloud = match &self.app.runtime {
            Some(runtime) => runtime.chats_in_progress(person, now - RESULT_MS).await?,
            None => Vec::new(),
        };
        // The computer of a cloud chat that is lost is reported by its turn.
        let cloud = cloud.into_iter().map(|chat| (chat, i64::MAX));
        let mut until = None::<i64>;
        let mut chats = Vec::new();
        for (mut chat, live_until) in own.chain(cloud) {
            if hide_names.unwrap_or(false) {
                (chat.texts, chat.sealed) = (Texts::default(), false);
            }
            let ends = if chat.state.live() {
                live_until
            } else {
                chat.since.saturating_add(RESULT_MS)
            };
            if ends > now {
                until = Some(until.map_or(ends, |at| at.min(ends)));
                chats.push(chat);
            }
        }
        Ok((Picture::of(chats), until.filter(|at| *at < i64::MAX)))
    }
}

fn token_like(token: &str) -> bool {
    token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
}

async fn wake(tx: &mut sqlx::PgConnection, person: &str) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO zuse_rust_progress_wakes(account_id) VALUES($1)")
        .bind(person)
        .execute(tx)
        .await?;
    Ok(())
}

async fn setup(
    State(service): State<PhoneProgress>,
    headers: HeaderMap,
) -> Result<Json<Setup>, ApiError> {
    service.person(&headers).await?;
    Ok(Json(service.setup))
}

async fn save_phone(
    State(service): State<PhoneProgress>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(phone): Json<Phone>,
) -> Result<Json<Progress>, ApiError> {
    let person = service.person(&headers).await?;
    service.save(&person, &id, &phone).await?;
    // Whatever changed before the phone could be told, it hears here.
    let at = now();
    let (picture, _) = service.picture(&person, &id, at).await?;
    Ok(Json(Progress {
        picture,
        at,
        buzz: None,
    }))
}

async fn remove_phone(
    State(service): State<PhoneProgress>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let person = service.person(&headers).await?;
    service.remove(&person, &id).await?;
    Ok(Json(json!({})))
}

async fn report(
    State(service): State<PhoneProgress>,
    headers: HeaderMap,
    Json(report): Json<Report>,
) -> Result<Json<Reported>, ApiError> {
    let person = service.person(&headers).await?;
    service.report(&person, report).await.map(Json)
}
