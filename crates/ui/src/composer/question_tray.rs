//! The question and its options in a tray docked on the composer, which takes
//! the typed answer and, when the question does, its files.
use super::*;
use crate::localization::message as tr;
use crate::question_card;
use zuse_i18n::messages as msg;
impl Composer {
    pub(super) fn render_question_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(wizard) = self.wizard.clone() else {
            return gpui::Empty.into_any_element();
        };
        let Some(question) = wizard.current().cloned() else {
            return gpui::Empty.into_any_element();
        };
        let theme = Theme::of(cx).clone();
        let secret = self.private_question();
        if secret {
            self.prepare_private_input(window, cx);
        }
        let editor = if secret {
            self.private_input
                .as_ref()
                .unwrap()
                .input
                .clone()
                .into_any_element()
        } else {
            let cap = TEXTAREA_MAX - TEXTAREA_PAD_V;
            self.input.update(cx, |input, _| {
                input.viewport_height = Some(cap);
                input.settled_viewport_height = Some(cap);
                input.resizing = false;
                input.overflow_top_padding = 0.;
            });
            self.input.clone().into_any_element()
        };
        let private = self.private_input.as_ref().filter(|_| secret);
        let (can_submit, references) = match private {
            Some(private) => {
                let value = private.input.read(cx).value(cx);
                let references = private.references.clone();
                references.update(cx, |check, cx| check.set_values([value.as_str()], cx));
                (!value.is_empty(), Some(references))
            }
            None => (wizard.can_answer(self.input.read(cx).text()), None),
        };
        let picks = question.options.len();
        let accent = crate::popover::action_fill(&theme);
        let count = wizard.questions.len();
        let multi_hint = question
            .multi_select
            .then(|| SharedString::from(tr(cx, msg::chat::question_card_multiple_choice_hint)));

        // Header: a quiet eyebrow with step dots, then the question itself.
        // Drawn from the same pieces as the answered card, so answering can
        // move this tray into it in place (`question_card`).
        let label = question.header.trim().to_owned();
        let show_label = !label.is_empty() && label != question.question.trim();
        let eyebrow = question_card::eyebrow(
            show_label.then(|| SharedString::from(label.clone())),
            wizard.page,
            count,
            &theme,
        );

        let look = question_card::Look::tray(CONTEXT_TRAY_TUCK, &theme);
        let prompt = question_card::prompt(&look, question.question.clone().into())
            .id("question-tray-description")
            .overflow_y_scroll();

