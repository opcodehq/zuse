//! The end of a finished turn: what it ran, how that ended, and the
//! screenshots it took. The engine derives all of it; this asks for it once
//! per turn and draws it with the transcript's own tool rows.

use super::*;
use zuse_protocol::turn_evidence::{
    EvidenceImage, EvidenceKind, EvidenceOutcome, EvidenceRun, EvidenceStatus,
    MAX_EVIDENCE_ENTRIES, TestCounts, TurnEvidence,
};

/// Turns drawn in the same moment are asked for together.
const BATCH_DELAY: Duration = Duration::from_millis(16);
/// An older engine, or one that went away, gives no answer; painting asks
/// again only after this long.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// What the block's one line says, worded at paint.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EvidenceLine {
    outcome: EvidenceOutcome,
    tests: Option<TestCounts>,
    commands: usize,
    failed_commands: usize,
    edited_after_tests: bool,
}

impl EvidenceLine {
    fn of(evidence: &TurnEvidence) -> Self {
        let commands = || {
            evidence
                .runs
                .iter()
                .filter(|run| run.kind == EvidenceKind::Command)
        };
        Self {
            outcome: evidence.outcome,
            tests: evidence.tests,
            commands: commands().count(),
            failed_commands: commands()
                .filter(|run| run.status == EvidenceStatus::Failed)
                .count(),
            edited_after_tests: evidence.edited_after_tests,
        }
    }

    /// A tested turn's verdict: its icon, and whether it is a failure.
    pub(super) fn mark(&self) -> Option<(&'static str, bool)> {
        match self.outcome {
            EvidenceOutcome::TestsPassed => Some((crate::icons::CHECK_CIRCLE, false)),
            EvidenceOutcome::TestsFailed => Some((crate::icons::CLOSE_CIRCLE, true)),
            _ => None,
        }
    }

    /// Empty when only the images are worth showing.
    pub(super) fn text(&self, l10n: &zuse_i18n::Localizer) -> String {
        use msg::chat;
        let ran = |said: &mut Vec<String>| {
            if self.commands > 0 {
                said.push(chat::evidence_ran_commands(l10n, self.commands));
            }
        };
        let mut said = Vec::new();
        match self.outcome {
            EvidenceOutcome::TestsPassed => {
                said.push(match self.tests.filter(|tests| tests.passed > 0) {
                    Some(tests) => chat::evidence_tests_passed(l10n, tests.passed as usize),
                    None => chat::evidence_all_passed(l10n),
                });
            }
            EvidenceOutcome::TestsFailed => {
                said.push(match self.tests.filter(|tests| tests.failed > 0) {
                    Some(tests) => chat::evidence_tests_failed(
                        l10n,
                        tests.failed as usize,
                        (tests.failed + tests.passed) as usize,
                    ),
                    None => chat::evidence_some_failed(l10n),
                });
            }
            EvidenceOutcome::TestsUnfinished => said.push(chat::evidence_tests_unfinished(l10n)),
            EvidenceOutcome::NothingRan => return chat::evidence_nothing_ran(l10n),
            EvidenceOutcome::NoTests if self.commands == 0 => {
                said.push(chat::evidence_no_tests_ran(l10n));
            }
            EvidenceOutcome::NoTests
            | EvidenceOutcome::CommandsOnly
            | EvidenceOutcome::ImagesOnly
            | EvidenceOutcome::Unknown => ran(&mut said),
        }
        if self.failed_commands > 0 {
            said.push(if self.commands == 1 {
                chat::evidence_command_failed(l10n)
            } else {
                chat::evidence_commands_failed(l10n, self.failed_commands, self.commands)
            });
        }
        if self.outcome == EvidenceOutcome::NoTests && self.commands > 0 {
            said.push(chat::evidence_no_tests(l10n));
        }
        if self.edited_after_tests {
            said.push(chat::evidence_edited_after(l10n));
        }
        said.join(&chat::tool_group_status_separator(l10n))
    }
}

