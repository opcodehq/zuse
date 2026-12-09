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
    pub fn set_text(&mut self, id: &str, text: &str) {
        let text = text.trim();
        self.0.insert(
            id.into(),
            if text.is_empty() {
                vec![]
            } else {
                vec![text.into()]
            },
        );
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
                })
            })
            .collect()
    }
}
