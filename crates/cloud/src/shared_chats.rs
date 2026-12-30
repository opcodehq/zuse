//! Read-only links to chats that run on someone's own computer
//! (`internal-docs/shared-chats.md`).
//!
//! The computer sends sealed frames over one connection and [`relay`] passes
//! them to whoever has the link open. The key is only in the link, so nothing
//! here can read a chat. Postgres holds a small row per link and is read when
//! someone connects, never on a timer.
pub mod relay;
mod sockets;
#[cfg(test)]
mod tests;
mod visitors;
mod watching;

use crate::{
    error::ApiError, github::native::organizations::VerifiedUser, objects::Objects, store::Store,
};
use axum::http::HeaderMap;
use relay::{Held, Hub, Saving};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::sync::Arc;
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use uuid::Uuid;
use zuse_protocol::shared_chats::{
    Audience, Create, Created, Header, Hello, KEPT_MS, MAX_GUESTS, MAX_HOURS, MAX_SHARES, ToViewer,
    Update, Updated, guest_hash, viewer_name,
};

pub use sockets::routes;
pub use visitors::{Session, SignedIn, Visitors};

/// Set to `1` or `true` to offer links to local chats.
pub const FLAG: &str = "ZUSE_CLOUD_SHARED_CHATS";
/// Copies on their way to storage from all computers together.
const SAVES: usize = 4;

pub struct SharedChats {
    pool: PgPool,
    objects: Arc<dyn Objects>,
    /// The web app that opens links.
    origin: String,
    pub(crate) hub: Arc<Hub>,
    saves: Semaphore,
    /// Who is signed in to the web app. Without it, a link can't be for
    /// certain people.
    visitors: Option<Arc<dyn Visitors>>,
    /// Off: links are only stopped, for account deletion.
    open: bool,
}

/// Someone a link opens for.
pub(crate) struct Admitted {
    /// Whose link it is.
    account: String,
    saved: Option<Saved>,
    /// What the viewer is called.
    name: String,
    expires_at: i64,
}

/// The copy kept for when the computer is offline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Saved {
    key: String,
    at: i64,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}
fn is_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
/// When a link made or extended now runs out.
fn expiry(hours: u32) -> Result<i64, ApiError> {
    if !(1..=MAX_HOURS).contains(&hours) {
        return Err(ApiError::bad_request("invalid_shared_chat"));
    }
    Ok(now() + i64::from(hours) * 3_600_000)
}
fn prefix(share: Uuid) -> String {
    format!("shared-chats/{share}/")
}

impl SharedChats {
    pub fn new(pool: PgPool, objects: Arc<dyn Objects>, origin: String) -> Self {
        Self {
            pool,
            objects,
            origin,
            hub: Arc::default(),
            saves: Semaphore::new(SAVES),
            visitors: None,
            open: true,
        }
    }
    pub fn with_visitors(mut self, visitors: Option<Arc<dyn Visitors>>) -> Self {
        self.visitors = visitors;
        self
    }

