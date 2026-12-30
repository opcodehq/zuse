//! Encrypted command delivery into the existing engine queue and SQLite receipts.
pub mod cold_recovery;
mod intern_call;
mod pacing;
use crate::{Authority, authority::Failure, now_ms};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, OsRng, Payload, rand_core::RngCore},
};
use anyhow::{Result, bail, ensure};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use hmac::{Hmac, Mac};
pub use intern_call::run_intern_call;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;
use zuse_protocol::{
    cloud::CloudRuntimeBootstrap,
    cloud_commands::{
        AcknowledgmentState, CloudSessionCommand, CommandEnvelope, LeasePage,
        RuntimeAcknowledgment, RuntimeLease,
    },
};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSend {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<zuse_protocol::slack::MessageSource>,
    pub command_id: String,
    pub session_id: String,
    pub client_message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<ComposerInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_goal: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_options: Option<BTreeMap<String, String>>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerInput {
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Value>,
    #[serde(default)]
    pub file_refs: Vec<Value>,
    #[serde(default)]
    pub skill_refs: Vec<Value>,
    #[serde(default)]
    pub annotations: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_goal: Option<bool>,
}
impl MessageSend {
    pub fn prompt(&self) -> &str {
        self.input
            .as_ref()
            .map(|v| v.text.as_str())
            .or(self.text.as_deref())
            .unwrap_or("")
    }
    fn limitation(&self) -> Option<&'static str> {
        if self.as_goal == Some(true)
            || self.input.as_ref().is_some_and(|v| v.as_goal == Some(true))
        {
            return Some("command-goal-mode-not-supported");
        }
        if let Some(input) = &self.input {
            if !input.attachments.is_empty() {
                return Some("command-dependencies-not-supported");
            }
            if !input.file_refs.is_empty()
                || !input.skill_refs.is_empty()
                || !input.annotations.is_empty()
            {
                return Some("command-context-import-required");
            }
        }
        None
    }
}
/// A delivered command refused before anything on this computer changed: no
/// engine queue entry, progress row, conversation or settings write, or
/// imported file. Only this error becomes a definitive `Rejected`
/// acknowledgment carrying its code; every other admission failure stays
/// `OutcomeUnknown`, because the command might have started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmissionRejected(pub &'static str);
impl std::fmt::Display for AdmissionRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for AdmissionRejected {}
/// Refuse a command definitively. Call only before any side effect.
pub fn reject(code: &'static str) -> anyhow::Error {
    AdmissionRejected(code).into()
}
/// `ensure!` for checks that run before any side effect.
pub fn require(ok: bool, code: &'static str) -> Result<()> {
    if ok { Ok(()) } else { Err(reject(code)) }
}
enum DecodedCommand {
    Message(Box<MessageSend>),
    Session(Box<CloudSessionCommand>),
    InternCall(Box<zuse_protocol::intern_relay::Call>),
}
impl DecodedCommand {
    fn expired(&self) -> bool {
        matches!(self,Self::Session(command) if command.expires_at.is_some_and(|expiry|expiry<=now_ms()))
    }
}
#[async_trait]
pub trait Executor: Send + Sync {
    /// Prevent a missing terminal receipt from being executed anew. An already
    /// active engine action may finish; its identity is never redispatched.
    async fn quarantine(&self, _session: &str, _command: &str, _fingerprint: &str) -> Result<()> {
        Ok(())
    }

    /// A Stop ended this command's admission, which is dropped by now. When
    /// it is certain that the command never entered the conversation's queue,
    /// and so never reached an agent, end its turn as stopped: `true`. `false`
    /// when that is not certain.
    async fn stopped_unsent(
        &self,
        _payload: &CloudSessionCommand,
        _fingerprint: &str,
        _created_at: i64,
    ) -> Result<bool> {
        Ok(false)
    }

