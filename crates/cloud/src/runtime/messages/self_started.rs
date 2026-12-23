//! The one message that does not enter through [`super::accept`]: a turn its
//! computer started itself, for an automation of the project it holds. The
//! computer picks the conversation, the model and the prompt; the server
//! hears of the turn from the computer and keeps its record from then on.
use super::*;

/// What a computer says of a turn it started itself, before its first report
/// about it (`POST …/runtime/commands/self-started`).
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfStarted {
    pub command_id: String,
    pub session_id: String,
    pub message_id: String,
    pub automation_id: String,
    pub text: String,
    pub fingerprint: String,
    pub storage_incarnation_id: String,
}

impl RuntimeControl {
    pub async fn self_started_turn(
        &self,
        _id: &str,
        _credential: &str,
        _turn: &SelfStarted,
        _now: i64,
    ) -> Result<Value, ApiError> {
        // What a report about a turn the server never sealed answers today.
        Err(ApiError::not_found("cloud_task_command_not_found"))
    }
}