    /// Being on without what it needs is a configuration error, so a deploy
    /// never offers links that can't work. While it is off, links that exist
    /// can still be stopped; `None` when there is nothing to stop them with.
    pub async fn from_env(
        store: &Store,
        pool: PgPool,
        objects: Option<Arc<dyn Objects>>,
        session: Option<Session>,
    ) -> anyhow::Result<Option<Arc<Self>>> {
        let on = std::env::var(FLAG).is_ok_and(|v| matches!(v.trim(), "1" | "true"));
        let objects = objects.filter(|objects| objects.supports_purge());
        let ready: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_rust_shared_chats') IS NOT NULL")
                .fetch_one(&pool)
                .await?;
        let visitors =
            store
                .workspace_directory
                .clone()
                .zip(session)
                .map(|(directory, session)| {
                    Arc::new(SignedIn { session, directory }) as Arc<dyn Visitors>
                });
        let origin = std::env::var("ZUSE_CLOUD_BROWSER_ORIGIN").unwrap_or_default();
        let origin = origin.trim().trim_end_matches('/');
        if on {
            anyhow::ensure!(ready, "Apply 0126_shared_chats.sql before setting {FLAG}");
            anyhow::ensure!(
                objects.is_some(),
                "{FLAG} requires purge-capable transcript storage"
            );
            anyhow::ensure!(
                origin.starts_with("https://"),
                "{FLAG} requires an HTTPS ZUSE_CLOUD_BROWSER_ORIGIN"
            );
        }
        Ok(objects.filter(|_| ready).map(|objects| {
            Arc::new(Self {
                open: on,
                ..Self::new(pool, objects, origin.to_owned()).with_visitors(visitors)
            })
        }))
    }
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub async fn create(
        self: &Arc<Self>,
        account: &str,
        request: Create,
    ) -> Result<Created, ApiError> {
        if !is_hash(&request.view_hash) || !is_hash(&request.host_hash) {
            return Err(ApiError::bad_request("invalid_shared_chat"));
        }
        let guests = self.guests(&request.audience)?;
        let expires_at = expiry(request.hours)?;
        let mut tx = self.pool.begin().await?;
        // Also makes counting and inserting one step for this account.
        crate::account_deletion::lock_active_account(&mut tx, account).await?;
        let (count, same): (i64, Option<i64>) = sqlx::query_as("SELECT count(*) FILTER (WHERE host_hash<>'' AND expires_at>$5),max(expires_at) FILTER (WHERE share_id=$2 AND view_hash=$3 AND host_hash=$4) FROM zuse_rust_shared_chats WHERE account_id=$1")
            .bind(account)
            .bind(request.id.to_string())
            .bind(&request.view_hash)
            .bind(&request.host_hash)
            .bind(now() - KEPT_MS)
            .fetch_one(&mut *tx)
            .await?;
        if same.is_none() {
            if count >= MAX_SHARES as i64 {
                return Err(ApiError::conflict("shared_chat_limit"));
            }
            let made = sqlx::query("INSERT INTO zuse_rust_shared_chats(share_id,account_id,view_hash,host_hash,created_at,expires_at,guests) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING")
                .bind(request.id.to_string())
                .bind(account)
                .bind(&request.view_hash)
                .bind(&request.host_hash)
                .bind(now())
                .bind(expires_at)
                .bind(&guests)
                .execute(&mut *tx)
                .await?
                .rows_affected();
            if made != 1 {
                return Err(ApiError::conflict("shared_chat_exists"));
            }
        }
        tx.commit().await?;
        // Beside the answer: storage can be slow, and the new link is ready.
        let (shared, account) = (self.clone(), account.to_owned());
        tokio::spawn(async move {
            if let Err(error) = shared.clear_old(&account).await {
                tracing::warn!(code = error.code, "Old shared chats were not all removed");
            }
        });
        Ok(Created {
            origin: self.origin.clone(),
            expires_at: same.unwrap_or(expires_at),
        })
    }

    /// Changes who a link opens for, or how long. One that ran out works again
    /// once it is extended.
    pub async fn update(
        &self,
        account: &str,
        share: Uuid,
        update: Update,
    ) -> Result<Updated, ApiError> {
        let guests = update
            .audience
            .as_ref()
            .map(|a| self.guests(a))
            .transpose()?;
        let expires_at = update.hours.map(expiry).transpose()?;
        let expires_at: Option<i64> = sqlx::query_scalar("UPDATE zuse_rust_shared_chats SET expires_at=coalesce($3,expires_at),guests=CASE WHEN $4 THEN $5 ELSE guests END WHERE share_id=$1 AND account_id=$2 AND host_hash<>'' RETURNING expires_at")
            .bind(share.to_string())
            .bind(account)
            .bind(expires_at)
            .bind(guests.is_some())
            .bind(guests.flatten())
            .fetch_optional(&self.pool)
            .await?;
        let expires_at = expires_at.ok_or_else(|| ApiError::not_found("shared_chat_ended"))?;
        self.hub.revise(share);
        Ok(Updated { expires_at })
    }
    /// The hashes to keep, or `None` for anyone.
    fn guests(&self, audience: &Audience) -> Result<Option<Vec<String>>, ApiError> {
        match audience {
            Audience::Anyone => Ok(None),
            Audience::People { .. } if self.visitors.is_none() => {
                Err(ApiError::unavailable("shared_chat_people_unavailable"))
            }
            Audience::People { guests }
                if (1..=MAX_GUESTS).contains(&guests.len())
                    && guests.iter().all(|guest| is_hash(guest)) =>
            {
                Ok(Some(guests.clone()))
            }
            Audience::People { .. } => Err(ApiError::bad_request("invalid_shared_chat")),
        }
    }

