//! Shared filtering and sampling prompt for predicted next composer prompts.
//!
//! Providers either stream a native prediction after a completed turn (Claude
//! Code's `prompt_suggestion`, ACP's `prompt_suggestions_update`) or sample a
//! lightweight throwaway turn with [`PROMPT_SUGGESTION_INSTRUCTION`] (Codex's
//! `thread/sample`). Every candidate passes through [`offerable_prompt_suggestion`]
//! before leaving the driver so empty dashes, automatic notification echoes, or
//! repeated attachment-only prompts never surface in the composer.

/// Instruction for providers that predict the next prompt by sampling a
/// throwaway turn (matches T3 Code's `PROMPT_SUGGESTION_INSTRUCTION`).
pub const PROMPT_SUGGESTION_INSTRUCTION: &str = "Predict the human user's next message in their own words, under 20 words. Never mimic automatic notifications. If there's no clear follow-up, reply with nothing. Output only the message. Do not use tools.";

/// Return the trimmed suggestion to offer after a completed turn, or `None`
/// when it is not worth offering in the composer.
pub fn offerable_prompt_suggestion(
    suggestion: &str,
    user_prompt: &str,
    has_attachments: bool,
) -> Option<String> {
    let text = suggestion.trim();
    if !text.chars().any(char::is_alphanumeric) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("delegated task") || starts_with_pr_update(&lower) {
        return None;
    }
    if has_attachments && !user_prompt.trim().is_empty() {
        let trimmed_prompt = user_prompt.trim().to_ascii_lowercase();
        if trimmed_prompt == lower {
            return None;
        }
    }
    Some(text.to_owned())
}

fn starts_with_pr_update(lower: &str) -> bool {
    let Some(rest) = lower.strip_prefix("update on pull request #") else {
        return false;
    };
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return false;
    }
    let after = &rest[digits..];
    after.starts_with(" (") || after.starts_with(',') || after.starts_with(':')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_normal_follow_up() {
        assert_eq!(
            offerable_prompt_suggestion("  Run the test suite now  ", "Fix the bug", false),
            Some("Run the test suite now".to_owned())
        );
    }

    #[test]
    fn rejects_empty_or_punctuation_only() {
        assert_eq!(offerable_prompt_suggestion("", "hi", false), None);
        assert_eq!(offerable_prompt_suggestion("   ", "hi", false), None);
        assert_eq!(offerable_prompt_suggestion("—", "hi", false), None);
        assert_eq!(offerable_prompt_suggestion("...", "hi", false), None);
    }

    #[test]
    fn rejects_automatic_notification_echoes() {
        assert_eq!(
            offerable_prompt_suggestion("Delegated task finished", "hi", false),
            None
        );
        assert_eq!(
            offerable_prompt_suggestion("Update on pull request #42: CI passed", "hi", false),
            None
        );
        assert_eq!(
            offerable_prompt_suggestion("Update on pull request #7 (merged)", "hi", false),
            None
        );
    }

    #[test]
    fn rejects_echoing_attachment_only_prompt() {
        assert_eq!(
            offerable_prompt_suggestion(
                "Please review this screenshot",
                "Please review this screenshot",
                true
            ),
            None
        );
        assert_eq!(
            offerable_prompt_suggestion(
                "Please review this screenshot",
                "Please review this screenshot",
                false
            ),
            Some("Please review this screenshot".to_owned())
        );
    }
}
