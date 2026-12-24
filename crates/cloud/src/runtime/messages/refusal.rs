//! Which of the server's answers are final for a sender of the message
//! routes. A code listed here is answered as a
//! [`zuse_protocol::messages::Refusal`]; any other error keeps its own body,
//! which a sender reads as no answer and sends the same bytes again.
use crate::error::{ApiError, ErrorCode};
use axum::{
    Json,
    response::{IntoResponse, Response},
};
use zuse_protocol::{
    cloud_handoff,
    messages::{Refusal, RefusalReason},
};

/// A body that is not the request the route takes.
pub const MALFORMED: &str = "cloud_task_command_invalid";
/// A goal cannot wait its turn on a computer.
pub(super) const GOAL: &str = "cloud_task_queue_goal_execution_unavailable";
/// The id is another message's queue id, from an app that named them apart.
pub(in crate::runtime) const ID_TAKEN: &str = "cloud_task_queue_identity_invalid";
/// An archived computer from before the server accepted messages: nothing
/// can send it one, so it is not brought back. Its app says "This computer
/// is too old to bring back. Create a new computer to continue."
pub(in crate::runtime) const RECREATE: &str = "cloud_computer_recreate_required";

const REFUSALS: &[(&str, RefusalReason)] = {
    use RefusalReason::*;
    &[
        (MALFORMED, Invalid),
        (GOAL, Invalid),
        (ID_TAKEN, Invalid),
        ("cloud_task_input_invalid", Invalid),
        ("cloud_task_input_too_large", Invalid),
        ("cloud_task_command_too_large", Invalid),
        ("cloud_task_command_identity_invalid", Invalid),
        ("cloud_task_message_invalid", Invalid),
        ("cloud_task_assets_too_large", Invalid),
        ("cloud_task_asset_invalid", Invalid),
        ("cloud_task_queue_selection_invalid", Invalid),
        ("cloud_task_queue_relative_reference_required", Invalid),
        ("cloud_task_payer_mismatch", Invalid),
        ("cloud_task_permission_policy_invalid", Invalid),
        ("cloud_task_queue_full", Invalid),
        ("invalid_launch_asset", Invalid),
        ("cloud_task_message_source_not_allowed", NotAllowed),
        ("workspace_sharing_changed", NotAllowed),
        ("workspace_access_denied", NotAllowed),
        ("agent_connection_personal_only", NotAllowed),
        ("cloud_task_queue_author_review_required", NotAllowed),
        ("cloud_task_session_not_registered", ConversationUnavailable),
        ("cloud_workspace_unavailable", ConversationUnavailable),
        ("cloud_workspace_not_found", ConversationUnavailable),
        ("cloud_task_command_not_found", ConversationUnavailable),
        (
            "server_command_admission_update_required",
            ConversationUnavailable,
        ),
        (RECREATE, ConversationUnavailable),
        (cloud_handoff::IN_PROGRESS, ConversationUnavailable),
        (cloud_handoff::CHAT_MOVED, ConversationUnavailable),
        ("cloud_task_model_not_installed", ModelNotOffered),
        ("cloud_task_model_required", ModelNotOffered),
        ("cloud_task_model_reasoning_invalid", ModelNotOffered),
        ("cloud_task_model_option_invalid", ModelNotOffered),
        ("cloud_task_agent_required", ModelNotOffered),
        ("cloud_task_agent_not_installed", ModelNotOffered),
        ("workspace_agent_switch_update_required", ModelNotOffered),
        ("agent_connection_required", AgentNotConnected),
        (
            "workspace_model_connection_required_for_shared_edit",
            AgentNotConnected,
        ),
        ("launch_asset_incomplete", FileMissing),
        ("launch_asset_manifest_conflict", FileMissing),
        ("launch_asset_released", FileMissing),
        ("workspace_plan_required", PlanOrCreditsNeeded),
        ("cloud_entitlement_required", PlanOrCreditsNeeded),
        ("cloud_billing_hold", PlanOrCreditsNeeded),
        ("cloud_billing_period_missing", PlanOrCreditsNeeded),
        ("cloud_usage_hold", PlanOrCreditsNeeded),
        ("cloud_usage_plan_required", PlanOrCreditsNeeded),
        ("cloud_member_limit_reached", PlanOrCreditsNeeded),
        ("workspace_machine_limit_reached", PlanOrCreditsNeeded),
        ("workspace_agreement_expired", PlanOrCreditsNeeded),
        (
            "managed_inference_subscription_required",
            PlanOrCreditsNeeded,
        ),
        ("cloud_task_queue_not_found", MessageChanged),
        ("cloud_task_queue_already_claimed", MessageChanged),
        ("cloud_task_queue_changed", MessageChanged),
        ("cloud_task_queue_edit_locked", MessageChanged),
        ("cloud_task_queue_review_required", MessageChanged),
        ("cloud_task_message_not_retryable", MessageChanged),
    ]
};

