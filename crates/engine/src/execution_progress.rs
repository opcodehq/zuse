//! Factual turn boundaries; admission and provider text are separate concerns.
use crate::EngineError;
use std::sync::Arc;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    WaitingInput,
    Completed,
    Cancelled,
    Failed,
    OutcomeUnknown,
}
/// Why a turn failed or ended without a known outcome, as a fixed vocabulary.
/// The provider's error text can carry prompt or transcript content, so it
/// never leaves the computer; only this class does, for the server to record
/// and every app to explain plainly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureReason {
    /// The model provider is overloaded or rate limited the request.
    ModelCapacity,
    /// The agent's sign-in or API key was refused or has expired.
    AuthFailed,
    /// The agent process exited or its stream ended without finishing.
    HarnessCrash,
    /// The agent could not reach its provider.
    Network,
    /// A request inside the turn timed out.
    Timeout,
    /// The turn reported no progress for the liveness window and was ended.
    Stalled,
    Unknown,
}
impl FailureReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ModelCapacity => "model_capacity",
            Self::AuthFailed => "auth_failed",
            Self::HarnessCrash => "harness_crash",
            Self::Network => "network",
            Self::Timeout => "timeout",
            Self::Stalled => "stalled",
            Self::Unknown => "unknown",
        }
    }
    /// Classify a driver's error text. Matching is on lowercase keywords only;
    /// the text itself is never stored or sent.
    pub fn classify(message: &str) -> Self {
        let text = message.to_ascii_lowercase();
        let any = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
        if any(&[
            "at capacity",
            "capacity",
            "overloaded",
            "rate limit",
            "rate-limit",
            "ratelimit",
            "too many requests",
            "429",
            "529",
            "quota",
            "usage limit",
            "resource_exhausted",
            "server is busy",
        ]) {
            Self::ModelCapacity
        } else if any(&[
            "unauthorized",
            "401",
            "403",
            "forbidden",
            "authentication",
            "not authenticated",
            "invalid api key",
            "invalid_api_key",
            "api key",
            "please log in",
            "please login",
            "log in again",
            "login required",
            "token expired",
            "expired token",
            "credential",
            "oauth",
        ]) {
            Self::AuthFailed
        } else if any(&["timed out", "timeout", "deadline exceeded"]) {
            Self::Timeout
        } else if any(&[
            "could not resolve",
            "dns",
            "connection refused",
            "connection reset",
            "network",
            "unreachable",
            "econnreset",
            "econnrefused",
            "enotfound",
            "tls",
            "broken pipe",
            "error sending request",
        ]) {
            Self::Network
        } else if any(&["stopped responding"]) {
            Self::Stalled
        } else if any(&[
            "exited",
            "exit code",
            "exit status",
            "crashed",
            "signal",
            "panicked",
            "stream ended",
            "closed unexpectedly",
            "eof",
            "failed to spawn",
            "no such file",
        ]) {
            Self::HarnessCrash
        } else {
            Self::Unknown
        }
    }
}
#[derive(Clone, Debug)]
pub struct Fact {
    pub chat_id: String,
    pub message_id: String,
    pub command_id: Option<String>,
    pub assistant_message_id: Option<String>,
    pub state: State,
    /// Set only for `Failed` and `OutcomeUnknown`.
    pub reason: Option<FailureReason>,
    pub at: i64,
}
pub type Observer = Arc<dyn Fn(&Fact) -> Result<(), EngineError> + Send + Sync>;

#[cfg(test)]
mod tests {
    use super::FailureReason::{self, *};
    #[test]
    fn driver_errors_map_to_a_fixed_class() {
        for (text, class) in [
            (
                "Selected model is at capacity. Please try a different model.",
                ModelCapacity,
            ),
            ("unexpected status 429 Too Many Requests", ModelCapacity),
            (
                "API Error: 529 {\"type\":\"overloaded_error\"}",
                ModelCapacity,
            ),
            ("401 Unauthorized: invalid x-api-key", AuthFailed),
            ("Please log in again to continue", AuthFailed),
            ("request timed out after 60s", Timeout),
            (
                "error sending request: dns error: failed to lookup address",
                Network,
            ),
            ("Codex stopped responding, so this turn was ended.", Stalled),
            ("codex app-server exited with exit status: 1", HarnessCrash),
            ("something odd", Unknown),
        ] {
            assert_eq!(FailureReason::classify(text), class, "{text}");
        }
    }
    #[test]
    fn classes_are_short_identifiers() {
        for class in [
            ModelCapacity,
            AuthFailed,
            HarnessCrash,
            Network,
            Timeout,
            Stalled,
            Unknown,
        ] {
            assert!(
                class
                    .as_str()
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'_')
            );
        }
    }
}
