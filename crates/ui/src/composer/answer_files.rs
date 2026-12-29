//! Files given with the answer to an agent's question.
//!
//! A question that takes files ([`UserInputQuestion::takes_files`]) has the
//! message box's own attachments while the editor answers it: the same
//! button, paste, drop and tiles, kept per question in its [`Wizard`]. The
//! chat's draft keeps the files it had.
//!
//! A question left half answered, or whose answer is on its way, is kept
//! whole ([`KeptQuestions`]): it comes back as it was when its chat does or
//! when the answer could not be sent. If it closes without that answer, its
//! files go to the chat's draft.
use super::cloud::AttachmentLimit;
use super::*;
use crate::submit::Route;
use crate::uploads;
use std::sync::{Arc, atomic::AtomicU64};
use zuse_protocol::answer_files::MAX_FILES;

/// A question's place: its request and page.
pub(super) type QuestionPage = (String, usize);

struct Kept {
    chat: String,
    wizard: Wizard,
}

/// Questions that are not in front but still hold something, by request.
#[derive(Default)]
pub(super) struct KeptQuestions(HashMap<String, Kept>);

impl KeptQuestions {
    pub(super) fn keep(&mut self, chat: &str, wizard: Wizard) {
        if wizard.holds_answers() {
            let chat = chat.to_owned();
            self.0
                .insert(wizard.request_id.clone(), Kept { chat, wizard });
        }
    }

    pub(super) fn drop_request(&mut self, request: &str) {
        self.0.remove(request);
    }

    pub(super) fn drop_chat(&mut self, chat: &str) {
        self.0.retain(|_, kept| kept.chat != chat);
    }

    /// The chat of a question that is not `answered`.
    pub(super) fn unsent_chat(&self, answered: &HashSet<String>) -> Option<&str> {
        let mut kept = self.0.iter();
        kept.find(|(request, _)| !answered.contains(*request))
            .map(|(_, kept)| kept.chat.as_str())
    }
}

impl Wizard {
    fn all_files(&self) -> impl Iterator<Item = &StagedAttachment> {
        self.files.iter().flatten()
    }

    pub(super) fn has_files(&self) -> bool {
        self.all_files().next().is_some()
    }

    /// Start over, without picks or text. Its files stay.
    pub(super) fn restart(&mut self) {
        let files = std::mem::take(&mut self.files);
        *self = Self::new(self.request_id.clone(), self.questions.clone());
        self.files = files;
    }

    /// The answers as the answered card shows them before their files are
    /// anywhere but here.
    pub(super) fn shown(&self, mut answers: Vec<UserInputAnswer>) -> Vec<UserInputAnswer> {
        for (answer, files) in answers.iter_mut().zip(&self.files) {
            answer.attachments = files.iter().map(local_ref).collect();
        }
        answers
    }
}

/// What names a file that is only here, ending in its name.
fn local_ref(file: &StagedAttachment) -> String {
    format!("{}/{}", file.id, file.name)
}

/// The files of an answer on their way to the chat's computer.
#[derive(Clone, Debug, Default)]
pub(crate) struct AnswerUpload {
    sent: Arc<AtomicU64>,
    total: u64,
}

impl AnswerUpload {
    /// Short of 100 until the answer itself is sent.
    pub(crate) fn percent(&self) -> u8 {
        let sent = self.sent.load(std::sync::atomic::Ordering::Relaxed);
        (sent.saturating_mul(100) / self.total.max(1)).min(99) as u8
    }
}

impl Composer {
    /// The question the editor answers now, when it takes files.
    fn question_with_files(&self, cx: &App) -> Option<&Wizard> {
        let wizard = match &self.wizard {
            Some(wizard) => wizard,
            None if self.intern_answering(cx) => self.intern_prompt.wizard.as_ref()?,
            None => return None,
        };
        wizard.current()?.takes_files.then_some(wizard)
    }

    pub(super) fn question_taking_files(&self, cx: &App) -> Option<QuestionPage> {
        let wizard = self.question_with_files(cx)?;
        Some((wizard.request_id.clone(), wizard.page))
    }

