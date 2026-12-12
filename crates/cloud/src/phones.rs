//! Cloud phones: Revyl iOS simulators and Android emulators that Zuse cloud starts for a
//! workspace's chats, proxies device actions to, and bills per minute in Zuse credit.
//! A workspace admin can turn phones off, or connect the workspace's own Revyl key so
//! phones bill that Revyl account instead. Registered only when [`FLAG`] is on.
//!
//! Lifecycle: `starting` (a task asks Revyl for a phone and waits for it) → `running`
//! → `stopping` (billing ends at once; the worker retries Revyl's stop) → `stopped`.
//! A start that fails is `failed`. [`Phones::sweep_once`] enforces the session limit,
//! stuck starts, spending holds, stop retries and settlement.
use crate::{billing, crypto::MasterKey, error::ApiError};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use zuse_protocol::cloud_billing::plans::PlanId;
use zuse_protocol::cloud_phones::{
    CloudPhone, MAX_SESSION_MS, PhoneBilling, PhoneSettings, PhoneState, RATE_MICROS_PER_MINUTE,
    StartPhone,
};
use zuse_revyl::{Client, Target};

pub const FLAG: &str = "ZUSE_CLOUD_PHONES";
pub fn enabled_from_env() -> bool {
    matches!(std::env::var(FLAG).as_deref(), Ok("1" | "true"))
}
/// How often the worker looks for phones to stop or settle.
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(30);
const START_TIMEOUT_MS: i64 = 10 * 60_000;
const CATALOG_TTL: Duration = Duration::from_secs(600);
const BATCH: i64 = 20;
const MAX_KEY_CHARS: usize = 512;
const MAX_STOP_ATTEMPTS: i32 = 20;
const SETTINGS_COLUMNS: &str = "enabled,sealed_key,key_epoch,key_hint";
const ROW: &str = "to_jsonb(zuse_cloud_phones)";

/// Who is asking: the billed owner, the member or runtime acting, and the cloud computer.
pub(crate) struct Caller {
    pub owner: String,
    pub actor: String,
    pub workspace: Option<String>,
    pub can_manage: bool,
}

pub struct Phones {
    pool: PgPool,
    revyl_url: String,
    /// Zuse's own Revyl account, for phones billed in credit.
    platform: Option<Client>,
    master: Option<MasterKey>,
    max_per_owner: i64,
    max_total: i64,
    poll: Duration,
    catalog: Mutex<std::collections::HashMap<String, (Instant, Vec<Target>)>>,
}

#[derive(serde::Deserialize)]
struct Row {
    phone_id: String,
    owner_id: String,
    chat_id: String,
    platform: String,
    model: String,
    os_version: String,
    billing: String,
    run_id: Option<String>,
    session_id: Option<String>,
    state: String,
    error: Option<String>,
    screen_width: Option<i32>,
    screen_height: Option<i32>,
    created_at: i64,
    ready_at: Option<i64>,
    ended_at: Option<i64>,
}
impl Row {
    fn parse(value: Value) -> Result<Self, ApiError> {
        serde_json::from_value(value)
            .map_err(|_| ApiError::unavailable("cloud_phone_record_invalid"))
    }
    fn view(&self) -> CloudPhone {
        CloudPhone {
            phone_id: self.phone_id.clone(),
            chat_id: self.chat_id.clone(),
            platform: self.platform.clone(),
            model: self.model.clone(),
            os_version: self.os_version.clone(),
            state: match self.state.as_str() {
                "starting" => PhoneState::Starting,
                "running" => PhoneState::Running,
                "stopping" => PhoneState::Stopping,
                "stopped" => PhoneState::Stopped,
                _ => PhoneState::Failed,
            },
            billing: billing_of(&self.billing),
            screen_width: self.screen_width.and_then(|v| u32::try_from(v).ok()),
            screen_height: self.screen_height.and_then(|v| u32::try_from(v).ok()),
            error: self.error.clone(),
            created_at: self.created_at,
            ready_at: self.ready_at,
            ended_at: self.ended_at,
        }
    }
}
fn billing_of(value: &str) -> PhoneBilling {
    if value == "own-key" {
        PhoneBilling::OwnKey
    } else {
        PhoneBilling::Credits
    }
}
fn billing_str(billing: PhoneBilling) -> &'static str {
    match billing {
        PhoneBilling::Credits => "credits",
        PhoneBilling::OwnKey => "own-key",
    }
}
fn key_context(owner: &str, epoch: i64) -> String {
    format!("cloud-phone-key:{owner}:{epoch}")
}
fn env_number(name: &str, default: i64) -> anyhow::Result<i64> {
    match std::env::var(name) {
        Ok(value) => {
            let n: i64 = value.parse()?;
            anyhow::ensure!((1..=1000).contains(&n), "{name} must be between 1 and 1000");
            Ok(n)
        }
        Err(_) => Ok(default),
    }
}