        // Options: plain rows on the tray; the pick gets an accent tint and
        // check. The fixed key column starts every label on the same x. Their
        // laid-out heights are kept so an answer can collapse them.
        let heights = self.question_row_heights.clone();
        let mut options = div()
            .on_children_prepainted(move |bounds, _, _| {
                *heights.borrow_mut() = bounds.iter().map(|b| f32::from(b.size.height)).collect();
            })
            .id("question-options")
            .flex()
            .flex_col()
            .max_h(px(question_card::OPTIONS_MAX_H))
            .overflow_y_scroll();
        for (index, option) in question.options.iter().enumerate() {
            let picked = wizard.is_picked(index);
            let badge = question_card::badge(
                if picked {
                    question_card::Badge::Picked(index)
                } else {
                    question_card::Badge::Key(index)
                },
                &look,
            );
            let row = question_card::option_row(
                &look,
                badge,
                option.clone().into(),
                if picked {
                    theme.text_strong
                } else {
                    look.label_color
                },
            )
            .when(picked, |row| row.font_weight(gpui::FontWeight::MEDIUM))
            .id(("question-option", index))
            .debug_selector(move || format!("question-option-{index}"))
            .role(if question.multi_select {
                Role::CheckBox
            } else {
                Role::RadioButton
            })
            .aria_label(SharedString::from(option.clone()))
            .aria_selected(picked)
            .cursor_pointer()
            .map(|row| {
                if picked {
                    row.bg(accent.opacity(0.14))
                        .hover(move |d| d.bg(accent.opacity(0.2)))
                } else {
                    row.hover(|d| d.bg(crate::theme::ink(0.05)))
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| this.wizard_select(index, cx)));
            options = options.child(div().when(index > 0, |d| d.pt(px(look.row_gap))).child(row));
        }

        // The tray runs under the composer's rounded top edge, like the
        // context and queue trays.
        let tray = question_card::card_frame(&look)
            .mx(px(tray_inset(
                self.last_available_width.unwrap_or(COMPOSER_MAX_WIDTH) - 2. * COMPOSER_OUTER_PAD,
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    // Labels share the option badges' left edge.
                    .pl(px(look.text_inset))
                    .children(eyebrow.map(|row| row.pb(px(question_card::NOTE_GAP))))
                    .child(prompt)
                    .when_some(multi_hint.clone(), |section, hint| {
                        section.child(
                            question_card::note(hint, &theme).pt(px(question_card::NOTE_GAP)),
                        )
                    }),
            )
            .when(picks > 0, |tray| {
                tray.child(div().pt(px(look.section_gap)).child(options))
            });

        let title = if secret {
            "Approve and use"
        } else if wizard.page + 1 == wizard.questions.len() {
            "Submit answer"
        } else {
            "Continue"
        };
        let hint = if references
            .as_ref()
            .is_some_and(|check| check.read(cx).is_shown())
        {
            // The line under the field already says where the value goes.
            String::new()
        } else if secret {
            "Private · used once · kept out of chat".to_owned()
        } else if picks > 1 {
            format!(
                "Press 1–{} to choose, or type your own answer",
                picks.min(9)
            )
        } else if picks == 1 {
            "Press 1 to choose, or type your own answer".to_owned()
        } else {
            "Type your answer".to_owned()
        };
        let submit = crate::popover::btn_primary(&theme, title)
            .id("question-send")
            .debug_selector(|| "question-send".into())
            .role(Role::Button)
            .aria_label(title)
            .flex_none()
            .text_size(px(12.))
            .when(!can_submit, |button| button.opacity(0.5).cursor_default())
            .on_click(cx.listener(move |this, _, _, cx| {
                if !can_submit {
                    return;
                }
                if secret {
                    this.submit_private_secret(false, cx);
                } else {
                    this.wizard_advance(cx);
                }
            }));
        let ghost = |label: &str, id: &'static str| {
            crate::popover::btn_ghost(&theme, label, id)
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Button)
                .flex_none()
                .text_size(px(12.))
        };
        let strip = question
            .takes_files
            .then(|| self.render_image_strip(&theme, cx))
            .flatten();
        let attach = question.takes_files.then(|| {
            let label = tr(cx, msg::native::attach_images_or_files);
            div()
                .id("question-attach")
                .debug_selector(|| "question-attach".into())
                .role(Role::Button)
                .aria_label(label.clone())
                .tip(label)
                .tab_index(0)
                .flex_none()
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|d| d.bg(crate::theme::ink(0.06)))
                .child(
                    crate::icons::icon(crate::icons::PLUS)
                        .size(px(14.))
                        .text_color(theme.text_muted),
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_file_picker(cx)))
        });
        // Why a file was left out, or the last answer did not go.
        let failure = self
            .failure
            .clone()
            .filter(|_| self.failure_key.as_ref() == Some(&self.current_key));
        let footer = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(if attach.is_some() { 8. } else { 16. }))
            .pr(px(8.))
            .pb(px(8.))
            .children(attach)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(theme.text_faint)
                    .child(hint),
            )
            .when(secret, |footer| {
                footer.child(
                    ghost(&tr(cx, msg::projects::masters_decline), "question-decline").on_click(
                        cx.listener(|this, _, _, cx| this.submit_private_secret(true, cx)),
                    ),
                )
            })
            .when(wizard.page > 0, |footer| {
                footer.child(
                    ghost(&tr(cx, msg::chat::checkpoints_back), "question-previous")
                        .on_click(cx.listener(|this, _, _, cx| this.wizard_back(cx))),
                )
            })
            .child(submit);
        // The composer itself takes the typed answer.
        let card = div()
            .flex()
            .flex_col()
            .w_full()
            .rounded(px(COMPOSER_RADIUS))
            .border_1()
            .border_color(theme.composer_glass_border())
            .bg(if theme.is_frost() {
                theme.composer_glass_bg()
            } else {
                crate::theme::flatten(theme.composer_glass_bg(), theme.bg)
            })
            .children(strip)
            .child(
                div()
                    .min_h(px(44.))
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(8.))
                    .child(editor),
            )
            .children(references.map(|check| div().px(px(16.)).pb(px(8.)).child(check)))
            .children(failure.map(|failure| {
                div()
                    .debug_selector(|| "question-failure".into())
                    .px(px(16.))
                    .pb(px(6.))
                    .text_size(px(12.))
                    .text_color(theme.warning)
                    .child(SensitiveText::new(failure))
            }))
            .child(footer);
        // Where the tray is drawn: an answer's move starts there.
        let open_card = self.open_card_bounds.clone();
        div()
            .on_children_prepainted(move |bounds, _, _| open_card.set(bounds.first().copied()))
            .track_focus(&self.wizard_focus)
            .on_key_down(
                cx.listener(|this, event, window, cx| this.on_wizard_key(event, window, cx)),
            )
            .flex()
            .flex_col()
            .w_full()
            .child(tray)
            .child(div().mt(px(-CONTEXT_TRAY_TUCK)).child(if theme.is_frost() {
                crate::frost::floating_glass(COMPOSER_RADIUS, 20., card).into_any_element()
            } else {
                card.into_any_element()
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::tests::composer_focus_window;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use serde_json::json;
    use std::sync::Arc;

    /// The engine the answers go to.
    struct Engine {
        requests: tokio::sync::mpsc::Receiver<String>,
        runtime: &'static tokio::runtime::Runtime,
        _entered: tokio::runtime::EnterGuard<'static>,
    }

    /// A chat in front whose agent asks `questions`, in a window, with the
    /// engine the answer goes to. `intern`: the chat is an Intern's.
    fn asked(
        questions: serde_json::Value,
        intern: bool,
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        Engine,
        Entity<Composer>,
        &mut VisualTestContext,
    ) {
        let (dir, handle) = composer_focus_window(cx);
        let runtime: &'static tokio::runtime::Runtime = Box::leak(Box::new(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
        ));
        let entered = runtime.enter();
        let (send, requests) = tokio::sync::mpsc::channel(64);
        let (_, answers) = tokio::sync::mpsc::channel(1);
        let client = zuse_rpc::RpcClient::new(send, answers);
        let (dir, composer, cx) = open_chat(questions, intern, dir, handle, client, cx);
        let engine = Engine {
            requests,
            runtime,
            _entered: entered,
        };
        (dir, engine, composer, cx)
    }
    fn open_chat(
        questions: serde_json::Value,
        intern: bool,
        dir: tempfile::TempDir,
        handle: gpui::WindowHandle<Composer>,
        client: zuse_rpc::RpcClient,
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, Entity<Composer>, &mut VisualTestContext) {
        let composer = handle
            .update(cx, |composer, _, cx| {
                if intern {
                    let on = "user:owner".to_owned();
                    crate::settings::update(crate::settings::SavePolicy::Debounced, cx, |all| {
                        all.experimental_interns.insert(on);
                    });
                    crate::composer::tests::setup_intern(composer, cx);
                }
                composer.state.update(cx, |state, _| {
                    state.selected_chat = Some("c".into());
                    state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
                    state.set_test_engine(crate::state::EngineHandle::from_test_client(client));
                    state.transcript = vec![
                        serde_json::from_value(json!({
                            "id":"m","role":"assistant","createdAt":0,"deviceId":"local",
                            "status":"streaming","parts":[{"kind":"input","id":"i",
                                "requestId":"ask","questions":questions,"resolved":false}]
                        }))
                        .unwrap(),
                    ];
                });
                cx.entity()
            })
            .unwrap();
        let cx = VisualTestContext::from_window(handle.into(), cx).into_mut();
        cx.simulate_resize(gpui::size(px(900.), px(900.)));
        composer.update(cx, |c, cx| c.on_state_changed(cx));
        cx.run_until_parked();
        (dir, composer, cx)
    }
    /// As the built-in agent asks: its questions are all multiline.
    fn question(id: &str, options: &[&str], multi: bool) -> serde_json::Value {
        json!({"id":id,"header":"Question","question":"Where should I start?",
            "options":options,"multiSelect":multi,"multiline":true})
    }
    fn click(target: &'static str, cx: &mut VisualTestContext) {
        let bounds = cx.debug_bounds(target).expect("it is on screen");
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }
    /// The answers sent so far, as `(question, labels)`, once any move ends.
    fn sent(engine: &mut Engine, cx: &mut VisualTestContext) -> Vec<(String, Vec<String>)> {
        let asked = requests(engine, cx).into_iter();
        let answers = asked.filter_map(|request| answers_of(&request));
        answers
            .flatten()
            .map(|a| (a.question_id, a.labels))
            .collect()
    }
    /// The answers in a request to the engine, if it is one.
    fn answers_of(request: &serde_json::Value) -> Option<Vec<UserInputAnswer>> {
        let command = &request["params"]["command"];
        (command["kind"] == "respondInput")
            .then(|| serde_json::from_value(command["answers"].clone()).unwrap())
    }
    /// What the engine was asked since the last time.
    fn requests(engine: &mut Engine, cx: &mut VisualTestContext) -> Vec<serde_json::Value> {
        cx.executor().advance_clock(Duration::from_secs(3));
        for _ in 0..8 {
            cx.run_until_parked();
            engine
                .runtime
                .block_on(async { tokio::task::yield_now().await });
        }
        let mut said = Vec::new();
        while let Ok(line) = engine.requests.try_recv() {
            said.push(serde_json::from_str(line.trim()).unwrap());
        }
        said
    }
    fn one(id: &str, label: &str) -> (String, Vec<String>) {
        (id.to_owned(), vec![label.to_owned()])
    }

    #[gpui::test]
    fn a_clicked_option_is_the_answer(cx: &mut TestAppContext) {
        let ask = json!([question("q", &["API", "Desktop"], false)]);
        let (_dir, mut engine, _, cx) = asked(ask, false, cx);
        // Nothing picked, nothing typed: the button does nothing.
        click("question-send", cx);
        assert_eq!(sent(&mut engine, cx), []);
        click("question-option-1", cx);
        assert_eq!(sent(&mut engine, cx), [one("q", "Desktop")]);
    }

    #[gpui::test]
    fn picked_options_are_sent_from_every_page_and_typed_text_wins(cx: &mut TestAppContext) {
        let ask = json!([
            question("pages", &["API", "Desktop", "Web"], true),
            question("typed", &["API", "Desktop"], false),
            question("last", &["Now", "Later"], false),
        ]);
        let (_dir, mut engine, composer, cx) = asked(ask, false, cx);
        // Ticks and text go together where several can be picked.
        click("question-option-0", cx);
        click("question-option-2", cx);
        composer.update(cx, |c, cx| {
            c.input.update(cx, |input, cx| input.set_text("CLI", cx))
        });
        click("question-send", cx);
        let type_text = |text: &str, cx: &mut VisualTestContext| {
            composer.update(cx, |c, cx| {
                c.input.update(cx, |input, cx| input.set_text(text, cx))
            });
            cx.run_until_parked();
        };
        // Spaces are no answer.
        type_text(" \n ", cx);
        click("question-send", cx);
        composer.read_with(cx, |c, _| assert_eq!(c.wizard.as_ref().unwrap().page, 1));
        type_text("  both\n  of them\n", cx);
        click("question-send", cx);
        click("question-option-0", cx);
        assert_eq!(
            sent(&mut engine, cx),
            [
                (
                    "pages".to_owned(),
                    ["API", "Web", "CLI"].map(str::to_owned).to_vec()
                ),
                one("typed", "  both\n  of them\n"),
                one("last", "Now"),
            ]
        );
    }

    /// Enter sends a page only when it has an answer; a digit picks.
    #[gpui::test]
    fn keys_answer_as_clicks_do(cx: &mut TestAppContext) {
        let ask = json!([question("q", &["API", "Desktop"], false)]);
        let (_dir, mut engine, composer, cx) = asked(ask, false, cx);
        composer.update_in(cx, |c, window, cx| window.focus(&c.wizard_focus, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        composer.update(cx, |c, cx| c.submit_for_test(cx));
        assert_eq!(sent(&mut engine, cx), []);
        composer.read_with(cx, |c, _| assert!(c.wizard.is_some()));
        cx.simulate_keystrokes("2");
        assert_eq!(sent(&mut engine, cx), [one("q", "Desktop")]);
    }

    #[gpui::test]
    fn a_clicked_option_on_an_interns_card_is_the_answer(cx: &mut TestAppContext) {
        let ask = json!([question("q", &["API", "Desktop"], false)]);
        let (_dir, mut engine, composer, cx) = asked(ask, true, cx);
        composer.read_with(cx, |c, _| assert!(c.intern_prompt.wizard.is_some()));
        click("intern-option-1", cx);
        assert_eq!(sent(&mut engine, cx), [one("q", "Desktop")]);
    }

    /// The card with its own answer field, as when a draft is in the composer.
    #[gpui::test]
    fn an_interns_field_sends_picks_or_text_and_never_nothing(cx: &mut TestAppContext) {
        let ask = json!([question("q", &["API", "Desktop"], true)]);
        let (_dir, mut engine, composer, cx) = asked(ask, true, cx);
        composer.update(cx, |c, cx| {
            c.intern_prompt.use_composer = false;
            cx.notify();
        });
        cx.run_until_parked();
        click("intern-answer-send", cx);
        assert_eq!(sent(&mut engine, cx), []);
        click("intern-option-0", cx);
        composer.update(cx, |c, cx| {
            let editor = c.intern_prompt.editor.clone().expect("the field");
            editor.update(cx, |input, cx| input.set_value("CLI".into(), cx));
        });
        click("intern-option-1", cx);
        click("intern-answer-send", cx);
        assert_eq!(
            sent(&mut engine, cx),
            [(
                "q".to_owned(),
                ["API", "Desktop", "CLI"].map(str::to_owned).to_vec()
            )]
        );
    }

    /// A computer that takes uploads, or refuses them.
    #[derive(Default)]
    struct Desk {
        refuses: std::sync::atomic::AtomicBool,
        answers: std::sync::Mutex<Vec<Vec<UserInputAnswer>>>,
    }
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Desk {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            use zuse_rpc::methods;
            if self.refuses.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(zuse_rpc::RpcError::Failed("The disk is full".into()));
            }
            let reply = match method {
                methods::UPLOAD_COMMIT => {
                    let name = params["fileName"].as_str().unwrap();
                    json!({"path": format!("/up/{name}")})
                }
                _ => json!({"ok": true}),
            };
            if let Some(answers) = answers_of(&json!({ "params": params })) {
                self.answers.lock().unwrap().push(answers);
            }
            Ok(zuse_rpc::RpcReply::Value(reply))
        }
    }

    /// A chat whose agent asks `questions` on `desk`.
    fn asked_on<'a>(
        desk: &Arc<Desk>,
        questions: serde_json::Value,
        intern: bool,
        cx: &'a mut TestAppContext,
    ) -> (Asked, Entity<Composer>, &'a mut VisualTestContext) {
        let (dir, handle) = composer_focus_window(cx);
        let runtime: &'static tokio::runtime::Runtime = Box::leak(Box::new(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
        ));
        let entered = runtime.enter();
        let client = zuse_rpc::memory_client(desk.clone());
        let (dir, composer, cx) = open_chat(questions, intern, dir, handle, client, cx);
        let asked = Asked {
            runtime,
            _entered: entered,
            _dir: dir,
        };
        (asked, composer, cx)
    }
    struct Asked {
        runtime: &'static tokio::runtime::Runtime,
        _entered: tokio::runtime::EnterGuard<'static>,
        _dir: tempfile::TempDir,
    }
    impl Asked {
        /// Let the answer's move, its uploads and its delivery run.
        fn deliver(&self, cx: &mut VisualTestContext) {
            for _ in 0..40 {
                cx.executor().advance_clock(Duration::from_millis(20));
                cx.run_until_parked();
                self.runtime
                    .block_on(async { tokio::task::yield_now().await });
            }
        }
    }
    fn free(id: &str, options: &[&str]) -> serde_json::Value {
        let mut question = question(id, options, false);
        question["takesFiles"] = json!(true);
        question
    }
    fn attach(name: &str, composer: &Entity<Composer>, cx: &mut VisualTestContext) {
        let file = StagedAttachment::from_file(name, vec![1, 2, 3]);
        composer.update(cx, |c, cx| {
            let destination = c.attachment_destination(cx);
            c.finish_attachment_staging(destination, vec![Ok(file)], cx);
        });
        cx.run_until_parked();
    }
    fn attached(composer: &Entity<Composer>, cx: &mut VisualTestContext) -> Vec<String> {
        composer.read_with(cx, |c, cx| {
            let files = c.attached(cx).iter();
            files.map(|file| file.name.clone()).collect()
        })
    }
    fn show_transcript(
        composer: &Entity<Composer>,
        chat: &str,
        transcript: Vec<SessionMessageEntry>,
        cx: &mut VisualTestContext,
    ) {
        composer.update(cx, |c, cx| {
            c.state.update(cx, |state, _| {
                state.selected_chat = Some(chat.into());
                state.transcript = transcript;
            });
            c.on_state_changed(cx);
        });
        cx.run_until_parked();
    }

    /// Files follow their question from page to page, alone or beside text
    /// or a pick, and reach the agent's computer before the answer does.
    #[gpui::test]
    fn each_question_sends_the_files_it_was_given(cx: &mut TestAppContext) {
        let desk = Arc::new(Desk::default());
        let ask = json!([
            free("look", &[]),
            free("where", &["API", "Web"]),
            question("fixed", &["Yes", "No"], false)
        ]);
        let (asked, composer, cx) = asked_on(&desk, ask, false, cx);
        attach("notes.txt", &composer, cx);
        attach("extra.txt", &composer, cx);
        assert_eq!(attached(&composer, cx), ["notes.txt", "extra.txt"]);
        let extra = composer.read_with(cx, |c, cx| c.attached(cx)[1].id.clone());
        composer.update(cx, |c, cx| c.remove_attachment(&extra, cx));
        // The files are the answer.
        click("question-send", cx);
        assert_eq!(attached(&composer, cx), [""; 0]);
        attach("plan.md", &composer, cx);
        click("question-previous", cx);
        assert_eq!(attached(&composer, cx), ["notes.txt"]);
        click("question-send", cx);
        assert_eq!(attached(&composer, cx), ["plan.md"]);
        click("question-option-1", cx);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        // A fixed choice has no button for them.
        composer.read_with(cx, |c, _| assert_eq!(c.wizard.as_ref().unwrap().page, 2));
        assert!(cx.debug_bounds("question-attach").is_none());
        click("question-option-0", cx);
        asked.deliver(cx);
        let answers = desk.answers.lock().unwrap().clone();
        let said: Vec<_> = answers[0]
            .iter()
            .map(|a| (a.labels.join("+"), a.attachments.join("+")))
            .collect();
        let expected = [("", "/up/notes.txt"), ("Web", "/up/plan.md"), ("Yes", "")];
        assert_eq!(said, expected.map(|(a, b)| (a.to_owned(), b.to_owned())));
    }

    /// An answer that could not be sent comes back whole, saying why.
    #[gpui::test]
    fn a_failed_answer_keeps_its_words_and_files(cx: &mut TestAppContext) {
        let desk = Arc::new(Desk::default());
        let refuse = |refuses| {
            let ordering = std::sync::atomic::Ordering::Relaxed;
            desk.refuses.store(refuses, ordering);
        };
        refuse(true);
        let (asked, composer, cx) = asked_on(&desk, json!([free("q", &[])]), false, cx);
        attach("notes.txt", &composer, cx);
        composer.update(cx, |c, cx| {
            c.input
                .update(cx, |input, cx| input.set_text("Like this", cx))
        });
        click("question-send", cx);
        asked.deliver(cx);
        composer.update(cx, |c, cx| c.on_state_changed(cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("question-failure").is_some());
        assert_eq!(attached(&composer, cx), ["notes.txt"]);
        composer.read_with(cx, |c, cx| {
            assert_eq!(c.input.read(cx).text(), "Like this");
            assert!(c.failure.as_ref().unwrap().contains("The disk is full"));
        });
        refuse(false);
        click("question-send", cx);
        asked.deliver(cx);
        let answers = desk.answers.lock().unwrap().clone();
        assert_eq!(answers[0][0].labels, ["Like this"]);
        assert_eq!(answers[0][0].attachments, ["/up/notes.txt"]);
    }

    /// Without a connection the question stays open, whole, and says so.
    #[gpui::test]
    fn an_answer_without_a_connection_stays_and_says_so(cx: &mut TestAppContext) {
        let desk = Arc::new(Desk::default());
        let (_asked, composer, cx) = asked_on(&desk, json!([free("q", &[])]), false, cx);
        attach("notes.txt", &composer, cx);
        composer.update(cx, |c, cx| {
            c.state.update(cx, |state, cx| {
                state.detach_cloud_conversation_execution(cx)
            })
        });
        click("question-send", cx);
        composer.update(cx, |c, cx| c.on_state_changed(cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("question-failure").is_some());
        assert_eq!(attached(&composer, cx), ["notes.txt"]);
        composer.read_with(cx, |c, cx| {
            assert!(c.answer_morph.is_none());
            assert!(c.state.read(cx).answer_in_flight.is_none());
        });
    }

    /// Leaving the chat keeps a half-written answer, and a question that
    /// closes without it leaves its files to the next message.
    #[gpui::test]
    fn files_of_an_unsent_answer_are_never_lost(cx: &mut TestAppContext) {
        let desk = Arc::new(Desk::default());
        let (_asked, composer, cx) = asked_on(&desk, json!([free("q", &[])]), false, cx);
        let open = composer.read_with(cx, |c, cx| c.state.read(cx).transcript.clone());
        attach("notes.txt", &composer, cx);
        show_transcript(&composer, "other", Vec::new(), cx);
        assert_eq!(attached(&composer, cx), [""; 0]);
        composer.read_with(cx, |c, cx| {
            assert_eq!(c.unsent_input_key(cx).as_deref(), Some("c"))
        });
        show_transcript(&composer, "c", open.clone(), cx);
        assert_eq!(attached(&composer, cx), ["notes.txt"]);
        // Answered on another device, while this one is elsewhere.
        show_transcript(&composer, "other", Vec::new(), cx);
        let mut answered = open;
        let MessagePart::Input { resolved, .. } = &mut answered[0].parts[0] else {
            unreachable!()
        };
        *resolved = true;
        show_transcript(&composer, "c", answered, cx);
        composer.read_with(cx, |c, _| {
            assert!(c.wizard.is_none());
            assert_eq!(c.staged()[0].name, "notes.txt");
        });
    }

    /// The message box answers an Intern, files included.
    #[gpui::test]
    fn an_intern_gets_files_from_the_message_box(cx: &mut TestAppContext) {
        let desk = Arc::new(Desk::default());
        let (asked, composer, cx) = asked_on(&desk, json!([free("q", &["API"])]), true, cx);
        attach("notes.txt", &composer, cx);
        composer.read_with(cx, |c, _| assert!(c.staged().is_empty()));
        composer.update(cx, |c, cx| c.submit_for_test(cx));
        asked.deliver(cx);
        let answers = desk.answers.lock().unwrap().clone();
        assert_eq!(answers[0][0].attachments, ["/up/notes.txt"]);
    }
}
