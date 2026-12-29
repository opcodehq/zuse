//! Files given with the answer to an agent's question.
//!
//! A question takes files when the agent lets a person answer it in their own
//! words ([`UserInputQuestion::takes_files`]). The answer names each file as
//! a message names its own: by its path on the chat's computer.
//!
//! The transcript keeps an answer as the person gave it. No agent takes a
//! file as part of an answer, so [`for_agent`] tells it where they are, in
//! the words a message uses.
use crate::message_attachments::with_attachments;
use crate::{UserInputAnswer, UserInputQuestion};

/// The most files one set of answers carries: what a message carries.
pub const MAX_FILES: usize = crate::cloud_assets::MAX_ASSETS;

/// `answers` with only the files their questions take: a fixed choice or an
/// approval keeps exactly the option that was picked.
pub fn accepted(
    questions: &[UserInputQuestion],
    mut answers: Vec<UserInputAnswer>,
) -> Vec<UserInputAnswer> {
    for answer in &mut answers {
        if asked(questions, answer).is_none_or(|question| !question.takes_files) {
            answer.attachments.clear();
        }
    }
    answers
}

/// `answers` as an agent reads them. Most agents read one label of a
/// question that takes one answer, so the files join it; where several can be
/// picked they are one more entry.
pub fn for_agent(
    questions: &[UserInputQuestion],
    answers: &[UserInputAnswer],
) -> Vec<UserInputAnswer> {
    let mut answers = answers.to_vec();
    for answer in &mut answers {
        if answer.attachments.is_empty() {
            continue;
        }
        let several = asked(questions, answer).is_some_and(|question| question.multi_select);
        if several {
            let files = with_attachments("", &answer.attachments);
            answer.labels.push(files);
        } else {
            let said = answer.labels.join("\n");
            answer.labels = vec![with_attachments(&said, &answer.attachments)];
        }
    }
    answers
}

/// Every file `answers` name, in order.
pub fn files(answers: &[UserInputAnswer]) -> Vec<String> {
    let files = answers.iter().flat_map(|answer| &answer.attachments);
    files.cloned().collect()
}

fn asked<'a>(
    questions: &'a [UserInputQuestion],
    answer: &UserInputAnswer,
) -> Option<&'a UserInputQuestion> {
    questions.iter().find(|q| q.id == answer.question_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn question(id: &str, multi: bool, takes_files: bool) -> UserInputQuestion {
        serde_json::from_value(
            json!({"id":id,"header":"Question","question":"Which layout?",
            "options":["Grid","List"],"multiSelect":multi,"takesFiles":takes_files}),
        )
        .unwrap()
    }
    fn answer(id: &str, labels: &[&str], files: &[&str]) -> UserInputAnswer {
        serde_json::from_value(json!({"questionId":id,"labels":labels,"attachments":files}))
            .unwrap()
    }

    #[test]
    fn one_answer_carries_its_words_and_its_files_in_one_label() {
        let questions = [question("q", false, true)];
        let said = for_agent(
            &questions,
            &[answer(
                "q",
                &["Like this one"],
                &["/up/1a2b3c4d-Image_1.png"],
            )],
        );
        assert_eq!(
            said[0].labels,
            [
                "Like this one\n\nAttached images (local files — open them to view):\n- /up/1a2b3c4d-Image_1.png"
            ]
        );
        let alone = for_agent(&questions, &[answer("q", &[], &["/up/1a2b3c4d-notes.pdf"])]);
        assert_eq!(alone[0].labels.len(), 1);
        assert!(alone[0].labels[0].starts_with("See the attached file(s)."));
        assert!(alone[0].labels[0].ends_with("- /up/1a2b3c4d-notes.pdf"));
    }

    #[test]
    fn files_are_one_more_entry_beside_ticked_options() {
        let said = for_agent(
            &[question("q", true, true)],
            &[answer("q", &["Grid", "List"], &["/up/a.png"])],
        );
        assert_eq!(said[0].labels[..2], ["Grid", "List"]);
        assert!(said[0].labels[2].ends_with("- /up/a.png"));
    }

    #[test]
    fn a_fixed_choice_keeps_only_its_option() {
        let questions = [
            question("fixed", false, false),
            question("free", false, true),
        ];
        let kept = accepted(
            &questions,
            vec![
                answer("fixed", &["Grid"], &["/up/a.png"]),
                answer("free", &["Grid"], &["/up/b.png"]),
                answer("unknown", &["Grid"], &["/up/c.png"]),
            ],
        );
        assert_eq!(files(&kept), ["/up/b.png"]);
        assert_eq!(for_agent(&questions, &kept)[0].labels, ["Grid"]);
    }

    /// Either side may be older.
    #[test]
    fn the_new_fields_are_optional_on_the_wire() {
        let old: UserInputAnswer =
            serde_json::from_value(json!({"questionId":"q","labels":["Grid"]})).unwrap();
        assert!(old.attachments.is_empty());
        assert_eq!(
            serde_json::to_value(&old).unwrap(),
            json!({"questionId":"q","labels":["Grid"]})
        );
        let mut asked = serde_json::to_value(question("q", false, false)).unwrap();
        assert!(asked.get("takesFiles").is_none());
        asked.as_object_mut().unwrap().remove("multiline");
        let asked: UserInputQuestion = serde_json::from_value(asked).unwrap();
        assert!(!asked.takes_files);
    }
}
