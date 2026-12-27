//! Why a turn failed or ended without a known outcome, as a fixed vocabulary.
//!
//! The provider's error text can carry prompt or transcript content, so it
//! never leaves the computer. Only the class does: the engine classifies the
//! agent's error, the cloud runtime reports the class as a failed turn's error
//! code, the server records it as the row's `failureClass`, and every app
//! explains it with [`FailureClass::wording`].
use serde::{Deserialize, Serialize};

/// Serialized as the wire strings other binaries and older apps read
/// (`model_capacity`, `auth_failed` …). Never rename a variant's string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureClass {
    /// The model provider is overloaded or rate limited the request.
    ModelCapacity,
    /// The installed CLI rejected a model it cannot run.
    CliModelUnsupported,
    /// The agent's sign-in or API key was refused or has expired.
    AuthFailed,
    /// The agent process exited or its stream ended without finishing.
    HarnessCrash,
    /// The computer lost the turn (its runtime restarted under it, or it went
    /// to sleep before the agent read the message). Only the server, the cloud
    /// runtime's restart recovery and the engine's memory sleep report it.
    RuntimeLost,
    /// The agent could not reach its provider.
    Network,
    /// A request inside the turn timed out.
    Timeout,
    /// The turn reported no progress for the liveness window and was ended.
    Stalled,
    /// The agent refused the turn before anything ran (no model could be
    /// resolved, nothing was spawned). Sending it again is safe.
    NotStarted,
    /// The model cannot take something the turn asked of it (images, tools,
    /// a reasoning level). Older apps read it as no known reason.
    UnsupportedInput,
    /// A person's Stop ended the turn the message was for before the agent
    /// read it. Only the server reports it. Older apps read it as no known
    /// reason.
    Stopped,
    Unknown,
}

/// What a class means for the user: a short title and what to do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wording {
    pub title: &'static str,
    pub next: &'static str,
}

impl FailureClass {
    pub const ALL: [Self; 12] = [
        Self::ModelCapacity,
        Self::CliModelUnsupported,
        Self::AuthFailed,
        Self::HarnessCrash,
        Self::RuntimeLost,
        Self::Network,
        Self::Timeout,
        Self::Stalled,
        Self::NotStarted,
        Self::UnsupportedInput,
        Self::Stopped,
        Self::Unknown,
    ];