    /// The files that go with what the editor sends: the open question's, or
    /// the draft's.
    pub(super) fn attached(&self, cx: &App) -> &[StagedAttachment] {
        match self.question_with_files(cx) {
            Some(wizard) => wizard.files.get(wizard.page).map_or(&[], Vec::as_slice),
            None => self.staged(),
        }
    }

    /// Put `files` on `question`. Returns them when it has closed meanwhile.
    pub(super) fn attach_to_question(
        &mut self,
        (request, page): QuestionPage,
        files: Vec<StagedAttachment>,
        cx: &mut Context<Self>,
    ) -> Vec<StagedAttachment> {
        if self.answered_requests.contains(&request) {
            return files;
        }
        let limit = self.cloud_attachment_limit(cx).unwrap_or(AttachmentLimit {
            files: MAX_FILES,
            bytes: usize::MAX,
        });
        let kept = self.kept_questions.0.get_mut(&request);
        let open = [&mut self.wizard, &mut self.intern_prompt.wizard]
            .into_iter()
            .flatten()
            .chain(kept.map(|kept| &mut kept.wizard))
            .find(|wizard| wizard.request_id == request);
        let Some(wizard) = open else {
            return files;
        };
        let held: Vec<_> = wizard.all_files().cloned().collect();
        let (fitting, refused) = limit.fit(&held, files);
        if let Some(on_page) = wizard.files.get_mut(page) {
            on_page.extend(fitting);
        }
        if refused > 0 {
            let after: Vec<_> = wizard.all_files().cloned().collect();
            self.show_error(limit.note(&after), cx);
        }
        cx.notify();
        Vec::new()
    }

    /// Remove a file from the question in front. False when it has none
    /// such.
    pub(super) fn remove_answer_file(&mut self, id: &str) -> bool {
        let open = [&mut self.wizard, &mut self.intern_prompt.wizard];
        for files in open.into_iter().flatten().flat_map(|w| &mut w.files) {
            if let Some(at) = files.iter().position(|file| file.id == id) {
                files.remove(at);
                return true;
            }
        }
        false
    }

    /// `request` as the person left it, else fresh.
    pub(super) fn open_question(
        &mut self,
        request: String,
        questions: Vec<UserInputQuestion>,
    ) -> Wizard {
        match self.kept_questions.0.remove(&request) {
            Some(kept) => kept.wizard,
            None => Wizard::new(request, questions),
        }
    }

    /// The chat is leaving the editor with its question open.
    pub(super) fn keep_open_question(&mut self, cx: &App) {
        if let Some(mut wizard) = self.wizard.take() {
            wizard.set_typed(self.input.read(cx).text().to_owned());
            self.kept_questions.keep(&self.current_key, wizard);
        }
        self.close_intern_question();
    }

    /// An Intern's question leaves the card. What was typed stays the chat's
    /// draft, so its files do too.
    pub(super) fn close_intern_question(&mut self) {
        if let Some(wizard) = self.intern_prompt.wizard.take() {
            self.files_to_draft(wizard);
        }
    }

    /// `wizard` closed: files its answer did not take go to the chat's draft.
    pub(super) fn files_to_draft(&mut self, wizard: Wizard) {
        if wizard.has_files() && !self.answered_requests.contains(&wizard.request_id) {
            let files = wizard.files.into_iter().flatten().collect();
            self.drafts.stage(&self.current_key, files, None);
        }
    }

    /// Let go of the questions of the chat in front that have closed since
    /// they were kept.
    pub(super) fn settle_kept_questions(&mut self, cx: &App) {
        let transcript = &self.state.read(cx).transcript;
        if transcript.is_empty() || self.kept_questions.0.is_empty() {
            return;
        }
        let pending = pending_input_request(transcript).map(|(request, _)| request);
        let chat = &self.current_key;
        let kept = std::mem::take(&mut self.kept_questions.0);
        let (closed, open): (HashMap<_, _>, HashMap<_, _>) = kept
            .into_iter()
            .partition(|(request, kept)| kept.chat == *chat && pending.as_ref() != Some(request));
        self.kept_questions.0 = open;
        for kept in closed.into_values() {
            self.files_to_draft(kept.wizard);
        }
    }

