//! A computer from before the server accepted messages is never brought
//! back: nothing can send it a message.
use super::asset_release::{WS, access};
use super::message_record::idle;
use super::*;
use crate::runtime::messages::refusal;
use zuse_protocol::cloud_lifecycle::Action;
use zuse_protocol::messages::RefusalReason;

const RECREATE: &str = "cloud_computer_recreate_required";

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_archived_computer_from_before_server_messages_is_not_brought_back() {
    let f = idle().await;
    let archive = "UPDATE api_cloud_workspaces SET state='archived',desired_state='archived' WHERE workspace_id=$1";
    sqlx::query(archive)
        .bind(WS)
        .execute(&f.pool)
        .await
        .unwrap();
    // One the server accepts messages for is not refused for its age.
    let current = f
        .control
        .lifecycle_action(WS, &access(), Action::Unarchive, Some("current"), f.now)
        .await;
    assert_ne!(
        current.err().map(|refused| refused.code),
        Some(RECREATE)
    );
    for key in [
        "commandDeliveryMode",
        "rustCommandAdmissionVersion",
        "rustCommandMailboxEnabled",
        "runtimeRpcProtocol",
    ] {
        sqlx::query(archive)
            .bind(WS)
            .execute(&f.pool)
            .await
            .unwrap();
        let before: Value =
            sqlx::query_scalar("UPDATE api_cloud_workspaces SET request_config=request_config-$2 WHERE workspace_id=$1 RETURNING to_jsonb(api_cloud_workspaces)-'request_config'")
                .bind(WS)
                .bind(key)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        let refused = f
            .control
            .lifecycle_action(WS, &access(), Action::Unarchive, Some(key), f.now)
            .await
            .unwrap_err();
        assert_eq!(
            (refused.status.as_u16(), refused.code),
            (409, RECREATE),
            "without {key}"
        );
        // A final answer, named for support like every refusal.
        let body = refusal::refusal_of(&refused, Some("message-1")).expect("a refusal");
        assert_eq!(body.reason, RefusalReason::ConversationUnavailable);
        assert_eq!(body.code, RECREATE);
        assert_eq!(body.reference.as_deref(), Some("KQNRG2T3"));
        let after: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w)-'request_config' FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(WS)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(after, before, "nothing of it changed");
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config||$2 WHERE workspace_id=$1")
            .bind(WS)
            .bind(json!({"commandDeliveryMode":zuse_protocol::cloud_task_commands::MODE,"rustCommandAdmissionVersion":zuse_protocol::cloud_task_commands::VERSION,"rustCommandMailboxEnabled":true,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC}))
            .execute(&f.pool)
            .await
            .unwrap();
    }
    f.close().await;
}
