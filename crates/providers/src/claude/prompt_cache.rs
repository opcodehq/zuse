//! How long Claude still has the conversation in its prompt cache. Each
//! answer says what it wrote to the cache and for how long: an hour with a
//! subscription, five minutes with an API key, unless the person set the CLI
//! up otherwise. So the kind of account is never guessed.
use serde_json::Value;

const HOUR_MS: i64 = 3_600_000;
const FIVE_MINUTES_MS: i64 = 300_000;

#[derive(Default)]
pub(super) struct PromptCache {
    /// When the request being answered went out. That, not the end of a long
    /// answer, is when the cache was last used.
    asked_at: Option<i64>,
    keeps_ms: Option<i64>,
    expires_at: Option<i64>,
}

impl PromptCache {
    pub fn request_started(&mut self, now: i64) {
        self.asked_at = Some(now);
    }

    /// Read an answer's `usage`. An answer served from the cache alone wrote
    /// nothing and names no time, but keeps what is there for as long again.
    pub fn answered(&mut self, usage: &Value, now: i64) {
        let wrote = |key: &str| {
            usage
                .get("cache_creation")
                .and_then(|written| written.get(key))
                .and_then(Value::as_u64)
                .is_some_and(|tokens| tokens > 0)
        };
        if wrote("ephemeral_5m_input_tokens") {
            self.keeps_ms = Some(FIVE_MINUTES_MS);
        } else if wrote("ephemeral_1h_input_tokens") {
            self.keeps_ms = Some(HOUR_MS);
        }
        self.expires_at = self
            .keeps_ms
            .map(|keeps| self.asked_at.unwrap_or(now) + keeps);
    }

    /// In Unix milliseconds. `None` until Claude said how long.
    pub fn expires_at(&self) -> Option<i64> {
        self.expires_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wrote(hour: u64, five_minutes: u64) -> Value {
        json!({"cache_creation": {
            "ephemeral_1h_input_tokens": hour,
            "ephemeral_5m_input_tokens": five_minutes,
        }})
    }

    #[test]
    fn the_answer_says_how_long_the_conversation_is_kept() {
        for (usage, expires) in [
            (wrote(900, 0), Some(HOUR_MS)),
            (wrote(0, 900), Some(FIVE_MINUTES_MS)),
            // Part of it goes first, so all of it is read again then.
            (wrote(900, 900), Some(FIVE_MINUTES_MS)),
            (wrote(0, 0), None),
            (json!({"cache_creation_input_tokens": 900}), None),
        ] {
            let mut cache = PromptCache::default();
            cache.answered(&usage, 0);
            assert_eq!(cache.expires_at(), expires, "{usage}");
        }
    }

    #[test]
    fn it_counts_from_the_last_request_and_each_use_starts_it_again() {
        let mut cache = PromptCache::default();
        cache.request_started(1_000);
        cache.answered(&wrote(900, 0), 90_000);
        assert_eq!(cache.expires_at(), Some(1_000 + HOUR_MS));
        cache.request_started(200_000);
        cache.answered(&json!({"cache_read_input_tokens": 900}), 210_000);
        assert_eq!(cache.expires_at(), Some(200_000 + HOUR_MS));
    }
}
