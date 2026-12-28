//! A copy of a thread that ends before one of its prompts, made by Codex
//! itself (`thread/fork` with `lastTurnId`).

use serde_json::{Value, json};

use super::CodexHarness;
use crate::{HarnessError, SessionCut};

impl CodexHarness {
    pub(super) async fn fork_thread_before(
        &self,
        cut: &SessionCut,
    ) -> Result<Option<String>, HarnessError> {
        let cwd = std::path::Path::new(&cut.cwd);
        self.ask("copying the conversation", Some(cwd), async |client| {
            let mut turns = Vec::new();
            let mut cursor = Value::Null;
            loop {
                let page = client
                    .request(
                        "thread/turns/list",
                        json!({
                            "threadId": cut.session_id,
                            "sortDirection": "asc",
                            "itemsView": "full",
                            "limit": 50,
                            "cursor": cursor,
                        }),
                    )
                    .await?;
                turns.extend(page["data"].as_array().cloned().unwrap_or_default());
                cursor = page["nextCursor"].clone();
                if !cursor.is_string() {
                    break;
                }
            }
            let Some(last) = last_turn_before(&turns, cut) else {
                return Ok(None);
            };
            let forked = client
                .request(
                    "thread/fork",
                    json!({
                        "threadId": cut.session_id,
                        "lastTurnId": last,
                        "cwd": cut.cwd,
                        "excludeTurns": true,
                    }),
                )
                .await?;
            Ok(forked["thread"]["id"].as_str().map(str::to_owned))
        })
        .await
    }
}

/// The turn to keep last. `None` for the first turn, and for a message that
/// joined a turn already under way: a thread can only end between turns.
fn last_turn_before(turns: &[Value], cut: &SessionCut) -> Option<String> {
    let mut prompts = Vec::new();
    for (turn, value) in turns.iter().enumerate() {
        let messages = value["items"]
            .as_array()?
            .iter()
            .filter(|item| item["type"] == "userMessage");
        for (nth, message) in messages.enumerate() {
            let text: Vec<&str> = message["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|input| input["text"].as_str())
                .collect();
            prompts.push((turn, nth == 0, text.join("\n")));
        }
    }
    let at = cut.position(prompts.iter().map(|(_, _, text)| text.as_str()))?;
    let (turn, starts_turn, _) = prompts[at];
    (starts_turn && turn > 0)
        .then(|| turns[turn - 1]["id"].as_str().map(str::to_owned))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(id: &str, messages: &[&str]) -> Value {
        let mut items: Vec<Value> = messages
            .iter()
            .map(|text| json!({"type": "userMessage", "content": [{"type": "text", "text": text}]}))
            .collect();
        items.push(json!({"type": "agentMessage", "text": "done"}));
        json!({"id": id, "items": items})
    }

    fn cut(prompt: &str, alike: usize, alike_after: usize) -> SessionCut {
        SessionCut {
            session_id: "thread".into(),
            cwd: "/work".into(),
            prompt: prompt.into(),
            alike,
            alike_after,
        }
    }

    #[test]
    fn a_thread_ends_with_the_turn_before_the_prompt() {
        let turns = [
            turn("t1", &["first"]),
            turn("t2", &["again", "and faster"]),
            turn("t3", &["context\n\nagain"]),
        ];
        let last = |prompt, alike, after| last_turn_before(&turns, &cut(prompt, alike, after));
        assert_eq!(last("again", 2, 0).as_deref(), Some("t2"));
        assert_eq!(last("again", 2, 1).as_deref(), Some("t1"));
        assert_eq!(last("first", 1, 0), None, "nothing comes before it");
        assert_eq!(last("and faster", 1, 0), None, "it joined a running turn");
        assert_eq!(last("again", 3, 0), None, "the counts disagree");
    }
}
