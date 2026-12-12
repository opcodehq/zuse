//! A chat's queue of held messages: the verbs every client calls, the typed
//! outcomes they get back, and the one set of rules both stores follow.
//!
//! A queued row can be edited under a lease, retyped, moved, removed, and
//! claimed (by the drain, Send now or Steer now). The rules:
//!
//! - One editor at a time. A lease lasts [`QueueStore::LEASE_MS`] and is
//!   renewed while the editor stays open. An expired lease never makes the
//!   row sendable again: it turns into a review gate that only the same lease
//!   can resolve, or a new editor can take over.
//! - A gated row is never claimed, by the drain or by Send/Steer now.
//! - A commit applies only if the row is still at the version the edit began
//!   from; otherwise the editor gets [`FinishEditOutcome::Conflict`].
//! - Moving, retyping or removing a row does not wait for its editor: a move
//!   keeps the gate, a retype makes the commit conflict, a removal makes the
//!   finish report `Missing`.
//! - A claimed row is gone for every verb.
//! - A new message resumes a queue Stop paused.
//!
//! Storage sits behind [`QueueStore`]: the session doc on a local host, rows in
//! Postgres on the cloud server, and an in-memory store for tests. A store's
//! version is opaque here (a text hash on the doc, a revision on the server).
//! Callers serialize verbs per chat (the doc host's drain lock, a row lock).
use serde::{Deserialize, Serialize};

#[cfg(any(test, feature = "test-support"))]
pub mod memory;
#[cfg(any(test, feature = "test-support"))]
pub mod scenarios;

/// Why a queued row may not be delivered. Kept on the row so moves preserve it
/// and deleting the row cannot leave an orphaned lease behind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum QueueDeliveryGate {
    Editing {
        lease_id: String,
        owner_device_id: String,
        owner_instance_id: String,
        acquired_at_ms: i64,
        expires_at_ms: i64,
        /// The row's version when the edit began.
        base_text_hash: String,
    },
    ReviewRequired {
        previous_lease_id: String,
        owner_device_id: String,
        since_ms: i64,
        base_text_hash: String,
    },
}

impl QueueDeliveryGate {
    /// The review gate an expired edit leaves behind.
    fn expired(lease_id: &str, owner_device_id: &str, base: &str, now: i64) -> Self {
        Self::ReviewRequired {
            previous_lease_id: lease_id.into(),
            owner_device_id: owner_device_id.into(),
            since_ms: now,
            base_text_hash: base.into(),
        }
    }
}

// ---- RPC params ----

/// `QueueMessage`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueMessageParams {
    pub chat_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// Keep this row visible during the current turn even when the harness
    /// supports mid-turn steering.
    #[serde(default)]
    pub hold_for_turn_end: bool,
    /// Sent by agent tooling, not a person: it never reopens a snoozed or
    /// settled thread.
    #[serde(default)]
    pub automated: bool,
}

/// `UpdateQueuedMessage`, `MoveQueuedMessage`, `RemoveQueuedMessage`,
/// `SendQueuedMessageNow` and `SteerQueuedMessageNow`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessageParams {
    pub chat_id: String,
    pub id: String,
    /// UpdateQueuedMessage only; empty text deletes the row.
    #[serde(default)]
    pub text: String,
    /// MoveQueuedMessage only.
    #[serde(default)]
    pub to_index: usize,
}

/// `BeginQueuedMessageEdit`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginEditParams {
    pub chat_id: String,
    pub id: String,
    pub editor_device_id: String,
    pub editor_instance_id: String,
}

/// `RenewQueuedMessageEdit`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenewEditParams {
    pub chat_id: String,
    pub id: String,
    pub lease_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FinishEditAction {
    Commit,
    Cancel,
    Discard,
    ReleaseUnchanged,
}

/// `FinishQueuedMessageEdit`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishEditParams {
    pub chat_id: String,
    pub id: String,
    pub lease_id: String,
    pub action: FinishEditAction,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub expected_text_hash: Option<String>,
    /// Commit only. `None` keeps the row's attachments; empty removes them.
    #[serde(default)]
    pub attachments: Option<Vec<String>>,
}

impl FinishEditParams {
    /// The finish to apply. A commit must carry its text and the version it
    /// edited.
    pub fn finish(&self) -> Result<Finish<QueuedText>, &'static str> {
        Ok(match self.action {
            FinishEditAction::Commit => {
                let (Some(text), Some(expected)) = (&self.text, &self.expected_text_hash) else {
                    return Err("commit requires text and expectedTextHash");
                };
                Finish::Commit {
                    expected_version: expected.clone(),
                    content: QueuedText {
                        text: text.clone(),
                        attachments: self.attachments.clone(),
                    },
                }
            }
            FinishEditAction::Cancel => Finish::Cancel,
            FinishEditAction::Discard => Finish::Discard,
            FinishEditAction::ReleaseUnchanged => Finish::ReleaseUnchanged,
        })
    }
}

