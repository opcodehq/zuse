//! Selection state shared by question controls; only presented question IDs are sent.
use crate::{UserInputAnswer, UserInputQuestion};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct InputAnswers(BTreeMap<String, Vec<String>>);
impl InputAnswers {
    pub fn selected(&self, id: &str) -> &[String] {
        self.0.get(id).map(Vec::as_slice).unwrap_or(&[])
    }
    pub fn choose(&mut self, question: &UserInputQuestion, label: &str) {
        if !question.options.iter().any(|option| option == label) {
            return;
        }
        let selected = self.0.entry(question.id.clone()).or_default();
        if !question.multi_select {
            *selected = vec![label.into()];
        } else if let Some(index) = selected.iter().position(|value| value == label) {
            selected.remove(index);
        } else {
            selected.push(label.into());
        }
    }
    /// What was typed: in place of a single choice, or as one more entry
    /// after the ticked options of a choose-all question.
    pub fn set_text(&mut self, question: &UserInputQuestion, text: &str) {
        let text = text.trim();
        let selected = self.0.entry(question.id.clone()).or_default();
        selected.retain(|label| question.multi_select && question.options.contains(label));
        if !text.is_empty() && !selected.iter().any(|label| label == text) {
            selected.push(text.into());
        }
    }
    pub fn complete(&self, questions: &[UserInputQuestion]) -> Option<Vec<UserInputAnswer>> {
        let mut ids = BTreeSet::new();
        if questions.is_empty() {
            return None;
        }
        questions
            .iter()
            .map(|question| {
                let labels = self.selected(&question.id);
                if labels.is_empty() || !ids.insert(&question.id) {
                    return None;
                }
                Some(UserInputAnswer {
                    question_id: question.id.clone(),
                    labels: labels.to_vec(),
                    attachments: Vec::new(),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(multi_select: bool) -> UserInputQuestion {
        UserInputQuestion {
            approval_prompt: None,
            approval: None,
            id: "readers".into(),
            header: "Choice".into(),
            question: "Which readers move?".into(),
            options: vec!["CSV".into(), "JSON".into()],
            multi_select,
            prefill: None,
            multiline: true,
            takes_files: false,
        }
    }

    #[test]
    fn typed_text_joins_the_ticked_options_of_a_choose_all_question() {
        let question = question(true);
        let mut answers = InputAnswers::default();
        answers.choose(&question, "JSON");
        answers.set_text(&question, "XML");
        assert_eq!(answers.selected("readers"), ["JSON", "XML"]);
        // Typing again replaces what was typed, never what was ticked.
        answers.choose(&question, "CSV");
        answers.set_text(&question, "YAML");
        assert_eq!(answers.selected("readers"), ["JSON", "CSV", "YAML"]);
        answers.set_text(&question, "CSV");
        assert_eq!(answers.selected("readers"), ["JSON", "CSV"]);
        answers.set_text(&question, " ");
        assert_eq!(answers.selected("readers"), ["JSON", "CSV"]);
    }

    #[test]
    fn typed_text_takes_the_place_of_a_single_choice() {
        let question = question(false);
        let mut answers = InputAnswers::default();
        answers.choose(&question, "JSON");
        answers.set_text(&question, "XML");
        assert_eq!(answers.selected("readers"), ["XML"]);
        answers.set_text(&question, " ");
        assert!(answers.selected("readers").is_empty());
        assert!(answers.complete(&[question]).is_none());
    }
}