    /// The wire string (the same one serde writes).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ModelCapacity => "model_capacity",
            Self::CliModelUnsupported => "cli_model_unsupported",
            Self::AuthFailed => "auth_failed",
            Self::HarnessCrash => "harness_crash",
            Self::RuntimeLost => "runtime_lost",
            Self::Network => "network",
            Self::Timeout => "timeout",
            Self::Stalled => "stalled",
            Self::NotStarted => "not_started",
            Self::UnsupportedInput => "unsupported_input",
            Self::Stopped => "stopped",
            Self::Unknown => "unknown",
        }
    }

    /// The class an execution row's error code reads as. A class is its own
    /// code; older runtimes' and the server's own codes map to a class, and
    /// an interrupted turn has none.
    pub fn from_error_code(code: Option<&str>) -> Option<Self> {
        let code = code?;
        if let Some(class) = Self::ALL.into_iter().find(|class| class.as_str() == code) {
            return Some(class);
        }
        Some(match code {
            "runtime-process-lost" | "runtime-execution-replaced" | "delivery-outcome-unknown" => {
                Self::RuntimeLost
            }
            "turn-interrupted" => return None,
            _ => Self::Unknown,
        })
    }

    /// Classify an agent's error text. Matching is on lowercase keywords
    /// only; the text itself is never stored or sent.
    pub fn classify(message: &str) -> Self {
        let text = message.to_ascii_lowercase();
        let any = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
        if text == "cli_model_unsupported"
            || (text.contains("model") && text.contains("not supported") && text.contains("codex"))
            || text.contains("unsupported_model")
        {
            Self::CliModelUnsupported
        } else if any(&[
            // The request builder's refusals ("Model request failed
            // (unsupported_tools)"), also behind `managed_inference_`.
            "unsupported_images",
            "unsupported_image",
            "unsupported_tools",
            "unsupported_reasoning",
            "unsupported_inference_input",
            "unsupported_inference_tools",
            "unsupported_inference_reasoning",
            // Larger than a model request may be.
            "managed_inference_http_413",
        ]) {
            Self::UnsupportedInput
        } else if any(&[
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
            // Zuse credits: the gateway or its provider could not serve the
            // request right now ("Model request failed
            // (managed_inference_http_503)", or the credits message).
            "credits are temporarily unavailable",
            "managed_inference_http_5",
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
        } else if any(&["stopped responding"]) {
            // Before timeouts: a stalled model request names its code
            // ("The model stopped responding. Try again.
            // (model_headers_timeout)").
            Self::Stalled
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
            "could not be reached",
        ]) {
            Self::Network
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

    /// How a turn that failed for this reason reads. `None` for `Unknown`,
    /// which keeps the generic wording and offers no class-specific Retry.
    pub fn wording(self) -> Option<Wording> {
        let (title, next) = match self {
            Self::CliModelUnsupported => (
                "Model needs a newer Codex",
                "Update Codex on this computer or choose another model.",
            ),
            Self::ModelCapacity => (
                "Model at capacity",
                "The model's provider is busy right now. Retry in a minute, or pick another model.",
            ),
            Self::AuthFailed => (
                "Agent sign-in failed",
                "The agent's account was refused or expired. Reconnect it, then Retry.",
            ),
            Self::HarnessCrash => (
                "Agent stopped unexpectedly",
                "The agent exited before finishing. Retry to send your message again.",
            ),
            Self::RuntimeLost => (
                "Computer lost this turn",
                "The computer restarted while the agent worked. Retry to send your message again.",
            ),
            Self::Network => (
                "Agent couldn't reach its provider",
                "The connection to the model failed. Retry in a moment.",
            ),
            Self::Timeout => (
                "Agent timed out",
                "A request to the model took too long. Retry to send your message again.",
            ),
            Self::Stalled => (
                "Agent stopped responding",
                "It made no progress for a long time, so the turn was ended and your queue moved on. Retry to send it again.",
            ),
            Self::NotStarted => (
                "Agent didn't start",
                "Nothing ran on the computer. Retry to send your message again.",
            ),
            Self::UnsupportedInput => (
                "This model can't do that",
                "This model can't take part of this message (an image, tools or that reasoning level). Pick another model, then Retry.",
            ),
            Self::Stopped => (
                "Message stopped",
                "It was stopped before the agent read it. Retry to send it again.",
            ),
            Self::Unknown => return None,
        };
        Some(Wording { title, next })
    }
}

#[cfg(test)]
mod tests {
    use super::FailureClass::{self, *};

    /// The strings the cloud runtime reports, the server stores and maps,
    /// and older apps read from `failureClass`.
    const WIRE: [(&str, FailureClass); 12] = [
        ("model_capacity", ModelCapacity),
        ("cli_model_unsupported", CliModelUnsupported),
        ("auth_failed", AuthFailed),
        ("harness_crash", HarnessCrash),
        ("runtime_lost", RuntimeLost),
        ("network", Network),
        ("timeout", Timeout),
        ("stalled", Stalled),
        ("not_started", NotStarted),
        ("unsupported_input", UnsupportedInput),
        ("stopped", Stopped),
        ("unknown", Unknown),
    ];

    #[test]
    fn unknown_cli_model_rejection_has_a_typed_actionable_error() {
        let rejection =
            "The 'gpt-6.3-astra' model is not supported when using Codex with a ChatGPT account";
        let class = FailureClass::classify(rejection);
        assert_eq!(class, CliModelUnsupported);
        assert_eq!(
            FailureClass::from_error_code(Some(class.as_str())),
            Some(class)
        );
        assert!(
            class
                .wording()
                .unwrap()
                .next
                .contains("choose another model")
        );
        assert_eq!(FailureClass::classify("not supported by the tool"), Unknown);
    }

    /// ZUSE-303: a model refusing part of a turn read as "unknown", so the
    /// app showed nothing.
    #[test]
    fn unsupported_model_input_has_a_readable_class() {
        for text in [
            "Model request failed (unsupported_images).",
            "Model request failed (managed_inference_unsupported_images).",
            "Model request failed (unsupported_tools).",
            "Model request failed (unsupported_reasoning).",
            "Model request failed (unsupported_reasoning_level).",
            "Model request failed (managed_inference_unsupported_inference_input).",
            "Model request failed (managed_inference_http_413).",
        ] {
            assert_eq!(FailureClass::classify(text), UnsupportedInput, "{text}");
        }
        let wording = UnsupportedInput.wording().unwrap();
        assert!(wording.title.starts_with("This model can't"));
        assert_eq!(
            FailureClass::from_error_code(Some("unsupported_input")),
            Some(UnsupportedInput)
        );
    }

    /// SILENT-5: a credit-model turn waited seven minutes on a stream that
    /// carried no model events. A model that stops responding ends the turn
    /// as `stalled`, never as silence or an unexplained failure.
    #[test]
    fn a_stalled_model_request_reads_as_stalled() {
        for text in [
            "The model stopped responding. Try again. (model_stalled)",
            "The model stopped responding. Try again. (managed_inference_model_stalled)",
            "The model stopped responding. Try again. (model_headers_timeout)",
            "The model stopped responding. Try again. (managed_inference_model_stream_timeout)",
        ] {
            assert_eq!(FailureClass::classify(text), Stalled, "{text}");
        }
        assert_eq!(
            FailureClass::classify("request timed out after 60s"),
            Timeout
        );
    }

    #[test]
    fn wire_strings_stay_what_other_binaries_read() {
        assert_eq!(WIRE.map(|(_, class)| class), FailureClass::ALL);
        for (text, class) in WIRE {
            assert_eq!(serde_json::to_value(class).unwrap(), text);
            assert_eq!(
                serde_json::from_value::<FailureClass>(text.into()).unwrap(),
                class
            );
            assert_eq!(FailureClass::from_error_code(Some(text)), Some(class));
        }
    }

    #[test]
    fn older_and_server_error_codes_read_as_a_class() {
        for (code, class) in [
            ("runtime-process-lost", Some(RuntimeLost)),
            ("runtime-execution-replaced", Some(RuntimeLost)),
            ("delivery-outcome-unknown", Some(RuntimeLost)),
            ("agent-turn-failed", Some(Unknown)),
            ("execution-outcome-unknown", Some(Unknown)),
            ("cloud_command_upload_missing", Some(Unknown)),
            ("turn-interrupted", None),
        ] {
            assert_eq!(FailureClass::from_error_code(Some(code)), class, "{code}");
        }
        assert_eq!(FailureClass::from_error_code(None), None);
    }

    #[test]
    fn claude_code_errors_map_to_a_class() {
        for (text, class) in [
            (
                "API Error: 529 {\"type\":\"overloaded_error\"}",
                ModelCapacity,
            ),
            ("401 Unauthorized: invalid x-api-key", AuthFailed),
            ("Please log in again to continue", AuthFailed),
        ] {
            assert_eq!(FailureClass::classify(text), class, "{text}");
        }
    }

    #[test]
    fn codex_errors_map_to_a_class() {
        for (text, class) in [
            ("unexpected status 429 Too Many Requests", ModelCapacity),
            ("Codex stopped responding, so this turn was ended.", Stalled),
            ("codex app-server exited with exit status: 1", HarnessCrash),
        ] {
            assert_eq!(FailureClass::classify(text), class, "{text}");
        }
    }

    #[test]
    fn provider_and_transport_errors_map_to_a_class() {
        for (text, class) in [
            (
                "Selected model is at capacity. Please try a different model.",
                ModelCapacity,
            ),
            ("request timed out after 60s", Timeout),
            (
                "error sending request: dns error: failed to lookup address",
                Network,
            ),
            ("something odd", Unknown),
        ] {
            assert_eq!(FailureClass::classify(text), class, "{text}");
        }
    }

    /// A failed credit turn reads as a busy provider (Retry), not an
    /// unexplained failure; an unreachable credits gateway as a network one.
    #[test]
    fn credit_turn_failures_have_a_class() {
        for (text, class) in [
            (
                "Model request failed (managed_inference_http_503).",
                ModelCapacity,
            ),
            (
                "Zuse credits are temporarily unavailable. Try again shortly.",
                ModelCapacity,
            ),
            (
                "Zuse credits could not be reached from this computer. Send the message again in a moment.",
                Network,
            ),
        ] {
            assert_eq!(FailureClass::classify(text), class, "{text}");
        }
    }
}