// ---- RPC replies ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BeginEditOutcome {
    Acquired {
        lease_id: String,
        text: String,
        attachments: Vec<String>,
        /// The version to send back as `expectedTextHash` on commit.
        base_text_hash: String,
        expires_at_ms: i64,
    },
    Locked {
        owner_device_id: String,
        expires_at_ms: i64,
    },
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RenewEditOutcome {
    Renewed { expires_at_ms: i64 },
    Lost,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FinishEditOutcome {
    Committed,
    Cancelled,
    Discarded,
    Released,
    Conflict { current_text: String },
    Lost,
    Missing,
}

/// `QueueMessage` → `{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queued {
    pub id: String,
}

/// `UpdateQueuedMessage` and `MoveQueuedMessage` → `{changed}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changed {
    pub changed: bool,
}

/// `RemoveQueuedMessage` → `{removed}`. `true` guarantees the host did not
/// take the row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    pub removed: bool,
}

/// `SendQueuedMessageNow` and `SteerQueuedMessageNow` → `{sent}`. `false`
/// when another device already took the row. The cloud adds the command it
/// admitted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub sent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub durably_admitted: Option<bool>,
}

// ---- The module ----

/// A row's editable content on a local host: the text, and its attachment
/// paths when they change (`None` keeps them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedText {
    pub text: String,
    pub attachments: Option<Vec<String>>,
}

/// One queued row as the rules see it. `stored` is the store's own record.
#[derive(Debug, Clone)]
pub struct Row<R> {
    pub id: String,
    pub text: String,
    /// The row's files, as the store names them.
    pub attachments: Vec<String>,
    /// Changes whenever the content changes.
    pub version: String,
    pub gate: Option<QueueDeliveryGate>,
    pub stored: R,
}

/// How an edit ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finish<E> {
    Commit {
        expected_version: String,
        content: E,
    },
    Cancel,
    Discard,
    ReleaseUnchanged,
}

/// What the drain finds at the head of the queue.
#[derive(Debug, Clone)]
pub enum Head<R> {
    Empty,
    /// Free to deliver.
    Ready(Row<R>),
    /// An editor holds it until `expires_at_ms`; check again then.
    Editing {
        id: String,
        lease_id: String,
        expires_at_ms: i64,
    },
    /// Waits for its editor's review. `expired_now` when this check turned an
    /// expired edit into the review gate (the store changed).
    ReviewRequired {
        expired_now: bool,
    },
}

/// A verb the rules refused, or a store failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueError<E> {
    Store(E),
    /// The caller named a version the row has moved past.
    Changed,
    /// The row is being edited or awaits review.
    Blocked,
    /// A row with files cannot be steered into a running turn.
    AttachmentsCannotSteer,
}

impl<E: std::fmt::Display> std::fmt::Display for QueueError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(error) => error.fmt(f),
            Self::Changed => f.write_str("the queued message changed; refresh the queue"),
            Self::Blocked => f.write_str("queued message is blocked for editing or review"),
            Self::AttachmentsCannotSteer => {
                f.write_str("messages with attachments cannot be steered mid-turn")
            }
        }
    }
}

/// Where a chat's queue is kept. Every method acts on one chat; callers
/// serialize calls per chat. Writes return `false` when the row is gone.
#[allow(async_fn_in_trait)]
pub trait QueueStore {
    /// The store's own row record, handed back with each [`Row`].
    type Stored;
    /// New content for a row.
    type Edit;
    /// A row to append.
    type NewRow;
    type Error;
    /// How long an edit lease lasts.
    const LEASE_MS: i64;

    /// A row still in the queue (claimed rows are gone).
    async fn row(&mut self, id: &str) -> Result<Option<Row<Self::Stored>>, Self::Error>;
    async fn head(&mut self) -> Result<Option<Row<Self::Stored>>, Self::Error>;
    /// The lease id the store keeps for an editor's token on row `id`.
    fn lease_key(&self, id: &str, token: &str) -> String;
    async fn set_gate(
        &mut self,
        id: &str,
        gate: Option<&QueueDeliveryGate>,
    ) -> Result<bool, Self::Error>;
    /// Replace the content; `release` also clears the gate in the same write.
    async fn replace(
        &mut self,
        id: &str,
        edit: Self::Edit,
        release: bool,
    ) -> Result<bool, Self::Error>;
    async fn remove(&mut self, id: &str) -> Result<bool, Self::Error>;
    async fn move_to(&mut self, id: &str, index: usize) -> Result<bool, Self::Error>;
    async fn append(&mut self, row: Self::NewRow) -> Result<(), Self::Error>;
    async fn paused(&mut self) -> Result<bool, Self::Error>;
    async fn set_paused(&mut self, paused: bool) -> Result<(), Self::Error>;
}