impl Phones {
    /// `None` unless [`FLAG`] is on. `REVYL_API_KEY` is Zuse's account for credit-billed
    /// phones; without it only workspaces with their own key can start phones.
    pub fn from_env(pool: PgPool) -> anyhow::Result<Option<Self>> {
        if !enabled_from_env() {
            return Ok(None);
        }
        let revyl_url = std::env::var("REVYL_API_URL")
            .ok()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| "https://backend.revyl.ai".into());
        let platform = std::env::var("REVYL_API_KEY")
            .ok()
            .filter(|k| !k.trim().is_empty())
            .map(|key| Client::new(&revyl_url, key.trim()));
        let master = match std::env::var("CLOUD_DATA_ENCRYPTION_KEY") {
            Ok(key) => Some(
                MasterKey::parse(&key)
                    .map_err(|_| anyhow::anyhow!("Invalid cloud data encryption key"))?,
            ),
            Err(_) => None,
        };
        Ok(Some(Self::new(
            pool,
            &revyl_url,
            platform,
            master,
            env_number("ZUSE_CLOUD_PHONES_MAX_PER_WORKSPACE", 2)?,
            env_number("ZUSE_CLOUD_PHONES_MAX_TOTAL", 10)?,
        )))
    }
    pub fn new(
        pool: PgPool,
        revyl_url: &str,
        platform: Option<Client>,
        master: Option<MasterKey>,
        max_per_owner: i64,
        max_total: i64,
    ) -> Self {
        Self {
            pool,
            revyl_url: revyl_url.into(),
            platform,
            master,
            max_per_owner,
            max_total,
            poll: Duration::from_secs(1),
            catalog: Mutex::new(Default::default()),
        }
    }
    #[cfg(test)]
    pub(crate) fn polling(mut self, poll: Duration) -> Self {
        self.poll = poll;
        self.platform = self.platform.map(|c| c.polling(poll));
        self
    }

    /// The owner's settings row, or the defaults (enabled, no own key).
    async fn settings_row<'e, E: sqlx::Executor<'e, Database = Postgres>>(
        db: E,
        owner: &str,
    ) -> Result<(bool, Option<String>, i64, Option<String>), ApiError> {
        let row: Option<(bool, Option<String>, i64, Option<String>)> = sqlx::query_as(&format!(
            "SELECT {SETTINGS_COLUMNS} FROM zuse_cloud_phone_settings WHERE owner_id=$1"
        ))
        .bind(owner)
        .fetch_optional(db)
        .await?;
        Ok(row.unwrap_or((true, None, 0, None)))
    }
    /// The Revyl client a phone with `billing` bills through.
    async fn client(&self, owner: &str, billing: PhoneBilling) -> Result<Client, ApiError> {
        match billing {
            PhoneBilling::Credits => self
                .platform
                .clone()
                .ok_or_else(|| ApiError::unavailable("cloud_phones_unavailable")),
            PhoneBilling::OwnKey => {
                let (_, sealed, epoch, _) = Self::settings_row(&self.pool, owner).await?;
                let sealed =
                    sealed.ok_or_else(|| ApiError::forbidden("cloud_phones_key_missing"))?;
                let master = self
                    .master
                    .as_ref()
                    .ok_or_else(|| ApiError::unavailable("cloud_phones_unavailable"))?;
                let key = master
                    .open_api(&key_context(owner, epoch), &sealed)
                    .map_err(|_| ApiError::unavailable("cloud_phones_unavailable"))?;
                let key = std::str::from_utf8(&key)
                    .map_err(|_| ApiError::unavailable("cloud_phones_unavailable"))?;
                let client = Client::new(&self.revyl_url, key);
                Ok(if cfg!(test) {
                    client.polling(self.poll)
                } else {
                    client
                })
            }
        }
    }
    async fn billing(&self, owner: &str) -> Result<PhoneBilling, ApiError> {
        let (_, sealed, _, _) = Self::settings_row(&self.pool, owner).await?;
        Ok(if sealed.is_some() {
            PhoneBilling::OwnKey
        } else {
            PhoneBilling::Credits
        })
    }

    pub(crate) async fn settings(
        &self,
        caller: &Caller,
        now: i64,
    ) -> Result<PhoneSettings, ApiError> {
        let (enabled, sealed, _, hint) = Self::settings_row(&self.pool, &caller.owner).await?;
        let billing = if sealed.is_some() {
            PhoneBilling::OwnKey
        } else {
            PhoneBilling::Credits
        };
        let running: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM zuse_cloud_phones WHERE owner_id=$1 AND state IN ('starting','running')")
            .bind(&caller.owner).fetch_one(&self.pool).await?;
        let reason = if !enabled {
            Some("cloud_phones_disabled")
        } else if billing == PhoneBilling::Credits {
            let mut tx = self.pool.begin().await?;
            let reason = self.credit_gate(&mut tx, &caller.owner, now).await.err();
            tx.rollback().await?;
            reason.map(|e| e.code)
        } else {
            None
        };
        Ok(PhoneSettings {
            enabled,
            can_manage: caller.can_manage,
            available: reason.is_none(),
            reason: reason.map(str::to_owned),
            billing,
            own_key_hint: hint,
            rate_micros_per_minute: RATE_MICROS_PER_MINUTE,
            max_phones: u32::try_from(self.max_per_owner).unwrap_or(u32::MAX),
            running: u32::try_from(running).unwrap_or(u32::MAX),
        })
    }
    /// Credit-billed phones need Zuse's Revyl account and a paid plan with capacity left.
    async fn credit_gate(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        if self.platform.is_none() {
            return Err(ApiError::unavailable("cloud_phones_unavailable"));
        }
        billing::require_entitled_capacity(tx, owner, now).await?;
        match billing::plans::current_plan(&mut **tx, owner, now).await? {
            Some(PlanId::CloudTrial) | None => {
                Err(ApiError::forbidden("cloud_phones_plan_required"))
            }
            Some(_) => Ok(()),
        }
    }
    pub(crate) async fn update(
        &self,
        caller: &Caller,
        enabled: bool,
        now: i64,
    ) -> Result<(), ApiError> {
        manage(caller)?;
        let mut tx = self.pool.begin().await?;
        crate::account_deletion::lock_active_account(&mut tx, &caller.owner).await?;
        sqlx::query("INSERT INTO zuse_cloud_phone_settings(owner_id,enabled,updated_at,updated_by) VALUES($1,$2,$3,$4) ON CONFLICT(owner_id) DO UPDATE SET enabled=$2,updated_at=$3,updated_by=$4")
            .bind(&caller.owner).bind(enabled).bind(now).bind(&caller.actor).execute(&mut *tx).await?;
        tx.commit().await?;
        if !enabled {
            self.stop_owner(&caller.owner, None, "An admin turned off cloud phones", now)
                .await?;
        }
        Ok(())
    }
    /// Connect the workspace's own Revyl key after checking Revyl accepts it.
    pub(crate) async fn connect_key(
        &self,
        caller: &Caller,
        api_key: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        manage(caller)?;
        let key = api_key.trim();
        if key.is_empty()
            || key.chars().count() > MAX_KEY_CHARS
            || key.chars().any(char::is_control)
        {
            return Err(ApiError::bad_request("cloud_phones_key_invalid"));
        }
        let master = self
            .master
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_phones_unavailable"))?;
        Client::new(&self.revyl_url, key)
            .targets()
            .await
            .map_err(|_| ApiError::bad_request("cloud_phones_key_rejected"))?;
        // Phones billed to the old account stop before the account changes.
        self.stop_owner(
            &caller.owner,
            None,
            "The workspace's Revyl account changed",
            now,
        )
        .await?;
        let mut tx = self.pool.begin().await?;
        crate::account_deletion::lock_active_account(&mut tx, &caller.owner).await?;
        let (_, _, epoch, _) = Self::settings_row(&mut *tx, &caller.owner).await?;
        let epoch = epoch + 1;
        let sealed = master
            .seal_api(&key_context(&caller.owner, epoch), key)
            .map_err(|_| ApiError::unavailable("cloud_phones_unavailable"))?;
        let hint: String = {
            let chars: Vec<char> = key.chars().collect();
            chars[chars.len().saturating_sub(4)..].iter().collect()
        };
        sqlx::query("INSERT INTO zuse_cloud_phone_settings(owner_id,enabled,sealed_key,key_epoch,key_hint,updated_at,updated_by) VALUES($1,true,$2,$3,$4,$5,$6) ON CONFLICT(owner_id) DO UPDATE SET sealed_key=$2,key_epoch=$3,key_hint=$4,updated_at=$5,updated_by=$6")
            .bind(&caller.owner).bind(sealed).bind(epoch).bind(format!("…{hint}")).bind(now).bind(&caller.actor).execute(&mut *tx).await?;
        tx.commit().await?;
        self.catalog
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&caller.owner);
        Ok(())
    }
    pub(crate) async fn disconnect_key(&self, caller: &Caller, now: i64) -> Result<(), ApiError> {
        manage(caller)?;
        self.stop_owner(
            &caller.owner,
            Some(PhoneBilling::OwnKey),
            "The workspace disconnected its Revyl account",
            now,
        )
        .await?;
        sqlx::query("UPDATE zuse_cloud_phone_settings SET sealed_key=NULL,key_hint=NULL,updated_at=$2,updated_by=$3 WHERE owner_id=$1")
            .bind(&caller.owner).bind(now).bind(&caller.actor).execute(&self.pool).await?;
        self.catalog
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&caller.owner);
        Ok(())
    }

    /// Models and OS versions the owner can start.
    pub(crate) async fn devices(&self, caller: &Caller) -> Result<Vec<Target>, ApiError> {
        let billing = self.billing(&caller.owner).await?;
        let cache_key = match billing {
            PhoneBilling::Credits => String::new(),
            PhoneBilling::OwnKey => caller.owner.clone(),
        };
        if let Some((at, targets)) = self
            .catalog
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cache_key)
            && at.elapsed() < CATALOG_TTL
        {
            return Ok(targets.clone());
        }
        let targets = self
            .client(&caller.owner, billing)
            .await?
            .targets()
            .await
            .map_err(|_| ApiError::unavailable("cloud_phones_unavailable"))?;
        self.catalog
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(cache_key, (Instant::now(), targets.clone()));
        Ok(targets)
    }

    pub(crate) async fn start(
        self: &Arc<Self>,
        caller: &Caller,
        request: StartPhone,
        now: i64,
    ) -> Result<CloudPhone, ApiError> {
        let platform = zuse_revyl::parse_platform(&request.platform)
            .ok_or_else(|| ApiError::bad_request("cloud_phone_invalid"))?;
        if request.chat_id.is_empty() || request.chat_id.len() > 200 {
            return Err(ApiError::bad_request("cloud_phone_invalid"));
        }
        let target = Target {
            platform,
            model: request.model,
            os_version: request.os_version,
        };
        if !self.devices(caller).await?.contains(&target) {
            return Err(ApiError::bad_request("cloud_phone_target_unknown"));
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('cloud-phones:'||$1,0))")
            .bind(&caller.owner)
            .execute(&mut *tx)
            .await?;
        crate::account_deletion::lock_active_account(&mut tx, &caller.owner).await?;
        let (enabled, sealed, epoch, _) = Self::settings_row(&mut *tx, &caller.owner).await?;
        if !enabled {
            return Err(ApiError::forbidden("cloud_phones_disabled"));
        }
        let billing = if sealed.is_some() {
            PhoneBilling::OwnKey
        } else {
            PhoneBilling::Credits
        };
        let live: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM zuse_cloud_phones WHERE owner_id=$1 AND state IN ('starting','running')")
            .bind(&caller.owner).fetch_one(&mut *tx).await?;
        if live >= self.max_per_owner {
            return Err(ApiError::conflict("cloud_phones_limit"));
        }
        if billing == PhoneBilling::Credits {
            self.credit_gate(&mut tx, &caller.owner, now).await?;
            // Zuse's Revyl account runs a fixed number of phones at once.
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('cloud-phones:credits',0))")
                .execute(&mut *tx)
                .await?;
            let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM zuse_cloud_phones WHERE billing='credits' AND state IN ('starting','running')")
                .fetch_one(&mut *tx).await?;
            if total >= self.max_total {
                return Err(ApiError::unavailable("cloud_phones_busy"));
            }
        }
        let id = format!("phone_{}", uuid::Uuid::new_v4().simple());
        let row: Value = sqlx::query_scalar(&format!("INSERT INTO zuse_cloud_phones(phone_id,owner_id,actor_id,chat_id,workspace_id,platform,model,os_version,billing,key_epoch,state,created_at,deadline_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,'starting',$11,$12) RETURNING {ROW}"))
            .bind(&id).bind(&caller.owner).bind(&caller.actor).bind(&request.chat_id).bind(&caller.workspace)
            .bind(zuse_revyl::platform_key(platform)).bind(&target.model).bind(&target.os_version)
            .bind(billing_str(billing)).bind((billing == PhoneBilling::OwnKey).then_some(epoch))
            .bind(now).bind(now + MAX_SESSION_MS).fetch_one(&mut *tx).await?;
        let row = Row::parse(row)?;
        tx.commit().await?;
        let phones = self.clone();
        let owner = caller.owner.clone();
        tokio::spawn(async move { phones.launch(&owner, &id, billing, target).await });
        Ok(row.view())
    }
    /// Asks Revyl for the phone and waits until it accepts input. A phone stopped while it
    /// started is stopped at Revyl as soon as its ids are known.
    async fn launch(&self, owner: &str, id: &str, billing: PhoneBilling, target: Target) {
        let client = match self.client(owner, billing).await {
            Ok(client) => client,
            Err(_) => {
                return self
                    .fail(id, None, "Cloud phones are not available right now")
                    .await;
            }
        };
        let begun = match client.begin(&target).await {
            Ok(begun) => begun,
            Err(error) => return self.fail(id, None, &format!("{error:#}")).await,
        };
        let recorded = sqlx::query("UPDATE zuse_cloud_phones SET run_id=$2,session_id=$3 WHERE phone_id=$1 AND state='starting'")
            .bind(id).bind(&begun.run).bind(&begun.session).execute(&self.pool).await;
        if !matches!(recorded, Ok(r) if r.rows_affected() == 1) {
            // Stopped (or the database failed) while Revyl started it.
            let _ = sqlx::query("UPDATE zuse_cloud_phones SET run_id=$2,session_id=$3,next_stop_at=$4 WHERE phone_id=$1 AND run_id IS NULL")
                .bind(id).bind(&begun.run).bind(&begun.session).bind(now_ms()).execute(&self.pool).await;
            client.stop_detached(begun);
            return;
        }
        match client.ready(&begun.run).await {
            Ok(screen) => {
                let size = |v: Option<u32>| v.and_then(|v| i32::try_from(v).ok());
                let ready = sqlx::query("UPDATE zuse_cloud_phones SET state='running',ready_at=$2,screen_width=$3,screen_height=$4 WHERE phone_id=$1 AND state='starting'")
                    .bind(id).bind(now_ms()).bind(size(screen.map(|s| s.0))).bind(size(screen.map(|s| s.1)))
                    .execute(&self.pool).await;
                if !matches!(ready, Ok(r) if r.rows_affected() == 1) {
                    client.stop_detached(begun);
                }
            }
            Err(error) => {
                self.fail(id, Some(&begun), &format!("{error:#}")).await;
                let _ = client.stop(&begun.run, &begun.session).await;
            }
        }
    }
    async fn fail(&self, id: &str, begun: Option<&zuse_revyl::Started>, error: &str) {
        let error: String = error.chars().take(500).collect();
        let now = now_ms();
        let _ = sqlx::query("UPDATE zuse_cloud_phones SET state='failed',error=$2,ended_at=$3,settled_at=$3,run_id=COALESCE(run_id,$4),session_id=COALESCE(session_id,$5) WHERE phone_id=$1 AND state='starting'")
            .bind(id).bind(error).bind(now).bind(begun.map(|b| b.run.clone())).bind(begun.map(|b| b.session.clone()))
            .execute(&self.pool).await;
    }

    async fn row(&self, owner: &str, id: &str) -> Result<Row, ApiError> {
        let value: Value = sqlx::query_scalar(&format!(
            "SELECT {ROW} FROM zuse_cloud_phones WHERE phone_id=$1 AND owner_id=$2"
        ))
        .bind(id)
        .bind(owner)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_phone_not_found"))?;
        Row::parse(value)
    }
    pub(crate) async fn get(&self, caller: &Caller, id: &str) -> Result<CloudPhone, ApiError> {
        Ok(self.row(&caller.owner, id).await?.view())
    }
    async fn running(&self, caller: &Caller, id: &str) -> Result<(Client, String), ApiError> {
        let row = self.row(&caller.owner, id).await?;
        let run = row
            .run_id
            .clone()
            .filter(|_| row.state == "running")
            .ok_or_else(|| ApiError::not_found("cloud_phone_not_found"))?;
        Ok((
            self.client(&caller.owner, billing_of(&row.billing)).await?,
            run,
        ))
    }
    pub(crate) async fn screenshot(&self, caller: &Caller, id: &str) -> Result<Vec<u8>, ApiError> {
        let (client, run) = self.running(caller, id).await?;
        let bytes = client
            .screenshot(&run)
            .await
            .map_err(|_| ApiError::unavailable("cloud_phone_unavailable"))?;
        if bytes.len() > 16 * 1024 * 1024 {
            return Err(ApiError::unavailable("cloud_phone_unavailable"));
        }
        Ok(bytes)
    }
    pub(crate) async fn act(
        &self,
        caller: &Caller,
        id: &str,
        action: &str,
        body: Value,
    ) -> Result<(), ApiError> {
        if !zuse_revyl::ACTIONS.contains(&action) || !(body.is_object() || body.is_null()) {
            return Err(ApiError::bad_request("cloud_phone_action_invalid"));
        }
        let (client, run) = self.running(caller, id).await?;
        let body = body
            .as_object()
            .filter(|o| !o.is_empty())
            .map(|o| Value::Object(o.clone()));
        client
            .act(&run, action, body)
            .await
            .map_err(|_| ApiError::conflict("cloud_phone_action_failed"))
    }
    /// Ends billing now, then asks Revyl to stop the phone.
    pub(crate) async fn stop(
        &self,
        caller: &Caller,
        id: &str,
        now: i64,
    ) -> Result<CloudPhone, ApiError> {
        self.row(&caller.owner, id).await?;
        self.end(id, None, now).await?;
        Ok(self.row(&caller.owner, id).await?.view())
    }
    pub(crate) async fn stop_owner(
        &self,
        owner: &str,
        billing: Option<PhoneBilling>,
        reason: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let ids: Vec<String> = sqlx::query_scalar("SELECT phone_id FROM zuse_cloud_phones WHERE owner_id=$1 AND state IN ('starting','running') AND ($2::text IS NULL OR billing=$2)")
            .bind(owner).bind(billing.map(billing_str)).fetch_all(&self.pool).await?;
        for id in ids {
            self.end(&id, Some(reason), now).await?;
        }
        Ok(())
    }
    /// Mark a live phone `stopping` (billing ends at `now`), stop it at Revyl, and settle it.
    async fn end(&self, id: &str, reason: Option<&str>, now: i64) -> Result<(), ApiError> {
        let ended: Option<Value> = sqlx::query_scalar(&format!("UPDATE zuse_cloud_phones SET state='stopping',ended_at=$2,next_stop_at=$2,error=COALESCE($3,error) WHERE phone_id=$1 AND state IN ('starting','running') RETURNING {ROW}"))
            .bind(id).bind(now).bind(reason).fetch_optional(&self.pool).await?;
        if let Some(row) = ended.map(Row::parse).transpose()? {
            self.stop_at_revyl(&row, now).await;
            self.settle(&row.phone_id, now).await?;
        }
        Ok(())
    }
    async fn stop_at_revyl(&self, row: &Row, now: i64) {
        let stopped = match &row.run_id {
            // Not begun yet: the start task stops it once Revyl answers.
            None if row.created_at > now - START_TIMEOUT_MS => return,
            None => true,
            Some(run) => match self.client(&row.owner_id, billing_of(&row.billing)).await {
                Ok(client) => client
                    .stop(run, row.session_id.as_deref().unwrap_or_default())
                    .await
                    .is_ok(),
                Err(_) => false,
            },
        };
        let _ = if stopped {
            sqlx::query("UPDATE zuse_cloud_phones SET state='stopped',next_stop_at=NULL WHERE phone_id=$1 AND state='stopping'")
                .bind(&row.phone_id).execute(&self.pool).await
        } else {
            sqlx::query("UPDATE zuse_cloud_phones SET stop_attempts=stop_attempts+1,next_stop_at=$2+LEAST(1800000,30000*power(2,LEAST(stop_attempts,6))::bigint),state=CASE WHEN stop_attempts+1>=$3 THEN 'stopped' ELSE state END WHERE phone_id=$1 AND state='stopping'")
                .bind(&row.phone_id).bind(now).bind(MAX_STOP_ATTEMPTS).execute(&self.pool).await
        };
    }
    /// Bill a finished credit phone once, from ready to stop.
    async fn settle(&self, id: &str, now: i64) -> Result<(), ApiError> {
        let mut tx = self.pool.begin().await?;
        let row: Option<(String, String, Option<i64>, Option<i64>)> = sqlx::query_as("SELECT owner_id,billing,ready_at,ended_at FROM zuse_cloud_phones WHERE phone_id=$1 AND settled_at IS NULL AND ended_at IS NOT NULL FOR UPDATE")
            .bind(id).fetch_optional(&mut *tx).await?;
        let Some((owner, billing, ready, ended)) = row else {
            return Ok(());
        };
        if billing == "credits"
            && let (Some(ready), Some(ended)) = (ready, ended)
            && billing::phones::settle_phone(&mut tx, &owner, id, ready, ended, now).await?
                == billing::phones::Settled::Nothing
        {
            tracing::warn!(
                code = "cloud_phone_unbilled",
                "Cloud phone had no plan period to bill"
            );
        }
        sqlx::query("UPDATE zuse_cloud_phones SET settled_at=$2 WHERE phone_id=$1")
            .bind(id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// One worker pass; `true` when it found work, so the caller can run again at once.
    pub async fn sweep_once(&self, now: i64) -> Result<bool, ApiError> {
        let mut found = false;
        let expired: Vec<(String, String)> = sqlx::query_as("SELECT phone_id,CASE WHEN state='starting' AND created_at<=$2 THEN 'The cloud phone did not start in time' ELSE 'Cloud phones stop after 60 minutes' END FROM zuse_cloud_phones WHERE state IN ('starting','running') AND (deadline_at<=$1 OR (state='starting' AND created_at<=$2)) ORDER BY deadline_at LIMIT $3")
            .bind(now).bind(now - START_TIMEOUT_MS).bind(BATCH).fetch_all(&self.pool).await?;
        // Spending holds pause credit phones like they pause computers.
        let held: Vec<(String, String)> = sqlx::query_as("SELECT f.phone_id,'Cloud phones paused: out of credit or at the spending cap' FROM zuse_cloud_phones f JOIN api_cloud_billing_periods p ON p.account_id=f.owner_id AND p.period_start<=$1 AND p.period_end>$1 WHERE f.billing='credits' AND f.state IN ('starting','running') AND p.usage_hold LIMIT $2")
            .bind(now).bind(BATCH).fetch_all(&self.pool).await.unwrap_or_default();
        for (id, reason) in expired.into_iter().chain(held) {
            found = true;
            self.end(&id, Some(&reason), now).await?;
        }
        let retries: Vec<Value> = sqlx::query_scalar(&format!("SELECT {ROW} FROM zuse_cloud_phones WHERE state='stopping' AND next_stop_at<=$1 ORDER BY next_stop_at LIMIT $2"))
            .bind(now).bind(BATCH).fetch_all(&self.pool).await?;
        for row in retries {
            let row = Row::parse(row)?;
            found = true;
            self.stop_at_revyl(&row, now).await;
        }
        let unsettled: Vec<String> = sqlx::query_scalar("SELECT phone_id FROM zuse_cloud_phones WHERE settled_at IS NULL AND billing='credits' AND ended_at IS NOT NULL ORDER BY ended_at LIMIT $1")
            .bind(BATCH).fetch_all(&self.pool).await?;
        for id in unsettled {
            found = true;
            self.settle(&id, now).await?;
        }
        Ok(found)
    }
}
fn manage(caller: &Caller) -> Result<(), ApiError> {
    if caller.can_manage {
        Ok(())
    } else {
        Err(ApiError::forbidden("cloud_phones_admin_required"))
    }
}
fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests;
