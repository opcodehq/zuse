//! One scenario suite every queue store must pass. Each scenario starts from
//! an empty, unpaused queue.
use super::*;

/// What a store needs besides [`QueueStore`] to run the scenarios.
#[allow(async_fn_in_trait)]
pub trait Fixture: QueueStore {
    /// A new row with a fresh id.
    fn new_row(&mut self, text: &str, attachments: &[&str]) -> (String, Self::NewRow);
    fn edit(text: &str, attachments: &[&str]) -> Self::Edit;
    /// The drain took this row.
    async fn claim(&mut self, id: &str);
    /// Row ids in send order.
    async fn order(&mut self) -> Vec<String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scenario {
    EditHoldsTheHeadFromTheDrain,
    ClaimedRowIsGoneForEveryVerb,
    SecondEditorWaitsForExpiry,
    RenewAfterExpiryIsLostAndNeedsReview,
    ForeignLeaseCannotFinish,
    RetypeDuringEditCommitsIntoConflict,
    MoveOrRemoveDuringEdit,
    GatedRowsAreNotClaimable,
    NewMessageResumesPausedQueue,
    StaleVersionIsRefused,
}

pub const ALL: [Scenario; 10] = [
    Scenario::EditHoldsTheHeadFromTheDrain,
    Scenario::ClaimedRowIsGoneForEveryVerb,
    Scenario::SecondEditorWaitsForExpiry,
    Scenario::RenewAfterExpiryIsLostAndNeedsReview,
    Scenario::ForeignLeaseCannotFinish,
    Scenario::RetypeDuringEditCommitsIntoConflict,
    Scenario::MoveOrRemoveDuringEdit,
    Scenario::GatedRowsAreNotClaimable,
    Scenario::NewMessageResumesPausedQueue,
    Scenario::StaleVersionIsRefused,
];

const NOW: i64 = 1_000_000_000;

async fn seed<S: Fixture>(store: &mut S, text: &str, attachments: &[&str]) -> String
where
    S::Error: std::fmt::Debug,
{
    let (id, row) = store.new_row(text, attachments);
    queue(store, row).await.expect("queue");
    id
}

/// Take an edit lease; returns its token and the version it began from.
async fn lease<S: Fixture>(store: &mut S, id: &str, device: &str, now: i64) -> (String, String)
where
    S::Error: std::fmt::Debug,
{
    match begin_edit(store, id, None, device, "editor", now).await {
        Ok(BeginEditOutcome::Acquired {
            lease_id,
            base_text_hash,
            ..
        }) => (lease_id, base_text_hash),
        other => panic!("{device} should acquire {id}: {other:?}"),
    }
}

/// Which rule refused a verb; `None` when it went through.
fn refused<T, E: std::fmt::Debug>(result: Result<T, QueueError<E>>) -> Option<&'static str> {
    match result {
        Ok(_) => None,
        Err(QueueError::Changed) => Some("changed"),
        Err(QueueError::Blocked) => Some("blocked"),
        Err(QueueError::AttachmentsCannotSteer) => Some("attachments"),
        Err(QueueError::Store(error)) => panic!("store failed: {error:?}"),
    }
}

async fn head_kind<S: QueueStore>(store: &mut S, now: i64) -> String
where
    S::Error: std::fmt::Debug,
{
    match head(store, now).await.expect("head") {
        Head::Empty => "empty".into(),
        Head::Ready(row) => format!("ready:{}", row.text),
        Head::Editing { .. } => "editing".into(),
        Head::ReviewRequired { .. } => "review".into(),
    }
}

