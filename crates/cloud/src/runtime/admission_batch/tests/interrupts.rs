//! Real sealed admission and runtime lease races; no provider or model fixtures.
use super::*;
pub(super) async fn native(
    control: &RuntimeControl,
    pool: &PgPool,
    id: &str,
    cid: &str,
) -> zuse_protocol::cloud_commands::CloudSessionCommand {
    let envelope: Value = sqlx::query_scalar(
        "SELECT envelope FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2",
    )
    .bind(id)
    .bind(cid)
    .fetch_one(pool)
    .await
    .unwrap();
    let wrapped: String = sqlx::query_scalar(
        "SELECT wrapped_transcript_key FROM api_cloud_workspaces WHERE workspace_id=$1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap();
    let raw = control
        .master
        .open_transcript_key("user-test", id, &wrapped)
        .unwrap();
    let key = zuse_cloud_runtime::mailbox::CommandKey::parse(&raw).unwrap();
    let envelope = serde_json::from_value(envelope).unwrap();
    serde_json::from_slice(&key.decrypt(&envelope).unwrap()).unwrap()
}

// A guest that refused a message before anything ran (here: an attachment
// that is not one of its uploads) acknowledges Rejected with the reason. The
// message fails with that reason and the next one is admitted and delivered,
// with no unknown outcome to review.

// Native steering transfers inference ownership onto a control transport lane.
// Exercise real encrypted admission, runtime lease and authenticated progress.