type Verb<T, S> = Result<T, QueueError<<S as QueueStore>::Error>>;

/// The caller named a version the row has moved past.
fn stale<R>(row: &Row<R>, expected: Option<&str>) -> bool {
    expected.is_some_and(|version| version != row.version)
}

/// Append a message. A new message is the deliberate action that resumes a
/// queue Stop paused.
pub async fn queue<S: QueueStore>(store: &mut S, row: S::NewRow) -> Verb<(), S> {
    store.append(row).await.map_err(QueueError::Store)?;
    if store.paused().await.map_err(QueueError::Store)? {
        store.set_paused(false).await.map_err(QueueError::Store)?;
    }
    Ok(())
}

/// Take the right to edit one row. `expected` is the version the editor saw,
/// when it knows one.
pub async fn begin_edit<S: QueueStore>(
    store: &mut S,
    id: &str,
    expected: Option<&str>,
    owner_device_id: &str,
    owner_instance_id: &str,
    now: i64,
) -> Verb<BeginEditOutcome, S> {
    let Some(row) = store.row(id).await.map_err(QueueError::Store)? else {
        return Ok(BeginEditOutcome::Missing);
    };
    if stale(&row, expected) {
        return Err(QueueError::Changed);
    }
    if let Some(QueueDeliveryGate::Editing {
        owner_device_id,
        expires_at_ms,
        ..
    }) = &row.gate
        && *expires_at_ms > now
    {
        return Ok(BeginEditOutcome::Locked {
            owner_device_id: owner_device_id.clone(),
            expires_at_ms: *expires_at_ms,
        });
    }
    let token = uuid::Uuid::new_v4().to_string();
    let expires_at_ms = now + S::LEASE_MS;
    let gate = QueueDeliveryGate::Editing {
        lease_id: store.lease_key(id, &token),
        owner_device_id: owner_device_id.into(),
        owner_instance_id: owner_instance_id.into(),
        acquired_at_ms: now,
        expires_at_ms,
        base_text_hash: row.version.clone(),
    };
    if !store
        .set_gate(id, Some(&gate))
        .await
        .map_err(QueueError::Store)?
    {
        return Ok(BeginEditOutcome::Missing);
    }
    Ok(BeginEditOutcome::Acquired {
        lease_id: token,
        text: row.text,
        attachments: row.attachments,
        base_text_hash: row.version,
        expires_at_ms,
    })
}

/// Extend a lease. An expired lease is never revived: the row turns into
/// the review gate and the editor learns it lost the lease.
pub async fn renew_edit<S: QueueStore>(
    store: &mut S,
    id: &str,
    token: &str,
    now: i64,
) -> Verb<RenewEditOutcome, S> {
    let Some(row) = store.row(id).await.map_err(QueueError::Store)? else {
        return Ok(RenewEditOutcome::Missing);
    };
    let key = store.lease_key(id, token);
    let Some(QueueDeliveryGate::Editing {
        lease_id,
        owner_device_id,
        owner_instance_id,
        acquired_at_ms,
        expires_at_ms,
        base_text_hash,
    }) = row.gate
    else {
        return Ok(RenewEditOutcome::Lost);
    };
    if lease_id != key {
        return Ok(RenewEditOutcome::Lost);
    }
    if expires_at_ms <= now {
        let review = QueueDeliveryGate::expired(&lease_id, &owner_device_id, &base_text_hash, now);
        store
            .set_gate(id, Some(&review))
            .await
            .map_err(QueueError::Store)?;
        return Ok(RenewEditOutcome::Lost);
    }
    let expires_at_ms = now + S::LEASE_MS;
    let renewed = QueueDeliveryGate::Editing {
        lease_id,
        owner_device_id,
        owner_instance_id,
        acquired_at_ms,
        expires_at_ms,
        base_text_hash,
    };
    if !store
        .set_gate(id, Some(&renewed))
        .await
        .map_err(QueueError::Store)?
    {
        return Ok(RenewEditOutcome::Missing);
    }
    Ok(RenewEditOutcome::Renewed { expires_at_ms })
}