    /// Removes links that ran out long ago, whose computer never did, and what
    /// is left of stopped ones whose copy couldn't be removed at the time.
    async fn clear_old(&self, account: &str) -> Result<(), ApiError> {
        // Ended here and not one by one later: one that is extended in between
        // is either kept or found ended.
        let old: Vec<String> = sqlx::query_scalar("UPDATE zuse_rust_shared_chats SET view_hash='',host_hash='' WHERE account_id=$1 AND (expires_at<$2 OR host_hash='') RETURNING share_id")
            .bind(account)
            .bind(now() - KEPT_MS)
            .fetch_all(&self.pool)
            .await?;
        self.stop_each(account, &old).await
    }
    /// All of them end before any copy is removed, so storage that fails keeps
    /// none of them open, and one that fails doesn't hold up the others.
    async fn stop_each(&self, account: &str, shares: &[String]) -> Result<(), ApiError> {
        self.end_each(shares);
        let mut result = Ok(());
        for share in shares.iter().filter_map(|id| id.parse().ok()) {
            result = result.and(self.stop(account, share).await);
        }
        result
    }
    /// Ends the link at once, then removes the kept copy and the row. A
    /// failure after the first step leaves a link that no longer opens, and
    /// asking again finishes the rest.
    pub async fn stop(&self, account: &str, share: Uuid) -> Result<(), ApiError> {
        let closed = sqlx::query("UPDATE zuse_rust_shared_chats SET view_hash='',host_hash='' WHERE share_id=$1 AND account_id=$2")
            .bind(share.to_string())
            .bind(account)
            .execute(&self.pool)
            .await?
            .rows_affected();
        if closed == 0 {
            // Already gone, or someone else's: the same answer either way.
            return Ok(());
        }
        self.hub.end(share);
        // One that lands later would be missed by the purge below.
        for _ in 0..20 {
            if !self.hub.is_saving(share) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        if self.hub.is_saving(share) {
            return Err(ApiError::unavailable("shared_chat_cleanup_pending"));
        }
        let prefix = prefix(share);
        for _ in 0..8 {
            if self.objects.purge_prefix(&prefix).await? {
                sqlx::query("DELETE FROM zuse_rust_shared_chats WHERE share_id=$1")
                    .bind(share.to_string())
                    .execute(&self.pool)
                    .await?;
                return Ok(());
            }
        }
        Err(ApiError::unavailable("shared_chat_cleanup_pending"))
    }

    /// Every link an account has, for account deletion.
    pub(crate) async fn stop_all(&self, account: &str) -> Result<(), ApiError> {
        let shares = Self::revoke_all(&self.pool, account).await?;
        self.stop_each(account, &shares).await
    }
    /// The first step of [`Self::stop_all`]: no link opens anymore. Whoever is
    /// watching stays until [`Self::end_each`].
    pub(crate) async fn revoke_all(
        db: impl sqlx::PgExecutor<'_>,
        account: &str,
    ) -> Result<Vec<String>, ApiError> {
        Ok(sqlx::query_scalar("UPDATE zuse_rust_shared_chats SET view_hash='',host_hash='' WHERE account_id=$1 RETURNING share_id")
            .bind(account)
            .fetch_all(db)
            .await?)
    }
    pub(crate) fn end_each(&self, shares: &[String]) {
        for share in shares.iter().filter_map(|id| id.parse().ok()) {
            self.hub.end(share);
        }
    }

    /// Lets someone in, or says what is missing. Who they are is looked up only
    /// for a link that is for certain people, once its token has been shown.
    pub(crate) async fn admit_viewer(
        &self,
        share: Uuid,
        hello: &Hello,
        headers: &HeaderMap,
    ) -> Result<Result<Admitted, ToViewer>, ApiError> {
        type Row = (
            String,
            String,
            Option<String>,
            Option<i64>,
            i64,
            Option<Vec<String>>,
        );
        let row: Option<Row> = sqlx::query_as("SELECT view_hash,account_id,object_key,saved_at,expires_at,guests FROM zuse_rust_shared_chats WHERE share_id=$1")
            .bind(share.to_string())
            .fetch_optional(&self.pool)
            .await?;
        let Some((_, account, key, at, expires_at, guests)) =
            row.filter(|(expected, ..)| opens(expected, &hello.token))
        else {
            return Ok(Err(ToViewer::Ended));
        };
        if expires_at <= now() {
            return Ok(Err(ToViewer::Expired));
        }
        let name = match guests {
            None => match hello.name.as_deref().and_then(viewer_name) {
                Some(name) => name,
                None => return Ok(Err(ToViewer::Name)),
            },
            Some(guests) => {
                let visitor = match &self.visitors {
                    Some(visitors) => visitors.signed_in(headers).await?,
                    None => None,
                };
                let Some(VerifiedUser { name, email }) = visitor else {
                    return Ok(Err(ToViewer::SignIn));
                };
                if !guests.contains(&guest_hash(&share, &email)) {
                    return Ok(Err(ToViewer::NotInvited { email }));
                }
                viewer_name(&name).unwrap_or(email)
            }
        };
        Ok(Ok(Admitted {
            account,
            saved: key.zip(at).map(|(key, at)| Saved { key, at }),
            name,
            expires_at,
        }))
    }
    pub(crate) async fn saved(&self, share: Uuid) -> Result<Option<Saved>, ApiError> {
        let row: Option<(String, i64)> = sqlx::query_as("SELECT object_key,saved_at FROM zuse_rust_shared_chats WHERE share_id=$1 AND object_key IS NOT NULL")
            .bind(share.to_string())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|(key, at)| Saved { key, at }))
    }
    /// Whether this account's computer may send the share.
    pub(crate) async fn admit_host(
        &self,
        account: &str,
        share: Uuid,
        token: &str,
    ) -> Result<bool, ApiError> {
        let expected: Option<String> = sqlx::query_scalar(
            "SELECT host_hash FROM zuse_rust_shared_chats WHERE share_id=$1 AND account_id=$2",
        )
        .bind(share.to_string())
        .bind(account)
        .fetch_optional(&self.pool)
        .await?;
        Ok(expected.is_some_and(|expected| opens(&expected, token)))
    }

    /// Keeps a sealed snapshot in place of the previous one.
    pub(crate) async fn save(&self, saving: Saving, frame: &Held) -> Result<(), ApiError> {
        let share = saving.share;
        let _turn = self
            .saves
            .acquire()
            .await
            .map_err(|_| ApiError::unavailable("shared_chats_disabled"))?;
        let key = format!("{}{}", prefix(share), Uuid::new_v4());
        self.objects.put_archive(&key, &frame.bytes).await?;
        let at = now();
        // Refuses a link that was stopped while the copy was on its way.
        let previous: Result<Option<Option<String>>, _> = sqlx::query_scalar("WITH old AS (SELECT share_id,object_key FROM zuse_rust_shared_chats WHERE share_id=$1 AND host_hash<>'' AND $4 FOR UPDATE) UPDATE zuse_rust_shared_chats s SET object_key=$2,saved_at=$3 FROM old WHERE s.share_id=old.share_id RETURNING old.object_key")
            .bind(share.to_string())
            .bind(&key)
            .bind(at)
            .bind(!saving.is_outdated())
            .fetch_optional(&self.pool)
            .await;
        let (unused, result) = match previous {
            Ok(Some(previous)) => {
                if let Some(header) = Header::decode(&frame.bytes) {
                    let place = (header.stream, header.seq);
                    self.hub.saved(share, Saved { key, at }, place);
                }
                (previous, Ok(()))
            }
            Ok(None) => (Some(key), Err(ApiError::not_found("shared_chat_ended"))),
            // The row may name it after all: stopping the link removes it.
            Err(error) => (None, Err(error.into())),
        };
        if let Some(unused) = unused
            && let Err(error) = self.objects.delete_object(&unused).await
        {
            // Stopping the link removes everything under its prefix.
            tracing::warn!(code = error.code, "An old shared chat copy was not removed");
        }
        result
    }
}

fn opens(expected: &str, token: &str) -> bool {
    expected.as_bytes().ct_eq(hash(token).as_bytes()).into()
}
