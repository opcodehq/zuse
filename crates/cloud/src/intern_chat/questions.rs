//! Questions an agent asks mid-turn, asked again in the Slack thread, and the
//! thread reply turned back into answers. Pure: no database or Slack calls.
use zuse_model::{MessagePart, MessageRole, TranscriptFrame};
use zuse_protocol::{UserInputAnswer, UserInputQuestion};

/// An input request the agent is still waiting on.
pub(crate) struct Pending {
    pub request_id: String,
    pub questions: Vec<UserInputQuestion>,
    /// The user message whose turn asked it.
    pub turn: Option<String>,
}
impl Pending {
    /// A question to a person, not a permission or a secret it asks for.
    pub(crate) fn only_asks(&self) -> bool {
        self.questions.iter().all(|question| {
            question.approval.is_none()
                && question.approval_prompt.is_none()
                && !question.id.starts_with("private-secret:")
        })
    }
}

/// The command that closes a question without an answer.
pub(crate) fn dismissal(session: &str, request: &str) -> String {
    format!("question-dismissed:{session}:{request}")
}

/// The newest input request after the entry `after` (anywhere in the loaded
/// transcript when `None`), if the agent is still waiting on it. A request
/// followed by a resolved one, or a missing `after` entry, is not pending.
pub(crate) fn pending(head: &zuse_cloud_projection::Head, after: Option<&str>) -> Option<Pending> {
    let TranscriptFrame::Reset { reset } = &head.transcript.frame else {
        return None;
    };
    let start = match after {
        Some(id) => reset.iter().position(|entry| entry.id == id)? + 1,
        None => 0,
    };
    let entries = &reset[start..];
    let (index, request_id, questions) = entries
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, entry)| {
            entry.parts.iter().rev().find_map(|part| match part {
                MessagePart::Input {
                    request_id,
                    questions,
                    resolved,
                    ..
                } => Some((index, request_id, questions, *resolved)),
                _ => None,
            })
        })
        .filter(|(_, _, questions, resolved)| !resolved && !questions.is_empty())
        .map(|(index, request_id, questions, _)| (index, request_id, questions))?;
    let turn = reset[..start + index]
        .iter()
        .rev()
        .find(|entry| entry.role == MessageRole::User)
        .map(|entry| entry.id.clone());
    Some(Pending {
        request_id: request_id.clone(),
        questions: questions.clone(),
        turn,
    })
}

/// The questions as one plain-text Slack message. Callers escape it.
pub(crate) fn prompt(questions: &[UserInputQuestion]) -> String {
    let many = questions.len() > 1;
    let mut text = String::new();
    for (index, question) in questions.iter().enumerate() {
        if index > 0 {
            text.push_str("\n\n");
        }
        let lead = if question.approval.is_some() || question.approval_prompt.is_some() {
            "Permission needed"
        } else {
            "Question"
        };
        if many {
            text.push_str(&format!("{lead} {}: ", index + 1));
        } else {
            text.push_str(&format!("{lead}: "));
        }
        text.push_str(question.question.trim());
        for (number, option) in question.options.iter().enumerate() {
            text.push_str(&format!("\n  {}. {option}", number + 1));
        }
    }
    text.push_str(if many {
        "\n\nReply in this thread with one line per question: an option number or your own answer."
    } else if questions.iter().any(|q| !q.options.is_empty()) {
        "\n\nReply in this thread with an option number or your own answer."
    } else {
        "\n\nReply in this thread to answer."
    });
    text
}

/// Answers from a thread reply. With several questions, one reply line per
/// question; otherwise the whole reply answers each. A reply naming an option
/// (by number or label) picks it; anything else is the answer's own text.
pub(crate) fn answers(questions: &[UserInputQuestion], reply: &str) -> Vec<UserInputAnswer> {
    let reply = reply.trim();
    let lines = reply
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    questions
        .iter()
        .enumerate()
        .map(|(index, question)| UserInputAnswer {
            question_id: question.id.clone(),
            labels: labels(
                question,
                if questions.len() > 1 && lines.len() == questions.len() {
                    lines[index]
                } else {
                    reply
                },
            ),
            attachments: Vec::new(),
        })
        .collect()
}

/// `answers` with `note` after the last one given in the person's own words.
/// A picked option stays exactly that option, and an approval what was said.
pub(crate) fn noted(
    questions: &[UserInputQuestion],
    mut answers: Vec<UserInputAnswer>,
    note: &str,
) -> Vec<UserInputAnswer> {
    let own_words = questions
        .iter()
        .zip(&mut answers)
        .rev()
        .find_map(|(question, answer)| match answer.labels.as_mut_slice() {
            [said] if question.approval.is_none() && !question.options.contains(said) => Some(said),
            _ => None,
        });
    if let Some(said) = own_words {
        said.push_str(note);
    }
    answers
}