    /// Read proof only. A missing proof must never execute work without a fresh lease.
    /// Whether this command's admission ended while its launch still waited
    /// for the server to take its start: it never launched, and never will.
    async fn never_launched(&self, _command: &str) -> Result<bool> {
        Ok(false)
    }
    async fn admitted(&self, payload: &MessageSend, fingerprint: &str) -> Result<bool>;
    async fn native_admitted(
        &self,
        payload: &CloudSessionCommand,
        fingerprint: &str,
    ) -> Result<bool>;
    async fn admit_native(
        &self,
        payload: &CloudSessionCommand,
        fingerprint: &str,
        created_at: i64,
    ) -> Result<()>;
    /// The place the server gave a command among this computer's, before it is
    /// admitted.
    async fn place(&self, _session: &str, _command: &str, _place: i64) -> Result<()> {
        Ok(())
    }
    /// Must durably admit to the canonical engine queue, retaining the command ID.
    async fn admit(&self, payload: &MessageSend, fingerprint: &str, created_at: i64) -> Result<()>;
    /// Run an Intern call the server relayed (see `intern_call`) and return
    /// its reply. A computer without Interns refuses it before any effect.
    async fn admit_intern_call(
        &self,
        _call: &zuse_protocol::intern_relay::Call,
        _fingerprint: &str,
    ) -> Result<zuse_protocol::intern_relay::Reply> {
        Err(reject("intern-call-unsupported"))
    }
}
pub struct CommandKey(Zeroizing<[u8; 32]>);
impl CommandKey {
    pub fn parse(encoded: &str) -> Result<Self> {
        let bytes = Zeroizing::new(
            B64.decode(encoded)
                .map_err(|_| anyhow::anyhow!("command-key-invalid"))?,
        );
        Ok(Self(Zeroizing::new(
            bytes
                .as_slice()
                .try_into()
                .map_err(|_| anyhow::anyhow!("command-key-invalid"))?,
        )))
    }
    pub fn fingerprint(&self, plaintext: &[u8]) -> String {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(self.0.as_slice()).expect("32-byte key");
        mac.update(plaintext);
        format!("hmac-sha256:{}", B64.encode(mac.finalize().into_bytes()))
    }
    pub fn encrypt(
        &self,
        envelope: &CommandEnvelope,
        plaintext: &[u8],
    ) -> Result<(String, String)> {
        ensure!(plaintext.len() <= 128 * 1024, "command-payload-too-large");
        let cipher = Aes256Gcm::new_from_slice(self.0.as_slice()).expect("32-byte key");
        let mut iv = [0u8; 12];
        OsRng.fill_bytes(&mut iv);
        let bytes = cipher
            .encrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: plaintext,
                    aad: &envelope.additional_data(),
                },
            )
            .map_err(|_| anyhow::anyhow!("command-encryption-failed"))?;
        Ok((B64.encode(iv), B64.encode(bytes)))
    }
    /// Open the result a computer sealed into its acknowledgment of `envelope`.
    pub fn decrypt_result(
        &self,
        envelope: &CommandEnvelope,
        iv: &str,
        ciphertext: &str,
    ) -> Result<Zeroizing<Vec<u8>>> {
        let iv = B64
            .decode(iv)
            .map_err(|_| anyhow::anyhow!("command-result-invalid"))?;
        ensure!(iv.len() == 12, "command-result-invalid");
        let ciphertext = B64
            .decode(ciphertext)
            .map_err(|_| anyhow::anyhow!("command-result-invalid"))?;
        let cipher = Aes256Gcm::new_from_slice(self.0.as_slice()).expect("32-byte key");
        Ok(Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&iv),
                    Payload {
                        msg: &ciphertext,
                        aad: &envelope.additional_data(),
                    },
                )
                .map_err(|_| anyhow::anyhow!("command-result-invalid"))?,
        ))
    }
    pub fn decrypt(&self, envelope: &CommandEnvelope) -> Result<Zeroizing<Vec<u8>>> {
        ensure!(envelope.eligible(), "command-schema-not-supported");
        let iv = B64
            .decode(&envelope.iv)
            .map_err(|_| anyhow::anyhow!("command-decryption-failed"))?;
        ensure!(iv.len() == 12, "command-decryption-failed");
        let ciphertext = B64
            .decode(&envelope.ciphertext)
            .map_err(|_| anyhow::anyhow!("command-decryption-failed"))?;
        let cipher = Aes256Gcm::new_from_slice(self.0.as_slice()).expect("32-byte key");
        let bytes = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&iv),
                    Payload {
                        msg: &ciphertext,
                        aad: &envelope.additional_data(),
                    },
                )
                .map_err(|_| anyhow::anyhow!("command-decryption-failed"))?,
        );
        ensure!(bytes.len() <= 128 * 1024, "command-payload-too-large");
        // Verify the keyed identity independently of AES-GCM's authenticated metadata.
        let tag = envelope
            .fingerprint
            .strip_prefix("hmac-sha256:")
            .and_then(|v| B64.decode(v).ok())
            .ok_or_else(|| anyhow::anyhow!("command-fingerprint-mismatch"))?;
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(self.0.as_slice()).expect("32-byte key");
        mac.update(&bytes);
        mac.verify_slice(&tag)
            .map_err(|_| anyhow::anyhow!("command-fingerprint-mismatch"))?;
        Ok(bytes)
    }
}
struct Receipts(Mutex<Connection>);
impl Receipts {
    fn open(path: &Path) -> Result<Self> {
        // Storage admission has already verified this existing database. Never create another one.
        let connection =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.execute_batch("CREATE TABLE IF NOT EXISTS zuse_cloud_command_receipts (command_id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL,session_id TEXT NOT NULL,storage_incarnation_id TEXT NOT NULL,fingerprint TEXT NOT NULL,envelope TEXT NOT NULL,lease_json TEXT NOT NULL,acknowledgment TEXT,delivered INTEGER NOT NULL DEFAULT 0);")?;
        Ok(Self(Mutex::new(connection)))
    }
    fn bind(&self, lease: &RuntimeLease) -> Result<Option<RuntimeAcknowledgment>> {
        let db = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("runtime-receipt-store-unavailable"))?;
        db.execute("INSERT OR IGNORE INTO zuse_cloud_command_receipts(command_id,workspace_id,session_id,storage_incarnation_id,fingerprint,envelope,lease_json) VALUES (?1,?2,?3,?4,?5,?6,?7)",params![lease.command.command_id,lease.command.workspace_id,lease.command.session_id,lease.storage_incarnation_id,lease.command.fingerprint,serde_json::to_string(&lease.command)?,serde_json::to_string(lease)?])?;
        let row:(String,String,String,String,Option<String>)=db.query_row("SELECT workspace_id,session_id,storage_incarnation_id,fingerprint,acknowledgment FROM zuse_cloud_command_receipts WHERE command_id=?1",[&lease.command.command_id],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)))?;
        ensure!(
            row.0 == lease.command.workspace_id
                && row.1 == lease.command.session_id
                && row.2 == lease.storage_incarnation_id
                && row.3 == lease.command.fingerprint,
            "runtime-receipt-invalid"
        );
        let saved: String = db.query_row(
            "SELECT envelope FROM zuse_cloud_command_receipts WHERE command_id=?1",
            [&lease.command.command_id],
            |row| row.get(0),
        )?;
        let saved: CommandEnvelope = serde_json::from_str(&saved)?;
        ensure!(
            saved.actor == lease.command.actor,
            "runtime-receipt-author-mismatch"
        );
        db.execute(
            "UPDATE zuse_cloud_command_receipts SET lease_json=?2 WHERE command_id=?1",
            params![lease.command.command_id, serde_json::to_string(lease)?],
        )?;
        row.4
            .map(|v| serde_json::from_str(&v).map_err(Into::into))
            .transpose()
    }
    fn save(&self, ack: &RuntimeAcknowledgment) -> Result<()> {
        let db = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("runtime-receipt-store-unavailable"))?;
        let changed=db.execute("UPDATE zuse_cloud_command_receipts SET acknowledgment=?2,delivered=0 WHERE command_id=?1 AND fingerprint=?3",params![ack.command_id,serde_json::to_string(ack)?,ack.fingerprint])?;
        ensure!(changed == 1, "runtime-receipt-invalid");
        Ok(())
    }
    fn unfinished(&self) -> Result<Vec<RuntimeLease>> {
        let db = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("runtime-receipt-store-unavailable"))?;
        let mut statement=db.prepare("SELECT lease_json FROM zuse_cloud_command_receipts WHERE acknowledgment IS NULL LIMIT 256")?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|v| Ok(serde_json::from_str(&v?)?))
            .collect()
    }
    fn pending(&self) -> Result<Vec<RuntimeAcknowledgment>> {
        let db = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("runtime-receipt-store-unavailable"))?;
        let mut statement=db.prepare("SELECT acknowledgment FROM zuse_cloud_command_receipts WHERE acknowledgment IS NOT NULL AND delivered=0 LIMIT 256")?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|v| Ok(serde_json::from_str(&v?)?))
            .collect()
    }
    fn delivered(&self, ack: &RuntimeAcknowledgment) -> Result<()> {
        self.0.lock().map_err(|_|anyhow::anyhow!("runtime-receipt-store-unavailable"))?.execute("UPDATE zuse_cloud_command_receipts SET delivered=1 WHERE command_id=?1 AND acknowledgment=?2",params![ack.command_id,serde_json::to_string(ack)?])?;
        Ok(())
    }
}
pub struct Mailbox {
    key: CommandKey,
    receipts: Receipts,
    executor: Arc<dyn Executor>,
    workspace: String,
    incarnation: String,
    sandbox: String,
    generation: i64,
    organization: Option<String>,
    canonical: bool,
    swap_token: std::sync::Mutex<Option<String>>,
    /// This process replaced the previous one in a planned in-place update
    /// swap; see [`Start`].
    start: Start,
    push: Arc<zuse_rpc::cloud::CommandPush>,
}
/// How this runtime process began. After a planned in-place update swap the
/// previous process stopped at a boundary it chose: execution was closed, so
/// a command it admitted but never claimed did not reach an agent and is
/// carried, not declared lost.
///
/// The claim is durable, so the same holds after any restart on this disk; but
/// after a crash or a cold boot the server may have given such a command up,
/// and offered it again. It is carried then only when the server says it keeps
/// them ([`Start::Redeliver`]), and quarantined otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Cold,
    AfterUpdateSwap,
    Redeliver,
}
impl Start {
    /// Whether an unclaimed command is carried.
    pub(crate) fn carries(self) -> bool {
        self != Self::Cold
    }
}
// Captured by the guest's single-threaded main, before it clears the environment.
static STARTUP_SWAP_TOKEN: std::sync::OnceLock<std::sync::Mutex<Option<String>>> =
    std::sync::OnceLock::new();