/// How one command ended, for the end of its row.
pub(super) fn run_note(run: &EvidenceRun, l10n: &zuse_i18n::Localizer) -> String {
    use msg::chat;
    let mut said = Vec::new();
    match (run.tests, run.status) {
        (Some(tests), _) => {
            if tests.failed > 0 {
                said.push(chat::tool_group_failed(l10n, tests.failed as usize));
            }
            if tests.passed > 0 {
                said.push(chat::evidence_passed(l10n, tests.passed as usize));
            }
            if tests.skipped > 0 {
                said.push(chat::evidence_skipped(l10n, tests.skipped as usize));
            }
        }
        (None, EvidenceStatus::Failed) => said.push(match run.exit_code {
            Some(code) if code != 0 => chat::evidence_exit_code(l10n, code.to_string()),
            _ => chat::evidence_run_failed(l10n),
        }),
        (None, EvidenceStatus::Background) => said.push(chat::evidence_still_running(l10n)),
        (None, EvidenceStatus::Unfinished) => said.push(chat::evidence_unfinished(l10n)),
        (None, EvidenceStatus::Passed) => said.push(if run.kind == EvidenceKind::Tests {
            chat::evidence_run_passed(l10n)
        } else {
            chat::evidence_done(l10n)
        }),
    }
    if run.attempts > 1 {
        said.push(chat::evidence_ran_times(l10n, run.attempts as usize));
    }
    said.join(&chat::tool_group_status_separator(l10n))
}

/// The run as the tool call it came from, so it opens to its output the way
/// that call does.
fn tool_item(run: &EvidenceRun) -> ToolItem {
    let call = ToolCall::Exec {
        command: run.command.clone(),
    };
    ToolItem {
        part_id: run.id.clone(),
        computer_request: None,
        computer_name: None,
        is_error: run.status == EvidenceStatus::Failed,
        resolved: true,
        detail: tool_detail(run.output.as_deref(), None, None).map(Arc::new),
        invocation: call_block(&call).map(Arc::new),
        call,
        output_ref: run.output_ref.clone().map(SharedString::from),
        output_bytes: run.output_bytes,
        diff_ref: None,
        subagent_ref: None,
        subagent_status: None,
        subagent_tail: None,
        kind: ToolItemKind::Call,
        images: Arc::from([]),
        ended: Some(Arc::new(run.clone())),
    }
}

struct Shown {
    summary: ToolGroupSummary,
    tools: Arc<Vec<ToolItem>>,
    lookups: usize,
    images: Vec<EvidenceImage>,
}

impl Shown {
    fn new(evidence: TurnEvidence) -> Self {
        Self {
            summary: ToolGroupSummary::Evidence(EvidenceLine::of(&evidence)),
            tools: Arc::new(evidence.runs.iter().map(tool_item).collect()),
            lookups: evidence.lookups as usize,
            images: evidence.images,
        }
    }
}

/// Evidence by chat and turn. A finished turn never changes, so an answer is
/// kept; `None` is the answer for a turn with nothing to show.
#[derive(Default)]
pub(super) struct EvidenceStore {
    found: HashMap<(String, SharedString), Option<Arc<Shown>>>,
    asked: HashMap<(String, SharedString), Instant>,
    waiting: HashMap<String, Vec<SharedString>>,
}

impl Transcript {
    fn evidence(&mut self, entry: &SharedString, cx: &mut Context<Self>) -> Option<Arc<Shown>> {
        // A subagent's tab and an Intern's conversation have no turns of
        // their own to back up.
        if self.doc_override.is_some() || self.coordinator_face(cx).is_some() {
            return None;
        }
        let key = (self.chat_id.clone()?, entry.clone());
        if let Some(found) = self.turn_evidence.found.get(&key) {
            return found.clone();
        }
        let store = &self.turn_evidence;
        let due = store
            .asked
            .get(&key)
            .is_none_or(|at| at.elapsed() > RETRY_AFTER);
        if due && self.state.read(cx).engine().is_some() {
            if self.turn_evidence.waiting.is_empty() {
                Self::ask_for_evidence(cx);
            }
            let store = &mut self.turn_evidence;
            store.asked.insert(key.clone(), Instant::now());
            store.waiting.entry(key.0).or_default().push(key.1);
        }
        None
    }

