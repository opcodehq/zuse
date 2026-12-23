//! Full-text search over chat messages (`SearchMessages`).
//!
//! The device that hosts the chats keeps the index and decides what matches,
//! how hits rank and what each one shows; clients render the answer.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Shortest query worth sending, in characters. One or two Latin letters
/// match nearly everything; two characters are already a word in Chinese,
/// Japanese or Korean.
pub fn long_enough(query: &str) -> bool {
    let start: Vec<char> = query
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(3)
        .collect();
    start.len() == 3 || (start.len() == 2 && start.iter().all(|c| !c.is_ascii()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMessagesRequest {
    /// Every word must appear in the message; `"quoted words"` must appear
    /// together and in order. The last word also matches as a prefix.
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageAuthor {
    User,
    Agent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageHit {
    pub chat_id: String,
    /// The transcript entry, as `WatchDocMessages` names it.
    pub message_id: String,
    /// The entry's text part that matched.
    pub part_id: String,
    pub author: MessageAuthor,
    pub at: DateTime<Utc>,
    pub archived: bool,
    /// One line of the message around the match.
    pub snippet: String,
    /// `[start, end)` byte ranges of the matches within `snippet`.
    pub ranges: Vec<(u32, u32)>,
    /// Text to look for in the opened chat: it appears in the message exactly
    /// like this, apart from letter case.
    pub find: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMessagesResult {
    /// Best match first.
    pub hits: Vec<MessageHit>,
    /// Older chats are still being added; more hits may follow.
    pub indexing: bool,
}

#[cfg(test)]
mod tests {
    use super::long_enough;

    #[test]
    fn short_latin_queries_wait_but_two_character_words_do_not() {
        assert!(!long_enough(""));
        assert!(!long_enough("\"ab"));
        assert!(!long_enough("é1"));
        assert!(long_enough("api"));
        assert!(long_enough("検索"));
    }
}