/// Resolve an edit. The lease that began it may still resolve it after it
/// expired (its review gate); no other lease can.
pub async fn finish_edit<S: QueueStore>(
    store: &mut S,
    id: &str,
    token: &str,
    finish: Finish<S::Edit>,
) -> Verb<FinishEditOutcome, S> {
    let Some(row) = store.row(id).await.map_err(QueueError::Store)? else {
        return Ok(FinishEditOutcome::Missing);
    };
    let (lease, base) = match &row.gate {
        Some(QueueDeliveryGate::Editing {
            lease_id,
            base_text_hash,
            ..
        }) => (lease_id, base_text_hash),
        Some(QueueDeliveryGate::ReviewRequired {
            previous_lease_id,
            base_text_hash,
            ..
        }) => (previous_lease_id, base_text_hash),
        None => return Ok(FinishEditOutcome::Lost),
    };
    if *lease != store.lease_key(id, token) {
        return Ok(FinishEditOutcome::Lost);
    }
    let (written, outcome) = match finish {
        Finish::Commit {
            expected_version,
            content,
        } => {
            if expected_version != *base || row.version != *base {
                return Ok(FinishEditOutcome::Conflict {
                    current_text: row.text,
                });
            }
            (
                store
                    .replace(id, content, true)
                    .await
                    .map_err(QueueError::Store)?,
                FinishEditOutcome::Committed,
            )
        }
        Finish::Discard => (
            store.remove(id).await.map_err(QueueError::Store)?,
            FinishEditOutcome::Discarded,
        ),
        Finish::Cancel => (
            store.set_gate(id, None).await.map_err(QueueError::Store)?,
            FinishEditOutcome::Cancelled,
        ),
        Finish::ReleaseUnchanged => (
            store.set_gate(id, None).await.map_err(QueueError::Store)?,
            FinishEditOutcome::Released,
        ),
    };
    Ok(if written {
        outcome
    } else {
        FinishEditOutcome::Missing
    })
}

/// Expire exactly the lease a timer was set for. A timer from before a
/// renewal sees a later deadline and does nothing. `true` when the row
/// turned into the review gate.
pub async fn expire_edit<S: QueueStore>(
    store: &mut S,
    id: &str,
    lease_id: &str,
    scheduled_expires_at_ms: i64,
    now: i64,
) -> Verb<bool, S> {
    let Some(Row {
        gate:
            Some(QueueDeliveryGate::Editing {
                lease_id: current,
                owner_device_id,
                expires_at_ms,
                base_text_hash,
                ..
            }),
        ..
    }) = store.row(id).await.map_err(QueueError::Store)?
    else {
        return Ok(false);
    };
    if current != lease_id || expires_at_ms != scheduled_expires_at_ms || expires_at_ms > now {
        return Ok(false);
    }
    let review = QueueDeliveryGate::expired(&current, &owner_device_id, &base_text_hash, now);
    Ok(store
        .set_gate(id, Some(&review))
        .await
        .map_err(QueueError::Store)?)
}

/// Retype a row without an edit lease. Its gate stays; an open edit then
/// commits into a conflict.
pub async fn update<S: QueueStore>(
    store: &mut S,
    id: &str,
    expected: Option<&str>,
    edit: S::Edit,
) -> Verb<bool, S> {
    let Some(row) = store.row(id).await.map_err(QueueError::Store)? else {
        return Ok(false);
    };
    if stale(&row, expected) {
        return Err(QueueError::Changed);
    }
    Ok(store
        .replace(id, edit, false)
        .await
        .map_err(QueueError::Store)?)
}

/// Drop a row, even one being edited.
pub async fn remove<S: QueueStore>(
    store: &mut S,
    id: &str,
    expected: Option<&str>,
) -> Verb<bool, S> {
    let Some(row) = store.row(id).await.map_err(QueueError::Store)? else {
        return Ok(false);
    };
    if stale(&row, expected) {
        return Err(QueueError::Changed);
    }
    Ok(store.remove(id).await.map_err(QueueError::Store)?)
}

/// Reorder a row. A row being edited keeps its gate where it goes.
pub async fn move_to<S: QueueStore>(
    store: &mut S,
    id: &str,
    expected: Option<&str>,
    index: usize,
) -> Verb<bool, S> {
    let Some(row) = store.row(id).await.map_err(QueueError::Store)? else {
        return Ok(false);
    };
    if stale(&row, expected) {
        return Err(QueueError::Changed);
    }
    Ok(store.move_to(id, index).await.map_err(QueueError::Store)?)
}