impl Scenario {
    pub async fn run<S: Fixture>(self, store: &mut S)
    where
        S::Error: std::fmt::Debug,
    {
        let lease_ms = S::LEASE_MS;
        let name = format!("{self:?}");
        match self {
            // The drain and an editor race for the head: whoever acts first wins.
            Self::EditHoldsTheHeadFromTheDrain => {
                let id = seed(store, "first draft", &[]).await;
                let (token, base) = lease(store, &id, "phone", NOW).await;
                assert_eq!(head_kind(store, NOW + 1).await, "editing", "{name}");
                let outcome = finish_edit(
                    store,
                    &id,
                    &token,
                    Finish::Commit {
                        expected_version: base,
                        content: S::edit("final", &[]),
                    },
                )
                .await
                .unwrap();
                assert_eq!(outcome, FinishEditOutcome::Committed, "{name}");
                assert_eq!(head_kind(store, NOW + 2).await, "ready:final", "{name}");
                store.claim(&id).await;
                let late = begin_edit(store, &id, None, "laptop", "editor", NOW + 3)
                    .await
                    .unwrap();
                assert_eq!(late, BeginEditOutcome::Missing, "{name}");
            }
            Self::ClaimedRowIsGoneForEveryVerb => {
                let id = seed(store, "go", &[]).await;
                let (token, base) = lease(store, &id, "phone", NOW).await;
                finish_edit(store, &id, &token, Finish::Cancel)
                    .await
                    .unwrap();
                store.claim(&id).await;
                assert!(
                    claimable(store, &id, None, true).await.unwrap().is_none(),
                    "{name}: steer now"
                );
                assert!(claimable(store, &id, None, false).await.unwrap().is_none());
                assert_eq!(
                    renew_edit(store, &id, &token, NOW + 1).await.unwrap(),
                    RenewEditOutcome::Missing,
                    "{name}"
                );
                let finish = Finish::Commit {
                    expected_version: base,
                    content: S::edit("too late", &[]),
                };
                assert_eq!(
                    finish_edit(store, &id, &token, finish).await.unwrap(),
                    FinishEditOutcome::Missing,
                    "{name}"
                );
                assert!(!move_to(store, &id, None, 0).await.unwrap(), "{name}");
                assert!(!remove(store, &id, None).await.unwrap(), "{name}");
                assert_eq!(head_kind(store, NOW + 2).await, "empty", "{name}");
            }
            Self::SecondEditorWaitsForExpiry => {
                let id = seed(store, "shared", &[]).await;
                lease(store, &id, "phone", NOW).await;
                let second = begin_edit(store, &id, None, "laptop", "editor", NOW + 1)
                    .await
                    .unwrap();
                assert!(
                    matches!(&second, BeginEditOutcome::Locked { owner_device_id, expires_at_ms }
                        if owner_device_id == "phone" && *expires_at_ms == NOW + lease_ms),
                    "{name}: {second:?}"
                );
                lease(store, &id, "laptop", NOW + lease_ms).await;
            }
            Self::RenewAfterExpiryIsLostAndNeedsReview => {
                let id = seed(store, "slow", &[]).await;
                let (token, _) = lease(store, &id, "phone", NOW).await;
                let renewed = renew_edit(store, &id, &token, NOW + lease_ms / 2)
                    .await
                    .unwrap();
                let RenewEditOutcome::Renewed { expires_at_ms } = renewed else {
                    panic!("{name}: a live lease renews, got {renewed:?}");
                };
                assert_eq!(expires_at_ms, NOW + lease_ms / 2 + lease_ms, "{name}");
                assert_eq!(
                    renew_edit(store, &id, &token, expires_at_ms).await.unwrap(),
                    RenewEditOutcome::Lost,
                    "{name}"
                );
                // Expiry never makes the row sendable on its own.
                assert_eq!(
                    head_kind(store, expires_at_ms + 1).await,
                    "review",
                    "{name}"
                );
                assert_eq!(
                    refused(claimable(store, &id, None, false).await),
                    Some("blocked"),
                    "{name}"
                );
                assert_eq!(
                    finish_edit(store, &id, &token, Finish::ReleaseUnchanged)
                        .await
                        .unwrap(),
                    FinishEditOutcome::Released,
                    "{name}"
                );
                assert_eq!(
                    head_kind(store, expires_at_ms + 2).await,
                    "ready:slow",
                    "{name}"
                );
            }
            Self::ForeignLeaseCannotFinish => {
                let id = seed(store, "mine", &[]).await;
                let (token, _) = lease(store, &id, "phone", NOW).await;
                let other = uuid::Uuid::new_v4().to_string();
                for at in [NOW + 1, NOW + lease_ms + 1] {
                    assert_eq!(
                        finish_edit(store, &id, &other, Finish::Discard)
                            .await
                            .unwrap(),
                        FinishEditOutcome::Lost,
                        "{name} at {at}"
                    );
                    assert_eq!(
                        renew_edit(store, &id, &other, at).await.unwrap(),
                        RenewEditOutcome::Lost,
                        "{name} at {at}"
                    );
                }
                assert_eq!(
                    finish_edit(store, &id, &token, Finish::Discard)
                        .await
                        .unwrap(),
                    FinishEditOutcome::Discarded,
                    "{name}"
                );
                assert_eq!(store.order().await, Vec::<String>::new(), "{name}");
                let released = finish_edit(store, &id, &token, Finish::Cancel)
                    .await
                    .unwrap();
                assert_eq!(released, FinishEditOutcome::Missing, "{name}");
            }
            Self::RetypeDuringEditCommitsIntoConflict => {
                let id = seed(store, "original", &[]).await;
                let (token, base) = lease(store, &id, "phone", NOW).await;
                assert!(
                    update(store, &id, None, S::edit("retyped elsewhere", &[]))
                        .await
                        .unwrap(),
                    "{name}"
                );
                let outcome = finish_edit(
                    store,
                    &id,
                    &token,
                    Finish::Commit {
                        expected_version: base,
                        content: S::edit("my edit", &[]),
                    },
                )
                .await
                .unwrap();
                assert_eq!(
                    outcome,
                    FinishEditOutcome::Conflict {
                        current_text: "retyped elsewhere".into()
                    },
                    "{name}"
                );
                // The retype kept the gate: the row still waits for its editor.
                assert_eq!(head_kind(store, NOW + 1).await, "editing", "{name}");
            }
            Self::MoveOrRemoveDuringEdit => {
                let first = seed(store, "one", &[]).await;
                let second = seed(store, "two", &[]).await;
                let (token, base) = lease(store, &first, "phone", NOW).await;
                assert!(move_to(store, &first, None, 1).await.unwrap(), "{name}");
                assert_eq!(store.order().await, vec![second.clone(), first.clone()]);
                assert_eq!(head_kind(store, NOW + 1).await, "ready:two", "{name}");
                assert_eq!(
                    refused(claimable(store, &first, None, false).await),
                    Some("blocked"),
                    "{name}: the gate moved with the row"
                );
                assert!(remove(store, &first, None).await.unwrap(), "{name}");
                let finish = Finish::Commit {
                    expected_version: base,
                    content: S::edit("edited", &[]),
                };
                assert_eq!(
                    finish_edit(store, &first, &token, finish).await.unwrap(),
                    FinishEditOutcome::Missing,
                    "{name}"
                );
                assert_eq!(store.order().await, vec![second], "{name}");
            }
            Self::GatedRowsAreNotClaimable => {
                let plain = seed(store, "plain", &[]).await;
                let files = seed(
                    store,
                    "with files",
                    &["/home/zuse/.zuse-data/uploads/u1/a.png"],
                )
                .await;
                assert_eq!(
                    refused(claimable(store, &files, None, true).await),
                    Some("attachments"),
                    "{name}"
                );
                assert!(
                    claimable(store, &files, None, false)
                        .await
                        .unwrap()
                        .is_some()
                );
                lease(store, &plain, "phone", NOW).await;
                for steer in [true, false] {
                    assert_eq!(
                        refused(claimable(store, &plain, None, steer).await),
                        Some("blocked"),
                        "{name}"
                    );
                }
            }
            Self::NewMessageResumesPausedQueue => {
                seed(store, "before stop", &[]).await;
                store.set_paused(true).await.unwrap();
                assert!(store.paused().await.unwrap(), "{name}");
                seed(store, "after stop", &[]).await;
                assert!(!store.paused().await.unwrap(), "{name}");
            }
            Self::StaleVersionIsRefused => {
                let id = seed(store, "v1", &[]).await;
                let Some(row) = store.row(&id).await.unwrap() else {
                    panic!("{name}: row exists");
                };
                assert!(
                    update(store, &id, Some(&row.version), S::edit("v2", &[]))
                        .await
                        .unwrap()
                );
                let stale = Some(row.version.as_str());
                assert_eq!(
                    refused(move_to(store, &id, stale, 0).await),
                    Some("changed"),
                    "{name}"
                );
                assert_eq!(refused(remove(store, &id, stale).await), Some("changed"));
                assert_eq!(
                    refused(claimable(store, &id, stale, false).await),
                    Some("changed"),
                    "{name}"
                );
                assert_eq!(
                    refused(begin_edit(store, &id, stale, "phone", "editor", NOW).await),
                    Some("changed"),
                    "{name}"
                );
                assert_eq!(store.order().await, vec![id], "{name}");
            }
        }
    }
}