fn labels(question: &UserInputQuestion, reply: &str) -> Vec<String> {
    let pick = |token: &str| -> Option<String> {
        let token = token.trim().trim_end_matches(['.', ')']).trim();
        if let Some(approval) = &question.approval {
            match token.to_ascii_lowercase().as_str() {
                "y" | "yes" | "ok" | "allow" | "approve" | "approved" => {
                    return Some(approval.allow_label.clone());
                }
                "n" | "no" | "deny" | "reject" | "decline" => {
                    return Some(approval.deny_label.clone());
                }
                _ => {}
            }
        }
        token
            .parse::<usize>()
            .ok()
            .and_then(|number| number.checked_sub(1))
            .and_then(|index| question.options.get(index).cloned())
            .or_else(|| {
                question
                    .options
                    .iter()
                    .find(|option| option.eq_ignore_ascii_case(token))
                    .cloned()
            })
    };
    if question.multi_select {
        let picked = reply.split(',').map(pick).collect::<Option<Vec<_>>>();
        if let Some(picked) = picked.filter(|picked| !picked.is_empty()) {
            return picked;
        }
    } else if let Some(picked) = pick(reply) {
        return vec![picked];
    }
    vec![reply.to_owned()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(id: &str, options: &[&str], multi_select: bool) -> UserInputQuestion {
        UserInputQuestion {
            approval_prompt: None,
            approval: None,
            id: id.into(),
            header: String::new(),
            question: format!("Pick for {id}?"),
            options: options.iter().map(|o| (*o).to_owned()).collect(),
            multi_select,
            prefill: None,
            multiline: false,
            takes_files: false,
        }
    }

    #[test]
    fn replies_pick_options_by_number_or_label_and_keep_free_text() {
        let q = [question("q", &["Postgres", "SQLite"], false)];
        assert_eq!(answers(&q, "2")[0].labels, ["SQLite"]);
        assert_eq!(answers(&q, " postgres ")[0].labels, ["Postgres"]);
        assert_eq!(answers(&q, "1.")[0].labels, ["Postgres"]);
        assert_eq!(answers(&q, "Use MySQL")[0].labels, ["Use MySQL"]);
        let multi = [question("m", &["a", "b", "c"], true)];
        assert_eq!(answers(&multi, "1, c")[0].labels, ["a", "c"]);
    }

    /// SLACK-29: files sent with an answer are named in it, and never change
    /// which option it picks.
    #[test]
    fn a_note_joins_an_answer_in_own_words_and_never_a_picked_option() {
        let note = " [attached: shot.png]";
        let q = [question("q", &["Postgres", "SQLite"], false)];
        let read = |q: &[UserInputQuestion], reply: &str| -> Vec<Vec<String>> {
            let answers = noted(q, answers(q, reply), note);
            answers.into_iter().map(|answer| answer.labels).collect()
        };
        assert_eq!(read(&q, "2"), [["SQLite"]]);
        assert_eq!(read(&q, "Use MySQL"), [["Use MySQL [attached: shot.png]"]]);
        let two = [
            question("one", &["x", "y"], false),
            question("two", &[], false),
        ];
        assert_eq!(
            read(&two, "2\nship it friday"),
            [["y"], ["ship it friday [attached: shot.png]"]]
        );
    }

    #[test]
    fn several_questions_take_one_line_each() {
        let q = [
            question("one", &["x", "y"], false),
            question("two", &[], false),
        ];
        let got = answers(&q, "2\nship it friday");
        assert_eq!(got[0].labels, ["y"]);
        assert_eq!(got[1].labels, ["ship it friday"]);
        assert!(prompt(&q).contains("Question 2: Pick for two?"));
    }

    fn head(entries: serde_json::Value) -> zuse_cloud_projection::Head {
        serde_json::from_value(serde_json::json!({"schemaVersion":1,"payloadFormat":"f","workspaceId":"w","sessionId":"s","runtimeGeneration":1,"cursor":{"epoch":"e","version":1},"chat":{"id":"s","deviceId":"runtime","archived":false,"createdAt":"2026-10-29T00:00:00Z"},"conversations":[],"transcript":{"reset":entries},"queue":[],"queuePaused":false,"olderMessageSequence":null})).unwrap()
    }
    fn input(request: &str, resolved: bool) -> serde_json::Value {
        serde_json::json!({"kind":"input","id":format!("in-{request}"),"requestId":request,"resolved":resolved,"questions":[{"id":"q","header":"","question":"Which?","options":[]}]})
    }
    fn entry(id: &str, role: &str, parts: serde_json::Value) -> serde_json::Value {
        serde_json::json!({"id":id,"role":role,"parts":parts,"createdAt":1,"deviceId":"runtime"})
    }

    #[test]
    fn only_the_newest_unanswered_question_is_pending_with_the_turn_that_asked_it() {
        let open = head(serde_json::json!([
            entry("a", "user", serde_json::json!([])),
            entry(
                "a-reply",
                "assistant",
                serde_json::json!([input("old", true)])
            ),
            entry("b", "user", serde_json::json!([])),
            entry(
                "b-reply",
                "assistant",
                serde_json::json!([input("new", false)])
            ),
        ]));
        let found = pending(&open, None).unwrap();
        assert_eq!(
            (found.request_id.as_str(), found.turn.as_deref()),
            ("new", Some("b"))
        );
        assert_eq!(pending(&open, Some("b")).unwrap().request_id, "new");
        assert!(pending(&open, Some("missing")).is_none());
        let answered = head(serde_json::json!([
            entry("b", "user", serde_json::json!([])),
            entry(
                "b-reply",
                "assistant",
                serde_json::json!([input("new", true)])
            ),
        ]));
        assert!(pending(&answered, None).is_none());
    }

    #[test]
    fn approvals_understand_yes_and_no() {
        let mut q = question("p", &["Allow once", "Deny"], false);
        q.approval = Some(zuse_protocol::permission::ToolApproval::new(
            "Bash",
            serde_json::json!({}),
            "Allow once",
            "Deny",
        ));
        let q = [q];
        assert_eq!(answers(&q, "yes")[0].labels, ["Allow once"]);
        assert_eq!(answers(&q, "No")[0].labels, ["Deny"]);
        assert!(prompt(&q).starts_with("Permission needed: "));
    }
}