/// What `error` refuses, when it is a refusal: a 4xx with a listed code.
pub fn refusal_of(error: &ApiError, message: Option<&str>) -> Option<Refusal> {
    if !error.status.is_client_error() {
        return None;
    }
    let (_, reason) = REFUSALS.iter().find(|(code, _)| *code == error.code)?;
    Some(Refusal {
        reason: *reason,
        code: error.code.to_owned(),
        reference: message.map(super::reference),
        missing: vec![],
    })
}

/// The reason `error` is refused for, as the word senders read.
pub(super) fn reason_word(error: &ApiError) -> Option<String> {
    let reason = serde_json::to_value(refusal_of(error, None)?.reason).ok()?;
    reason.as_str().map(str::to_owned)
}

impl crate::runtime::RuntimeControl {
    /// [`refusal_of`], and for a file that is missing, which of `files` (the
    /// asset ids the message carries) the server no longer holds ready.
    pub async fn refusal(
        &self,
        workspace: &str,
        error: &ApiError,
        message: Option<&str>,
        files: &[String],
    ) -> Option<Refusal> {
        let mut refusal = refusal_of(error, message)?;
        if refusal.reason == RefusalReason::FileMissing && !files.is_empty() {
            // Best effort: the refusal stands without the list.
            let held: Vec<String> = sqlx::query_scalar("SELECT asset_id FROM zuse_rust_launch_assets WHERE workspace_id=$1 AND asset_id=ANY($2) AND state='ready'")
                .bind(workspace).bind(files).fetch_all(&self.pool).await.unwrap_or_else(|_| files.to_vec());
            refusal.missing = files
                .iter()
                .filter(|file| !held.contains(file))
                .cloned()
                .collect();
        }
        Some(refusal)
    }
}

/// The reply of a message route to `error`, about `message` when it names one.
pub fn reply(error: ApiError, message: Option<&str>) -> Response {
    let refusal = refusal_of(&error, message);
    reply_with(error, refusal)
}

/// The reply to `error` with the refusal it was read as.
pub fn reply_with(error: ApiError, refusal: Option<Refusal>) -> Response {
    let Some(refusal) = refusal else {
        return error.into_response();
    };
    let mut response = (error.status, Json(refusal)).into_response();
    response.extensions_mut().insert(ErrorCode(error.code));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::messages::{Answer, answer_of};

    async fn read(response: Response) -> (u16, Vec<u8>) {
        let status = response.status().as_u16();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, body.to_vec())
    }

    #[tokio::test]
    async fn a_listed_code_is_a_refusal_and_anything_else_is_no_answer() {
        let (status, body) = read(reply(
            ApiError::conflict("cloud_task_queue_changed"),
            Some("message-1"),
        ))
        .await;
        assert_eq!(
            answer_of(status, &body),
            Answer::Refused(Refusal {
                reason: RefusalReason::MessageChanged,
                code: "cloud_task_queue_changed".into(),
                reference: Some("KQNRG2T3".into()),
                missing: vec![],
            })
        );
        for error in [
            ApiError::unavailable("cloud_database_unavailable"),
            // Listed, but not said as a 4xx.
            ApiError::unavailable("cloud_task_queue_changed"),
            ApiError::unauthorized("unauthorized"),
            ApiError::conflict("a_code_nobody_listed"),
            ApiError::not_found("not_found"),
        ] {
            let (status, body) = read(reply(error.clone(), None)).await;
            assert_eq!(answer_of(status, &body), Answer::None, "{}", error.code);
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap()["error"],
                error.code
            );
        }
    }

    #[test]
    fn every_code_is_listed_once_and_no_message_is_refused_for_its_bytes() {
        let mut codes: Vec<_> = REFUSALS.iter().map(|(code, _)| code).collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), REFUSALS.len());
        for gone in [
            "cloud_task_queue_identity_conflict",
            "cloud_task_command_idempotency_conflict",
        ] {
            assert!(refusal_of(&ApiError::conflict(gone), None).is_none());
        }
    }
}