    /// Put the files of `wizard`'s answers where the chat's computer reads
    /// them, on `route`. Resolves to `answers` naming them.
    pub(super) fn place_answer_files(
        &mut self,
        wizard: &Wizard,
        mut answers: Vec<UserInputAnswer>,
        route: &Route,
        cx: &App,
    ) -> impl Future<Output = Result<Vec<UserInputAnswer>, String>> + use<> {
        let files: Vec<_> = wizard.all_files().cloned().collect();
        let counts: Vec<_> = wizard.files.iter().map(Vec::len).collect();
        let upload = AnswerUpload {
            sent: Default::default(),
            total: files.iter().map(|file| file.bytes().len() as u64).sum(),
        };
        if let Some(morph) = self.answer_morph.as_mut().filter(|_| !files.is_empty()) {
            morph.upload = Some(upload.clone());
        }
        let executor = cx.background_executor().clone();
        let route = route.clone();
        let state = self.state.read(cx);
        let device = state.selected_chat_row().map(|chat| chat.device_id.clone());
        let computer = state.engine().cloned();
        async move {
            if files.is_empty() {
                return Ok(answers);
            }
            let placed = match &route {
                Route::Engine(engine) => {
                    let ids: Vec<_> = files
                        .iter()
                        .map(|_| uuid::Uuid::new_v4().to_string())
                        .collect();
                    let device = device.as_deref();
                    uploads::for_chat(&executor, engine, device, &files, &ids, upload.sent).await?
                }
                Route::Cloud(target) => {
                    let computer = computer.as_ref();
                    uploads::for_cloud(&executor, target, computer, &files, upload.sent).await?
                }
            };
            for (file, path) in files.iter().zip(&placed) {
                attachments::seed_staged(attachments::SENT_HERE, path, file);
            }
            let mut placed = placed.into_iter();
            for (answer, count) in answers.iter_mut().zip(counts) {
                answer.attachments = placed.by_ref().take(count).collect();
            }
            Ok(answers)
        }
    }

    /// Show pictures given with an answer from here until its computer
    /// serves them.
    pub(super) fn seed_answer_files(&self, wizard: &Wizard) {
        for file in wizard.all_files() {
            let thumbnail = self.document_thumbnails.get(&file.id);
            attachments::seed_staged_with_thumbnail(
                attachments::SENT_HERE,
                &local_ref(file),
                file,
                thumbnail.and_then(Option::as_ref),
            );
        }
    }
}

#[cfg(feature = "browser-fixture")]
impl Composer {
    /// An agent's question: open, with files on it, with an answer that could
    /// not be sent, or answered.
    pub(super) fn fixture_question(&mut self, kind: &str, cx: &mut Context<Self>) {
        let answered = kind == "question-answered";
        let words = "Like the first one, with the colours of the second.";
        let pictures = Self::fixture_pictures();
        let question: UserInputQuestion = serde_json::from_value(serde_json::json!({
            "id": "layout", "header": "Layout", "question": "What should the start page look like?",
            "options": ["Cards", "A list"], "multiline": true, "takesFiles": true
        }))
        .unwrap();
        for picture in &pictures {
            attachments::seed_staged(attachments::SENT_HERE, &local_ref(picture), picture);
        }
        let answer = UserInputAnswer {
            question_id: question.id.clone(),
            labels: vec![words.into()],
            attachments: pictures.iter().map(local_ref).collect(),
        };
        let part = MessagePart::Input {
            id: kind.into(),
            request_id: kind.into(),
            questions: vec![question],
            resolved: answered,
            answers: answered.then_some(answer).into_iter().collect(),
        };
        self.fixture_push_entry(vec![part], cx);
        if answered || kind == "question" {
            return;
        }
        // The card opens once the transcript is read.
        let failed = kind == "question-failed";
        let this = cx.entity();
        cx.defer(move |cx| {
            this.update(cx, |this, cx| {
                if let Some(question) = this.question_taking_files(cx) {
                    this.attach_to_question(question, pictures, cx);
                }
                this.input.update(cx, |input, cx| input.set_text(words, cx));
                if failed {
                    this.wizard_advance(cx);
                }
            })
        });
    }
}