/// Whether Send now (or, with `steer`, Steer now) may take this row. `None`
/// when it is gone. The caller claims it.
pub async fn claimable<S: QueueStore>(
    store: &mut S,
    id: &str,
    expected: Option<&str>,
    steer: bool,
) -> Verb<Option<Row<S::Stored>>, S> {
    let Some(row) = store.row(id).await.map_err(QueueError::Store)? else {
        return Ok(None);
    };
    if stale(&row, expected) {
        return Err(QueueError::Changed);
    }
    if steer && !row.attachments.is_empty() {
        return Err(QueueError::AttachmentsCannotSteer);
    }
    if row.gate.is_some() {
        return Err(QueueError::Blocked);
    }
    Ok(Some(row))
}

/// What the drain may do with the head of the queue. An expired edit at the
/// head turns into the review gate here.
pub async fn head<S: QueueStore>(store: &mut S, now: i64) -> Verb<Head<S::Stored>, S> {
    let Some(row) = store.head().await.map_err(QueueError::Store)? else {
        return Ok(Head::Empty);
    };
    match &row.gate {
        None => Ok(Head::Ready(row)),
        Some(QueueDeliveryGate::Editing {
            lease_id,
            owner_device_id,
            expires_at_ms,
            base_text_hash,
            ..
        }) if *expires_at_ms <= now => {
            let review = QueueDeliveryGate::expired(lease_id, owner_device_id, base_text_hash, now);
            let expired_now = store
                .set_gate(&row.id, Some(&review))
                .await
                .map_err(QueueError::Store)?;
            Ok(Head::ReviewRequired { expired_now })
        }
        Some(QueueDeliveryGate::Editing {
            lease_id,
            expires_at_ms,
            ..
        }) => Ok(Head::Editing {
            id: row.id.clone(),
            lease_id: lease_id.clone(),
            expires_at_ms: *expires_at_ms,
        }),
        Some(QueueDeliveryGate::ReviewRequired { .. }) => {
            Ok(Head::ReviewRequired { expired_now: false })
        }
    }
}

/// Run a verb on a store that never waits, such as the session doc.
pub fn ready<F: std::future::Future>(future: F) -> F::Output {
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match std::pin::pin!(future).poll(&mut context) {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => panic!("a queue store that never waits was pending"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Older clients and the viewport read these replies by field name.
    #[test]
    fn edit_outcomes_keep_the_wire_shape_clients_read() {
        let acquired = BeginEditOutcome::Acquired {
            lease_id: "lease".into(),
            text: "hello".into(),
            attachments: vec!["/a.png".into()],
            base_text_hash: "hash".into(),
            expires_at_ms: 9,
        };
        assert_eq!(
            serde_json::to_value(&acquired).unwrap(),
            json!({"outcome":"acquired","leaseId":"lease","text":"hello","attachments":["/a.png"],"baseTextHash":"hash","expiresAtMs":9})
        );
        assert!(
            crate::presentation::queue_edit_lease(&serde_json::to_value(&acquired).unwrap())
                .is_some()
        );
        assert_eq!(
            serde_json::to_value(BeginEditOutcome::Locked {
                owner_device_id: "d".into(),
                expires_at_ms: 3
            })
            .unwrap(),
            json!({"outcome":"locked","ownerDeviceId":"d","expiresAtMs":3})
        );
        assert_eq!(
            serde_json::to_value(RenewEditOutcome::Renewed { expires_at_ms: 4 }).unwrap(),
            json!({"outcome":"renewed","expiresAtMs":4})
        );
        assert_eq!(
            serde_json::to_value(FinishEditOutcome::Conflict {
                current_text: "x".into()
            })
            .unwrap(),
            json!({"outcome":"conflict","currentText":"x"})
        );
        assert_eq!(
            serde_json::to_value(Sent {
                sent: true,
                command_id: None,
                durably_admitted: None
            })
            .unwrap(),
            json!({"sent":true})
        );
    }

    #[test]
    fn a_commit_without_its_text_or_version_is_refused_before_the_store() {
        let params: FinishEditParams = serde_json::from_value(
            json!({"chatId":"c","id":"q","leaseId":"l","action":"commit","text":"new"}),
        )
        .unwrap();
        assert!(params.finish().is_err());
        let params: FinishEditParams = serde_json::from_value(
            json!({"chatId":"c","id":"q","leaseId":"l","action":"releaseUnchanged"}),
        )
        .unwrap();
        assert_eq!(params.finish(), Ok(Finish::ReleaseUnchanged));
    }

    #[test]
    fn the_scenarios_hold_for_the_in_memory_store() {
        for scenario in scenarios::ALL {
            let mut store = memory::MemoryQueue::default();
            ready(scenario.run(&mut store));
        }
    }
}