static STARTED_BY_UPDATE_SWAP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

pub fn initialize_swap_token(token: Option<String>) {
    let _ = STARTED_BY_UPDATE_SWAP.set(token.is_some());
    let _ = STARTUP_SWAP_TOKEN.set(std::sync::Mutex::new(token));
}

/// How this process began: the previous runtime execs its successor with a
/// swap token only from a planned in-place update swap.
pub fn process_start(bootstrap: &CloudRuntimeBootstrap) -> Start {
    if STARTED_BY_UPDATE_SWAP.get().copied().unwrap_or(false) {
        Start::AfterUpdateSwap
    } else if bootstrap
        .extra
        .get(zuse_protocol::cloud_task_commands::REDELIVER_FIELD)
        == Some(&json!(true))
    {
        Start::Redeliver
    } else {
        Start::Cold
    }
}

impl Mailbox {
    pub fn new(
        path: &Path,
        bootstrap: &CloudRuntimeBootstrap,
        key: CommandKey,
        executor: Arc<dyn Executor>,
    ) -> Result<Self> {
        Ok(Self {
            swap_token: std::sync::Mutex::new(
                STARTUP_SWAP_TOKEN
                    .get()
                    .and_then(|slot| slot.lock().unwrap().take()),
            ),
            canonical: bootstrap.extra.get("commandAdmissionVersion") == Some(&json!(2))
                && bootstrap.extra.get("commandDeliveryMode")
                    == Some(&json!(zuse_protocol::cloud_task_commands::MODE)),
            key,
            receipts: Receipts::open(path)?,
            executor,
            workspace: bootstrap.workspace_id.clone(),
            incarnation: bootstrap
                .runtime_storage
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("runtime-storage-missing"))?
                .storage_incarnation_id
                .clone(),
            sandbox: bootstrap
                .extra
                .get("providerSandboxId")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("runtime-provider-sandbox-missing"))?
                .into(),
            generation: bootstrap.runtime_generation,
            organization: bootstrap
                .zuse_account_id
                .strip_prefix("organization:")
                .map(str::to_owned),
            start: process_start(bootstrap),
            push: zuse_rpc::cloud::command_push().clone(),
        })
    }
    /// Recover receipts as a process that began with `start`.
    pub fn with_start(mut self, start: Start) -> Self {
        self.start = start;
        self
    }
    /// Take lease hints from `push` instead of this process's gateway.
    pub fn with_command_push(mut self, push: Arc<zuse_rpc::cloud::CommandPush>) -> Self {
        self.push = push;
        self
    }
    /// Admit a command. Only an Intern call has a reply for its acknowledgment.
    async fn admit(
        &self,
        command: &DecodedCommand,
        fingerprint: &str,
        created_at: i64,
    ) -> Result<Option<zuse_protocol::intern_relay::Reply>> {
        match command {
            DecodedCommand::Message(command) => self
                .executor
                .admit(command, fingerprint, created_at)
                .await
                .map(|()| None),
            DecodedCommand::Session(command) => self
                .executor
                .admit_native(command, fingerprint, created_at)
                .await
                .map(|()| None),
            DecodedCommand::InternCall(call) => self
                .executor
                .admit_intern_call(call, fingerprint)
                .await
                .map(Some),
        }
    }
    /// Admit, waiting out a closed execution boundary. An update swap that
    /// gave up (or a CLI adoption) reopens it within seconds; until the lease
    /// ends that is not a failure, and must not leave the message "outcome
    /// unknown" when nothing ran (ZUSE-303).
    async fn admit_until_open(
        &self,
        command: &DecodedCommand,
        fingerprint: &str,
        created_at: i64,
        lease: &RuntimeLease,
    ) -> Result<Option<zuse_protocol::intern_relay::Reply>> {
        loop {
            match self.admit(command, fingerprint, created_at).await {
                Err(error)
                    if execution_parked(&error)
                        && now_ms() + PARKED_RETRY_MS < lease.lease_deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(PARKED_RETRY_MS as u64)).await;
                }
                result => return result,
            }
        }
    }
    async fn recover(&self) -> Result<()> {
        for lease in self.receipts.unfinished()? {
            ensure!(
                lease.command.workspace_id == self.workspace
                    && lease.storage_incarnation_id == self.incarnation,
                "runtime-receipt-invalid"
            );
            // Leased to this computer before it was started again: the server
            // leases it once more under this generation.
            if self.start == Start::Redeliver
                && (lease.runtime_generation < self.generation
                    || lease.provider_sandbox_id != self.sandbox)
            {
                continue;
            }
            // Its admission was cut short: admit it again under its identity
            // (the queue keeps one entry per command, and one an agent
            // already got is not run twice) instead of losing it (ZUSE-303).
            if self.start.carries()
                && lease.runtime_generation == self.generation
                && lease.provider_sandbox_id == self.sandbox
            {
                tracing::info!(
                    command = %lease.command.command_id,
                    kind = %lease.command.kind,
                    "Message admission interrupted by a restart; admitting it again"
                );
                self.admit_lease(&lease, false).await?;
                continue;
            }
            if let Ok(_payload) = self.decode(&lease.command) {
                self.executor
                    .quarantine(
                        &lease.command.session_id,
                        &lease.command.command_id,
                        &execution_identity(&lease.command, self.organization.as_deref())?,
                    )
                    .await?;
            }
            self.receipts.save(&RuntimeAcknowledgment {
                command_id: lease.command.command_id,
                lease_token: lease.lease_token,
                fingerprint: lease.command.fingerprint,
                state: AcknowledgmentState::OutcomeUnknown,
                category: Some("runtime-process-lost-before-terminal-ack".into()),
                result_iv: None,
                result_ciphertext: None,
            })?;
        }
        Ok(())
    }
    pub async fn apply(&self, lease: &RuntimeLease) -> Result<Option<RuntimeAcknowledgment>> {
        ensure!(
            lease.command.workspace_id == self.workspace
                && lease.runtime_generation == self.generation
                && lease.provider_sandbox_id == self.sandbox
                && lease.storage_incarnation_id == self.incarnation,
            "runtime-mailbox-lease-fenced"
        );
        let existing = self.receipts.bind(lease)?;
        if let Some(mut ack) = existing {
            ack.lease_token = lease.lease_token.clone();
            self.receipts.save(&ack)?;
            return Ok(Some(ack));
        }
        self.admit_lease(lease, true).await
    }
    /// Admit a bound lease and save its acknowledgment. `live` is a lease
    /// this process just took: it must still be valid when admission starts
    /// and ends. A lease replayed after an update swap was valid when the
    /// previous process took it, and the server leased nothing since.
    async fn admit_lease(
        &self,
        lease: &RuntimeLease,
        live: bool,
    ) -> Result<Option<RuntimeAcknowledgment>> {
        if live && now_ms() >= lease.lease_deadline {
            tracing::warn!(
                command = %lease.command.command_id,
                kind = %lease.command.kind,
                "Message lease expired before admission; the server delivers it again"
            );
            return Ok(None);
        }
        let mut ack = RuntimeAcknowledgment {
            command_id: lease.command.command_id.clone(),
            lease_token: lease.lease_token.clone(),
            fingerprint: lease.command.fingerprint.clone(),
            state: AcknowledgmentState::Rejected,
            category: None,
            result_iv: None,
            result_ciphertext: None,
        };
        let payload = self.decode(&lease.command);
        match payload {
            Ok(payload) => {
                if payload.expired() {
                    ack.state = AcknowledgmentState::Expired;
                    ack.category = Some("command-expired".into());
                    self.receipts.save(&ack)?;
                    return Ok(Some(ack));
                }
                let result = json!({"commandId":lease.command.command_id,"result":null});
                let (iv, ciphertext) = self
                    .key
                    .encrypt(&lease.command, result.to_string().as_bytes())?;
                if live && now_ms() >= lease.lease_deadline {
                    return Ok(None);
                }
                let identity = execution_identity(&lease.command, self.organization.as_deref())?;
                self.executor
                    .place(
                        &lease.command.session_id,
                        &lease.command.command_id,
                        lease.workspace_sequence,
                    )
                    .await?;
                let admission =
                    self.admit_until_open(&payload, &identity, lease.command.created_at, lease);
                let result = if self.canonical || !live {
                    // Inputs may require object I/O. A stale delivery lease must
                    // not silently admit new work after that wait. Timeout keeps
                    // the persisted receipt uncertain, never eligible for replay.
                    let budget = if live {
                        lease.lease_deadline.saturating_sub(now_ms()).max(0)
                    } else {
                        REPLAY_ADMISSION_MS
                    };
                    tokio::time::timeout(Duration::from_millis(budget as u64), admission)
                        .await
                        .map_err(|_| anyhow::anyhow!("runtime_admission_lease_expired"))
                        .and_then(|result| result)
                } else {
                    admission.await
                };
                match result {
                    Ok(reply) => {
                        ack.state = AcknowledgmentState::Applied;
                        let (iv, ciphertext) = reply
                            .and_then(|reply| intern_call::seal(&self.key, &lease.command, &reply))
                            .unwrap_or((iv, ciphertext));
                        ack.result_iv = Some(iv);
                        ack.result_ciphertext = Some(ciphertext);
                    }
                    Err(error) => match error.downcast_ref::<AdmissionRejected>() {
                        // Refused before any side effect: nothing ran, so the
                        // server may fail the command and admit the next one.
                        Some(AdmissionRejected(code)) => {
                            tracing::warn!(
                                command = %lease.command.command_id,
                                kind = %lease.command.kind,
                                code,
                                "Message refused by this computer"
                            );
                            ack.category = Some((*code).into())
                        }
                        // The server can only report "outcome unknown"; this
                        // line is the one place the cause is kept.
                        None => {
                            tracing::warn!(
                                command = %lease.command.command_id,
                                kind = %lease.command.kind,
                                error = %format!("{error:#}"),
                                "Message admission failed; outcome unknown"
                            );
                            ack.state = AcknowledgmentState::OutcomeUnknown;
                            // Unlaunched, it reads as lost before it started:
                            // the server runs the message again by itself.
                            let unlaunched = self
                                .executor
                                .never_launched(&lease.command.command_id)
                                .await?;
                            ack.category = Some(
                                if unlaunched {
                                    "runtime-process-lost-before-terminal-ack"
                                } else {
                                    "runtime-admission-not-proven"
                                }
                                .into(),
                            );
                        }
                    },
                }
            }
            Err(category) => {
                tracing::warn!(
                    command = %lease.command.command_id,
                    kind = %lease.command.kind,
                    code = category,
                    "Message refused by this computer: it could not be read"
                );
                ack.category = Some(category.into())
            }
        }
        self.receipts.save(&ack)?;
        Ok(Some(ack))
    }
    fn decode(
        &self,
        envelope: &CommandEnvelope,
    ) -> std::result::Result<DecodedCommand, &'static str> {
        execution_identity(envelope, self.organization.as_deref())
            .map_err(|_| "command-author-access-unavailable")?;
        // Only the API's own Slack path sets this marker; attribution without
        // it is rejected below.
        let slack = envelope.kind == "messages.send"
            && envelope
                .actor
                .as_ref()
                .is_some_and(|actor| actor["kind"] == "slack");
        let bytes = self
            .key
            .decrypt(envelope)
            .map_err(|_| "command-decryption-failed")?;
        if zuse_protocol::cloud_commands::is_session_command_kind(&envelope.kind) {
            let command: CloudSessionCommand =
                serde_json::from_slice(&bytes).map_err(|_| "command-payload-invalid")?;
            if command.command_id != envelope.command_id
                || command.session_id != envelope.session_id
            {
                return Err("command-payload-identity-mismatch");
            }
            if zuse_protocol::cloud_commands::session_command_kind(command.payload.kind())
                != envelope.kind
            {
                return Err("command-kind-mismatch");
            }
            if command
                .expires_at
                .is_some_and(|expiry| !(0..=9_007_199_254_740_991).contains(&expiry))
            {
                return Err("command-expiry-invalid");
            }
            let mut command = command;
            command.author = session_source(envelope, &command, self.organization.as_deref());
            command.source = None;
            return Ok(DecodedCommand::Session(Box::new(command)));
        }
        if envelope.kind == zuse_protocol::intern_relay::KIND {
            return intern_call::decode(envelope, &bytes)
                .map(|call| DecodedCommand::InternCall(Box::new(call)));
        }
        let payload: MessageSend =
            serde_json::from_slice(&bytes).map_err(|_| "command-payload-invalid")?;
        if payload.command_id != envelope.command_id
            || payload.session_id != envelope.session_id
            || payload.client_message_id.is_empty()
            || payload.client_message_id.len() > 512
            || (payload.text.is_none() && payload.input.is_none())
        {
            return Err("command-payload-identity-mismatch");
        }
        if payload.source.is_some() && !slack {
            return Err("command-message-source-not-allowed");
        }
        let mut payload = payload;
        if !slack {
            payload.source = member_source(envelope, self.organization.as_deref());
        }
        if let Some(category) = payload.limitation() {
            return Err(category);
        }
        Ok(DecodedCommand::Message(Box::new(payload)))
    }
    pub async fn run(
        &self,
        authority: Authority,
        bootstrap: watch::Receiver<CloudRuntimeBootstrap>,
        cancel: CancellationToken,
    ) -> Result<()> {
        self.recover().await?;
        if self.canonical {
            return self.run_concurrent(authority, bootstrap, cancel).await;
        }

        let mut pacer = pacing::Pacer::new(self.push.clone());
        let mut reclaimed = std::collections::BTreeSet::new();
        let watched = cancel.clone();
        tokio::spawn(async move {
            let mut last = std::time::Instant::now();
            while !watched.is_cancelled() {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let late = last.elapsed().as_millis();
                if late > 120 {
                    tracing::info!(late_ms = late as u64, "STOPWATCH stall");
                }
                last = std::time::Instant::now();
            }
        });
        loop {
            if cancel.is_cancelled() {
                return Ok(());
            }
            let boot = bootstrap.borrow().clone();
            // A lost HTTP response replays only the committed receipt, never the engine call.
            for ack in self.receipts.pending()? {
                match authority
                    .post(
                        &self.workspace,
                        &["runtime", "commands", "ack"],
                        &boot.runtime_credential,
                        &serde_json::to_value(&ack)?,
                    )
                    .await
                {
                    Ok(_) => self.receipts.delivered(&ack)?,
                    Err(error) if code(&error) == Some("stale-runtime-lease") => {
                        self.receipts.delivered(&ack)?
                    }
                    Err(error) if retry(&error) => {
                        crate::supervisor::wait(&cancel, 1).await;
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            let mut plan = pacer.plan();
            if let Some(duration) = plan.sleep {
                plan.wait_ms = pacer.sleep(&cancel, duration).await;
                if cancel.is_cancelled() {
                    return Ok(());
                }
            }
            // The pacer may have slept across a credential renewal; a lease
            // must present the credential the identity holds now.
            let boot = bootstrap.borrow().clone();
            let request = json!({"storageIncarnationId":self.incarnation,"waitMs":plan.wait_ms,"completeSwapToken":self.swap_token.lock().unwrap().clone()});
            let page = tokio::select! {_=cancel.cancelled()=>return Ok(()),page=authority.post(&self.workspace,&["runtime","commands","lease"],&boot.runtime_credential,&request)=>page};
            let page: LeasePage = match page {
                Ok(page) => serde_json::from_value(page)
                    .map_err(|_| anyhow::anyhow!("runtime-mailbox-page-invalid"))?,
                Err(error) if retry(&error) => {
                    pacer.failed();
                    continue;
                }
                Err(error) => return Err(error),
            };
            if page.fence_required {
                if self.reclaim_expired(&page.expired, &mut reclaimed).await? {
                    continue;
                }
                bail!("runtime_mailbox_fence_required");
            }
            self.swap_token.lock().unwrap().take();
            pacer.leased(page.leases.len());
            pacer.swap_retry(page.swap_retry_after_ms);
            for lease in page.leases {
                tracing::info!(kind = %lease.command.kind, command = %lease.command.command_id, "STOPWATCH leased");
                if cancel.is_cancelled() {
                    return Ok(());
                }
                let _ = self.apply(&lease).await?;
            }
        }
    }
    /// Answer this computer's leases that expired unanswered, which fence
    /// the whole mailbox. A lease with a receipt replays its acknowledgment.
    /// A lease without one never reached this process (the server granted it
    /// to a poll whose process was gone, as across an in-place update swap):
    /// nothing ran, so it is admitted now under its identity. Call only with
    /// no admission in flight. Returns whether any lease was answered.
    async fn reclaim_expired(
        &self,
        expired: &[RuntimeLease],
        answered_before: &mut std::collections::BTreeSet<String>,
    ) -> Result<bool> {
        let mut answered = false;
        for lease in expired {
            // Each lease is answered once per run; a fence that outlives its
            // answer is a real fence.
            if !answered_before.insert(lease.command.command_id.clone())
                || lease.command.workspace_id != self.workspace
                || lease.runtime_generation != self.generation
                || lease.provider_sandbox_id != self.sandbox
                || lease.storage_incarnation_id != self.incarnation
            {
                continue;
            }
            if let Some(mut ack) = self.receipts.bind(lease)? {
                ack.lease_token = lease.lease_token.clone();
                self.receipts.save(&ack)?;
            } else {
                tracing::info!(
                    command = %lease.command.command_id,
                    kind = %lease.command.kind,
                    "Message leased to a poll this process never received; admitting it now"
                );
                self.admit_lease(lease, false).await?;
            }
            answered = true;
        }
        Ok(answered)
    }
    async fn interrupt_admission(&self, lease: &RuntimeLease) -> Result<RuntimeAcknowledgment> {
        // Reuse a committed receipt if admission won the race. Otherwise it is
        // stopped when nothing can have run, and quarantined when the
        // boundary may have been crossed.
        if let Some(mut receipt) = self.receipts.bind(lease)? {
            receipt.lease_token = lease.lease_token.clone();
            self.receipts.save(&receipt)?;
            return Ok(receipt);
        }
        let identity = execution_identity(&lease.command, self.organization.as_deref())?;
        let mut receipt = RuntimeAcknowledgment {
            command_id: lease.command.command_id.clone(),
            lease_token: lease.lease_token.clone(),
            fingerprint: lease.command.fingerprint.clone(),
            state: AcknowledgmentState::OutcomeUnknown,
            category: Some("stopped-during-input-preparation".into()),
            result_iv: None,
            result_ciphertext: None,
        };
        let stopped = match self.decode(&lease.command) {
            Ok(DecodedCommand::Session(command)) => {
                self.executor
                    .stopped_unsent(&command, &identity, lease.command.created_at)
                    .await?
            }
            _ => false,
        };
        if stopped {
            // Taken and over: the turn's own report says it was stopped.
            tracing::info!(command = %lease.command.command_id, "Message stopped before an agent got it");
            let result = json!({"commandId":lease.command.command_id,"result":null});
            let (iv, ciphertext) = self
                .key
                .encrypt(&lease.command, result.to_string().as_bytes())?;
            receipt.state = AcknowledgmentState::Applied;
            receipt.category = None;
            receipt.result_iv = Some(iv);
            receipt.result_ciphertext = Some(ciphertext);
        } else {
            self.executor
                .quarantine(
                    &lease.command.session_id,
                    &lease.command.command_id,
                    &identity,
                )
                .await?;
        }
        self.receipts.save(&receipt)?;
        Ok(receipt)
    }

    /// Only canonical execution has the private policy/receipt fences required
    /// for independent admission. Four slots prepare inputs; four additional
    /// slots remain available exclusively for control commands.
    async fn run_concurrent(
        &self,
        authority: Authority,
        bootstrap: watch::Receiver<CloudRuntimeBootstrap>,
        cancel: CancellationToken,
    ) -> Result<()> {
        use futures::{FutureExt, StreamExt, future::BoxFuture, stream::FuturesUnordered};
        let mut pending: FuturesUnordered<BoxFuture<'_, Result<String>>> = FuturesUnordered::new();
        let mut preparing: BTreeMap<String, (String, CancellationToken)> = BTreeMap::new();
        let mut pacer = pacing::Pacer::new(self.push.clone());
        let mut reclaimed = std::collections::BTreeSet::new();
        loop {
            while let Some(Some(done)) = pending.next().now_or_never() {
                preparing.remove(&done?);
                // A finished command frees a slot and may unblock its session's next one.
                pacer.wake();
            }
            if cancel.is_cancelled() {
                return Ok(());
            }
            let boot = bootstrap.borrow().clone();
            for ack in self.receipts.pending()? {
                match authority
                    .post(
                        &self.workspace,
                        &["runtime", "commands", "ack"],
                        &boot.runtime_credential,
                        &serde_json::to_value(&ack)?,
                    )
                    .await
                {
                    Ok(_) => self.receipts.delivered(&ack)?,
                    Err(error) if code(&error) == Some("stale-runtime-lease") => {
                        self.receipts.delivered(&ack)?
                    }
                    Err(error) if retry(&error) => {}
                    Err(error) => return Err(error),
                }
            }
            if pending.len() >= 8 {
                tokio::select! { _=cancel.cancelled()=>return Ok(()), done=pending.next()=> { if let Some(done)=done {preparing.remove(&done?);} } }
                pacer.wake();
                continue;
            }
            let control_only = pending.len() >= 4;
            let available = if control_only {
                8 - pending.len()
            } else {
                4 - pending.len()
            };
            let mut plan = pacer.plan();
            if let Some(duration) = plan.sleep {
                let finished = tokio::select! {
                    _=cancel.cancelled()=>return Ok(()),
                    done=pending.next(), if !pending.is_empty()=>Some(done),
                    wait_ms=pacer.sleep(&cancel, duration)=>{plan.wait_ms=wait_ms;None},
                };
                if let Some(done) = finished {
                    if let Some(done) = done {
                        preparing.remove(&done?);
                    }
                    pacer.wake();
                    continue;
                }
                if cancel.is_cancelled() {
                    return Ok(());
                }
            }
            // The pacer may have slept across a credential renewal; a lease
            // must present the credential the identity holds now.
            let boot = bootstrap.borrow().clone();
            let request = json!({"storageIncarnationId":self.incarnation,"waitMs":plan.wait_ms,"controlOnly":control_only,"maxItems":available,"completeSwapToken":self.swap_token.lock().unwrap().clone()});
            // Keep the same lease HTTP future alive while preparing earlier
            // commands: dropping its response could lose a committed lease.
            let page = authority.post(
                &self.workspace,
                &["runtime", "commands", "lease"],
                &boot.runtime_credential,
                &request,
            );
            tokio::pin!(page);
            let mut finished_meanwhile = false;
            let response = loop {
                tokio::select! {
                    _=cancel.cancelled()=>return Ok(()),
                    done=pending.next(), if !pending.is_empty()=>{if let Some(done)=done {preparing.remove(&done?);} finished_meanwhile=true;},
                    response=&mut page=>break response,
                }
            };
            let page: LeasePage = match response {
                Ok(page) => serde_json::from_value(page)
                    .map_err(|_| anyhow::anyhow!("runtime-mailbox-page-invalid"))?,
                Err(error) if retry(&error) => {
                    pacer.failed();
                    continue;
                }
                Err(error) => return Err(error),
            };
            self.swap_token.lock().unwrap().take();
            pacer.leased(page.leases.len());
            pacer.swap_retry(page.swap_retry_after_ms);
            if finished_meanwhile {
                pacer.wake();
            }
            ensure!(
                page.leases.len() <= available,
                "runtime_mailbox_page_unbounded"
            );
            if page.fence_required {
                // Answer expired leases only with nothing in flight here, so
                // a lease without a receipt is one this process never saw.
                if !pending.is_empty() {
                    crate::supervisor::wait(&cancel, 1).await;
                    continue;
                }
                if self.reclaim_expired(&page.expired, &mut reclaimed).await? {
                    continue;
                }
                bail!("runtime_mailbox_fence_required");
            }
            for lease in page.leases {
                if control_only {
                    ensure!(
                        matches!(
                            lease.command.kind.as_str(),
                            "zuse.session.interrupt"
                                | "zuse.session.respond-input"
                                | "zuse.session.stop-background-task"
                        ),
                        "runtime_mailbox_control_lane_invalid"
                    );
                }
                if let Ok(DecodedCommand::Session(command)) = self.decode(&lease.command)
                    && matches!(
                        command.payload,
                        zuse_protocol::session_commands::SessionCommandPayload::Interrupt {}
                    )
                    && let Some(target) = command
                        .runtime_binding
                        .as_ref()
                        .and_then(|binding| binding.interrupt_command_id.as_ref())
                    && let Some((session, token)) = preparing.get(target)
                    && session == &lease.command.session_id
                {
                    token.cancel();
                }
                let admission_cancel = CancellationToken::new();
                if lease.command.kind == "zuse.session.run" {
                    preparing.insert(
                        lease.command.command_id.clone(),
                        (lease.command.session_id.clone(), admission_cancel.clone()),
                    );
                }
                let authority = authority.clone();
                let updates = bootstrap.clone();
                pending.push(
                    async move {
                        let mut applying = Box::pin(self.apply(&lease));
                        let admitted = tokio::select! {biased;
                            _=admission_cancel.cancelled()=>None,
                            result=&mut applying=>Some(result),
                        };
                        drop(applying);
                        let acknowledgment = match admitted {
                            Some(result) => result?,
                            None => Some(self.interrupt_admission(&lease).await?),
                        };
                        if let Some(ack) = acknowledgment {
                            let boot = updates.borrow().clone();
                            match authority
                                .post(
                                    &self.workspace,
                                    &["runtime", "commands", "ack"],
                                    &boot.runtime_credential,
                                    &serde_json::to_value(&ack)?,
                                )
                                .await
                            {
                                Ok(_) => self.receipts.delivered(&ack)?,
                                Err(error) if code(&error) == Some("stale-runtime-lease") => {
                                    self.receipts.delivered(&ack)?
                                }
                                Err(error) if retry(&error) => {}
                                Err(error) => return Err(error),
                            }
                        }
                        Ok(lease.command.command_id)
                    }
                    .boxed(),
                );
            }
        }
    }
}
/// Actor metadata is attached by the authority after authentication, not supplied
/// by the encrypted command author. Retain it in the canonical queue receipt so
/// recovery cannot attribute a collaborator's command to the computer owner.
///
/// Stays strict on purpose: an actor field this runtime doesn't know could
/// narrow the sender's authority, and ignoring it would widen it. A server
/// adds actor fields only for runtimes that advertise reading them
/// (`internal-docs/version-skew.md`).
use zuse_protocol::cloud_commands::CommandPrincipal as CommandActor;
mod sender;
use sender::{execution_identity, member_source, session_source};
/// How often admission retries while execution is parked for an update.
const PARKED_RETRY_MS: i64 = 250;
/// Admission budget for a lease replayed after an update swap.
const REPLAY_ADMISSION_MS: i64 = 30_000;
fn execution_parked(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.to_string() == "runtime_execution_parked")
}
fn code(error: &anyhow::Error) -> Option<&'static str> {
    error.downcast_ref::<Failure>().map(|v| v.code)
}
fn retry(error: &anyhow::Error) -> bool {
    crate::supervisor::retryable(error)
        || matches!(
            code(error),
            Some(
                "cloud_workspace_runtime_not_ready"
                    | "cloud_command_mailbox_disabled"
                    | "workspace_runtime_fenced"
                    | "runtime_authority_fenced"
            )
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn member_attribution_comes_only_from_the_server_attached_actor() {
        let mut envelope: CommandEnvelope = serde_json::from_value(json!({"protocolVersion":3,"workspaceId":"ws","sessionId":"session","commandId":"command","kind":"zuse.session.run","fingerprint":"hmac-sha256:fixture","schemaVersion":1,"keyVersion":1,"destructionFence":0,"createdAt":0,"iv":"iv","ciphertext":"sealed","dependencies":[]})).unwrap();
        // Personal workspaces and unattributed commands record no sender.
        assert!(member_source(&envelope, None).is_none());
        assert!(member_source(&envelope, Some("org-a")).is_none());
        envelope.actor = Some(
            json!({"subject":"user-b","membershipId":"m-b","organizationId":"org-a","role":"member"}),
        );
        assert!(member_source(&envelope, Some("org-b")).is_none());
        // Without a profile the account still identifies the sender.
        let bare = member_source(&envelope, Some("org-a")).unwrap();
        assert!(
            matches!(&bare, zuse_protocol::slack::MessageSource::Member { subject, name, image_url: None, .. } if subject == "user-b" && name == "Workspace member")
        );
        envelope.author = Some(
            json!({"name":" Bruno Silva ","email":"b@example.com","imageUrl":"http://insecure.example/p.png"}),
        );
        let named = member_source(&envelope, Some("org-a")).unwrap();
        assert!(
            matches!(&named, zuse_protocol::slack::MessageSource::Member { name, email: Some(email), image_url: None, membership_id, .. } if name == "Bruno Silva" && email == "b@example.com" && membership_id == "m-b")
        );
        envelope.author =
            Some(json!({"name":"Bad\u{7}name","imageUrl":"https://img.example/p.png"}));
        let sanitized = member_source(&envelope, Some("org-a")).unwrap();
        assert!(
            matches!(&sanitized, zuse_protocol::slack::MessageSource::Member { name, image_url: Some(url), .. } if name == "Workspace member" && url == "https://img.example/p.png")
        );
    }
    #[test]
    fn organization_author_is_scoped_and_retained_in_exact_execution_identity() {
        let mut envelope: CommandEnvelope = serde_json::from_value(json!({"protocolVersion":3,"workspaceId":"ws","sessionId":"session","commandId":"command","kind":"messages.send","fingerprint":"hmac-sha256:fixture","schemaVersion":1,"keyVersion":1,"destructionFence":0,"createdAt":0,"iv":"iv","ciphertext":"sealed","dependencies":[]})).unwrap();
        assert_eq!(
            execution_identity(&envelope, None).unwrap(),
            envelope.fingerprint
        );
        assert!(execution_identity(&envelope, Some("org-a")).is_err());
        envelope.actor = Some(
            json!({"subject":"member-a","membershipId":"membership-a","organizationId":"org-a","role":"member"}),
        );
        assert!(execution_identity(&envelope, None).is_err());
        assert!(execution_identity(&envelope, Some("org-b")).is_err());
        let original = execution_identity(&envelope, Some("org-a")).unwrap();
        assert!(original.starts_with("hmac-sha256:fixture:actor-v1:"));
        envelope.actor.as_mut().unwrap()["subject"] = json!("member-b");
        assert_ne!(
            original,
            execution_identity(&envelope, Some("org-a")).unwrap()
        );
        // Owners send in their own chats; billing members never run commands.
        envelope.actor.as_mut().unwrap()["role"] = json!("owner");
        assert!(execution_identity(&envelope, Some("org-a")).is_ok());
        envelope.actor.as_mut().unwrap()["role"] = json!("developer");
        assert!(execution_identity(&envelope, Some("org-a")).is_ok());
        envelope.actor.as_mut().unwrap()["role"] = json!("billing");
        assert!(execution_identity(&envelope, Some("org-a")).is_err());
        envelope.actor.as_mut().unwrap()["role"] = json!("admin");
        envelope.actor.as_mut().unwrap()["untrusted"] = json!(true);
        assert!(execution_identity(&envelope, Some("org-a")).is_err());
    }
    #[test]
    fn slack_identity_retains_organization_member_authority() {
        let mut envelope: CommandEnvelope = serde_json::from_value(json!({"protocolVersion":3,"workspaceId":"ws","sessionId":"session","commandId":"command","kind":"messages.send","fingerprint":"hmac-sha256:fixture","schemaVersion":1,"keyVersion":1,"destructionFence":0,"createdAt":0,"iv":"iv","ciphertext":"sealed","dependencies":[]})).unwrap();
        envelope.actor = Some(json!({"kind":"slack"}));
        assert!(execution_identity(&envelope, None).is_ok());
        assert!(execution_identity(&envelope, Some("org")).is_err());
        envelope.actor = Some(
            json!({"kind":"slack","member":{"subject":"alice","membershipId":"m","organizationId":"org","role":"member"}}),
        );
        assert!(
            execution_identity(&envelope, Some("org"))
                .unwrap()
                .contains("actor-v1")
        );
        assert!(execution_identity(&envelope, None).is_err());
        assert!(execution_identity(&envelope, Some("other")).is_err());
        envelope.actor.as_mut().unwrap()["member"]["role"] = json!("billing");
        assert!(execution_identity(&envelope, Some("org")).is_err());
        envelope.actor = Some(json!({"kind":"slack","member":{"kind":"slack"}}));
        assert!(execution_identity(&envelope, None).is_err());
    }
    fn webcrypto(input: Value) -> Value {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        let mut child = Command::new("node")
            .args([
                "--input-type=module",
                "-e",
                include_str!("../tests/fixtures/mailbox-webcrypto.mjs"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "WebCrypto compatibility helper failed"
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
    #[test]
    fn original_webcrypto_mailbox_ciphertext_and_keyed_identity_interoperate() {
        let encoded = B64.encode([31; 32]);
        let key = CommandKey::parse(&encoded).unwrap();
        let envelope = json!({"protocolVersion":3,"workspaceId":"workspace-original","sessionId":"session-original","commandId":"command-original","kind":"messages.send","fingerprint":"","schemaVersion":1,"keyVersion":1,"destructionFence":7,"createdAt":1790000000000i64,"iv":"","ciphertext":"","dependencies":[]});
        let plaintext=json!({"commandId":"command-original","sessionId":"session-original","clientMessageId":"message-original","text":"Original command ☁"}).to_string();
        let payload: MessageSend = serde_json::from_str(&plaintext).unwrap();
        assert_eq!(
            serde_json::to_value(payload).unwrap(),
            serde_json::from_str::<Value>(&plaintext).unwrap(),
            "Original optional fields must be omitted instead of replaced with null"
        );
        let node =
            webcrypto(json!({"encodedKey":encoded,"envelope":envelope,"plaintext":plaintext}));
        let mut envelope: CommandEnvelope =
            serde_json::from_value(node["envelope"].clone()).unwrap();
        assert_eq!(
            key.decrypt(&envelope).unwrap().as_slice(),
            plaintext.as_bytes()
        );
        assert_eq!(key.fingerprint(plaintext.as_bytes()), envelope.fingerprint);
        let (iv, ciphertext) = key.encrypt(&envelope, plaintext.as_bytes()).unwrap();
        envelope.iv = iv;
        envelope.ciphertext = ciphertext;
        let decoded = webcrypto(
            json!({"mode":"decrypt","encodedKey":encoded,"envelope":envelope,"plaintext":null}),
        );
        assert_eq!(decoded["plaintext"], plaintext);
        let mut tampered = envelope.clone();
        tampered.session_id = "other-session".into();
        assert!(key.decrypt(&tampered).is_err());
        let mut tampered = envelope;
        tampered.fingerprint = format!("hmac-sha256:{}", B64.encode([32; 32]));
        let (iv, ciphertext) = key.encrypt(&tampered, plaintext.as_bytes()).unwrap();
        tampered.iv = iv;
        tampered.ciphertext = ciphertext;
        assert!(
            key.decrypt(&tampered).is_err(),
            "Valid AES-GCM alone cannot replace the keyed command identity"
        );
    }
}

#[cfg(all(test, feature = "engine", unix))]
mod cold_recovery_tests;

#[cfg(test)]
mod rejection_tests;

#[cfg(test)]
mod push_tests;

#[cfg(test)]
mod swap_replay_tests;