    fn ask_for_evidence(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BATCH_DELAY).await;
            let Ok((waiting, engine)) = this.update(cx, |this, cx| {
                let waiting = std::mem::take(&mut this.turn_evidence.waiting);
                let state = this.state.read(cx);
                let waiting: Vec<_> = waiting
                    .into_iter()
                    .map(|(chat_id, entries)| {
                        let owner = state.chats.iter().find(|chat| chat.id == chat_id);
                        let device = owner.map(|chat| chat.device_id.clone());
                        (chat_id, device, entries)
                    })
                    .collect();
                (waiting, state.engine().cloned())
            }) else {
                return;
            };
            let Some(engine) = engine else { return };
            for (chat_id, device, entries) in waiting {
                for batch in entries.chunks(MAX_EVIDENCE_ENTRIES) {
                    let ids: Vec<&str> = batch.iter().map(SharedString::as_ref).collect();
                    let reply = crate::attachments::call_with_timeout(
                        &engine,
                        cx.background_executor(),
                        zuse_rpc::methods::GET_TURN_EVIDENCE,
                        serde_json::json!({
                            "chatId": chat_id,
                            "entryIds": ids,
                            "targetDeviceId": device,
                        }),
                        Duration::from_secs(20),
                    )
                    .await;
                    let Some(answer) = reply
                        .ok()
                        .and_then(|value| serde_json::from_value::<Vec<TurnEvidence>>(value).ok())
                    else {
                        continue;
                    };
                    let mut answer: HashMap<String, TurnEvidence> = answer
                        .into_iter()
                        .map(|evidence| (evidence.entry_id.clone(), evidence))
                        .collect();
                    let updated = this.update(cx, |this, cx| {
                        for entry in batch {
                            let shown = answer.remove(entry.as_ref()).map(Shown::new).map(Arc::new);
                            this.turn_evidence
                                .found
                                .insert((chat_id.clone(), entry.clone()), shown);
                        }
                        cx.notify();
                    });
                    if updated.is_err() {
                        return;
                    }
                }
            }
        })
        .detach();
    }

    /// Whether an image in the reply is a screenshot that sits with the
    /// turn's evidence instead.
    pub(super) fn is_evidence_image(&self, entry: &SharedString, path: &str) -> bool {
        self.chat_id
            .as_ref()
            .and_then(|chat| self.turn_evidence.found.get(&(chat.clone(), entry.clone())))
            .and_then(Option::as_ref)
            .is_some_and(|shown| {
                shown
                    .images
                    .iter()
                    .any(|image| image.capture && image.path == path)
            })
    }

    pub(super) fn render_evidence(
        &mut self,
        row: &Row,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Only a finished reply's last row carries its time.
        if row.timestamp.is_none() || matches!(row.kind, RowKind::User { .. }) {
            return None;
        }
        let shown = self.evidence(&row.entry_id, cx)?;
        let id = SharedString::from(format!("{}#evidence", row.entry_id));
        let line = shown.summary.text(&crate::localization::localizer(cx));
        let open = self.fold(&id).open.unwrap_or(false);
        let runs = (!shown.tools.is_empty()).then(|| {
            self.render_tool_group(&id, &shown.tools, &shown.summary, false, false, theme, cx)
        });
        let quiet = |text: SharedString| {
            div()
                .min_h(px(TOOL_GROUP_HEADER_HEIGHT))
                .flex()
                .items_center()
                .text_size(px(TOOL_LABEL_SIZE))
                .line_height(px(TOOL_LABEL_LINE_HEIGHT))
                .text_color(theme.text_muted)
                .child(text)
        };
        let plain = (runs.is_none() && !line.is_empty()).then(|| quiet(line.into()));
        let lookups = (runs.is_some() && open && shown.lookups > 0)
            .then(|| quiet(tr(cx, |l10n| msg::chat::evidence_lookups(l10n, shown.lookups)).into()));
        let images =
            (!shown.images.is_empty()).then(|| self.render_evidence_images(&id, &shown, theme, cx));
        Some(
            div()
                .debug_selector(|| "turn-evidence".into())
                .pt(px(6.0))
                .flex()
                .flex_col()
                .children(runs)
                .children(plain)
                .children(lookups)
                .children(images)
                .into_any_element(),
        )
    }

    /// The composer's tiles for sent images, opening in the same viewer.
    fn render_evidence_images(
        &mut self,
        id: &SharedString,
        shown: &Shown,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::attachments::{AttachmentSnapshot, PreviewImage};
        let devices = self.attachment_device_ids(cx);
        let screenshot = SharedString::from(tr(cx, msg::chat::evidence_screenshot));
        let loaded: Vec<_> = shown
            .images
            .iter()
            .map(|image| {
                let name = if image.name.is_empty() {
                    screenshot.clone()
                } else {
                    image.name.clone().into()
                };
                let state =
                    self.attachment_state(&devices, &image.path, Some(&image.mime_type), cx);
                match state {
                    AttachmentSnapshot::Loaded(loaded) => (name, Some(loaded.image)),
                    _ => (name, None),
                }
            })
            .collect();
        let gallery: Vec<PreviewImage> = loaded
            .iter()
            .filter_map(|(name, image)| Some(PreviewImage::new(name.to_string(), image.clone()?)))
            .collect();
        let mut strip = div()
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .pt(px(4.0))
            .pb(px(2.0));
        let mut position = 0;
        for (ix, (name, image)) in loaded.into_iter().enumerate() {
            let tile = div()
                .id(SharedString::from(format!("{id}-image-{ix}")))
                .size(px(crate::composer::STRIP_THUMB))
                .flex_none()
                .rounded(px(13.0))
                .overflow_hidden()
                .bg(crate::theme::ink(0.08))
                .flex()
                .items_center()
                .justify_center()
                .tip(name.clone());
            let Some(image) = image else {
                strip = strip.child(
                    tile.child(
                        crate::icons::icon(crate::icons::FILE_IMAGE)
                            .size(px(20.0))
                            .text_color(theme.text_muted),
                    ),
                );
                continue;
            };
            let items = gallery.clone();
            let at = position;
            position += 1;
            let accent = theme.accent;
            strip = strip.child(
                tile.cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(name)
                    .tab_index(0)
                    .focus_visible(move |style| style.border_2().border_color(accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_gallery(items.clone(), at, window, cx);
                    }))
                    .children(self.strip_image(&image, cx).map(|source| {
                        img(source)
                            .size(px(crate::composer::STRIP_THUMB))
                            .rounded(px(13.0))
                            .object_fit(ObjectFit::Cover)
                    })),
            );
        }
        strip.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(kind: EvidenceKind, status: EvidenceStatus) -> EvidenceRun {
        EvidenceRun {
            id: "a".into(),
            command: "make".into(),
            kind,
            status,
            exit_code: None,
            tests: None,
            attempts: 1,
            output: None,
            output_ref: None,
            output_bytes: None,
        }
    }

    fn line(outcome: EvidenceOutcome, tests: Option<TestCounts>, runs: Vec<EvidenceRun>) -> String {
        let evidence = TurnEvidence {
            entry_id: "e".into(),
            outcome,
            tests,
            runs,
            lookups: 0,
            changed_files: 1,
            edited_after_tests: false,
            images: Vec::new(),
        };
        EvidenceLine::of(&evidence).text(&zuse_i18n::Localizer::new(zuse_i18n::Locale::En))
    }

    #[test]
    fn the_line_leads_with_tests_and_never_claims_more_than_ran() {
        let tests = run(EvidenceKind::Tests, EvidenceStatus::Passed);
        let command = run(EvidenceKind::Command, EvidenceStatus::Passed);
        let failed = run(EvidenceKind::Command, EvidenceStatus::Failed);
        let counts = |passed, failed| {
            Some(TestCounts {
                passed,
                failed,
                skipped: 0,
            })
        };
        assert_eq!(
            line(
                EvidenceOutcome::TestsPassed,
                counts(42, 0),
                vec![tests.clone(), failed]
            ),
            "42 tests passed · command failed"
        );
        assert_eq!(
            line(EvidenceOutcome::TestsFailed, counts(42, 2), vec![tests]),
            "2 of 44 tests failed"
        );
        assert_eq!(
            line(EvidenceOutcome::NoTests, None, vec![command.clone()]),
            "Ran 1 command · no tests"
        );
        assert_eq!(
            line(EvidenceOutcome::NothingRan, None, vec![]),
            "No tests or commands ran"
        );
        assert_eq!(line(EvidenceOutcome::ImagesOnly, None, vec![]), "");
    }
}
