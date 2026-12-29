use std::{cell::RefCell, prelude::v1::test, rc::Rc};

use super::*;

struct Panel {
    window: WindowHandle<GitControls>,
    requests: Rc<RefCell<Vec<Request>>>,
    _events: Subscription,
}

fn target(chat: &str) -> Option<Target> {
    Some(Target {
        chat_id: chat.into(),
        cwd: "/repo".into(),
        device_id: "host".into(),
        archived: false,
    })
}

impl Panel {
    fn new(cx: &mut TestAppContext) -> Self {
        cx.update(crate::initialize);
        let color: Hsla = gpui::rgb(0x202020).into();
        let colors = SetupColors {
            text: color,
            muted: color,
            background: color,
            border: color,
            danger: color,
        };
        let window = cx.add_window(|window, cx| GitControls::new(colors, window, cx));
        let requests = Rc::new(RefCell::new(Vec::new()));
        let seen = requests.clone();
        let panel = window.root(cx).unwrap();
        let events = cx.update(|cx| {
            cx.subscribe(&panel, move |_, event: &Request, _| {
                if event.method == methods::WRITE_GIT_TEXT {
                    seen.borrow_mut().push(event.clone());
                }
            })
        });
        let panel = Self {
            window,
            requests,
            _events: events,
        };
        panel.run(cx, |view, _, cx| {
            view.set_can_write(true);
            view.set_target(target("a"), cx);
        });
        panel
    }

    fn run<R>(
        &self,
        cx: &mut TestAppContext,
        act: impl FnOnce(&mut GitControls, &mut Window, &mut Context<GitControls>) -> R,
    ) -> R {
        let result = self.window.update(cx, act).unwrap();
        cx.run_until_parked();
        result
    }

    fn write(&self, cx: &mut TestAppContext, field: Field) -> Request {
        self.run(cx, |view, _, cx| view.start_writing(field, cx));
        self.requests.borrow().last().unwrap().clone()
    }

    fn answer(&self, cx: &mut TestAppContext, id: u64, answer: Result<Value, &str>) {
        self.run(cx, |view, window, cx| {
            view.written(id, answer.map_err(str::to_owned), cx);
            view.settle_writing(window, cx);
        });
    }

    fn type_message(&self, cx: &mut TestAppContext, text: &str) {
        let text = text.to_owned();
        self.run(cx, |view, window, cx| {
            view.message
                .update(cx, |input, cx| input.set_value(text, window, cx));
            view.settle_writing(window, cx);
        });
    }

    fn message(&self, cx: &mut TestAppContext) -> String {
        self.run(cx, |view, _, cx| view.message.read(cx).value().to_string())
    }
}

#[gpui::test]
fn a_written_message_fills_the_field_and_offers_back_what_it_replaced(cx: &mut TestAppContext) {
    let panel = Panel::new(cx);
    let request = panel.write(cx, Field::Commit);
    assert_eq!(request.params["text"], json!({"kind": "commitMessage"}));
    assert_eq!(request.params["targetDeviceId"], "host");
    panel.answer(
        cx,
        request.id,
        Ok(json!({"title": "Add a", "body": "Why."})),
    );
    assert_eq!(panel.message(cx), "Add a\n\nWhy.");
    // Nothing was typed, so there is nothing to give back.
    assert!(panel.run(cx, |view, _, _| matches!(view.writing, Writing::Idle)));

    panel.type_message(cx, "my own words");
    let request = panel.write(cx, Field::Commit);
    assert_eq!(panel.message(cx), "my own words");
    panel.answer(cx, request.id, Ok(json!({"title": "Add b"})));
    assert!(panel.run(cx, |view, _, _| matches!(
        &view.writing,
        Writing::Replaced { typed, .. } if typed.title == "my own words"
    )));
    // Undo is gone once the new text is edited.
    panel.type_message(cx, "Add b, edited");
    assert!(panel.run(cx, |view, _, _| matches!(view.writing, Writing::Idle)));
}

#[gpui::test]
fn a_failure_keeps_what_was_typed(cx: &mut TestAppContext) {
    let panel = Panel::new(cx);
    panel.type_message(cx, "my own words");
    let request = panel.write(cx, Field::Commit);
    panel.answer(cx, request.id, Err("No model."));
    assert_eq!(panel.message(cx), "my own words");
    assert!(panel.run(cx, |view, _, _| matches!(
        &view.writing,
        Writing::Failed(Field::Commit, error) if error == "No model."
    )));

    // No answer at all ends the same way, and tells the host to stop.
    panel.write(cx, Field::Commit);
    cx.executor().advance_clock(DEADLINE);
    cx.run_until_parked();
    assert!(panel.run(cx, |view, _, _| matches!(view.writing, Writing::Failed(..))));
    assert_eq!(panel.requests.borrow().last().unwrap().params, json!({}));
    assert_eq!(panel.message(cx), "my own words");
}

#[gpui::test]
fn stopping_or_leaving_drops_the_request_and_its_late_answer(cx: &mut TestAppContext) {
    let panel = Panel::new(cx);
    let request = panel.write(cx, Field::Commit);
    panel.run(cx, |view, _, cx| view.stop_writing(cx));
    assert_eq!(panel.requests.borrow().last().unwrap().params, json!({}));
    panel.answer(cx, request.id, Ok(json!({"title": "Late"})));
    assert_eq!(panel.message(cx), "");

    let request = panel.write(cx, Field::Commit);
    panel.run(cx, |view, _, cx| view.set_target(target("b"), cx));
    assert_eq!(panel.requests.borrow().last().unwrap().params, json!({}));
    panel.answer(cx, request.id, Ok(json!({"title": "For another chat"})));
    assert_eq!(panel.message(cx), "");
}

#[gpui::test]
fn text_for_another_base_or_branch_is_not_used(cx: &mut TestAppContext) {
    let panel = Panel::new(cx);
    let request = panel.write(cx, Field::PullRequest);
    panel.run(cx, |view, window, cx| {
        view.pr_base
            .update(cx, |input, cx| input.set_value("release", window, cx));
        view.settle_writing(window, cx);
    });
    panel.answer(cx, request.id, Ok(json!({"title": "For main"})));

    let request = panel.write(cx, Field::PullRequest);
    panel.run(cx, |view, _, cx| {
        let name = "other".into();
        view.send(Some(GitOperation::SwitchBranch { name }), cx)
    });
    panel.answer(cx, request.id, Ok(json!({"title": "For the old branch"})));
    let draft = panel.run(cx, |view, _, cx| view.draft(Field::PullRequest, cx));
    assert_eq!(draft, Draft::default());
}

#[gpui::test]
fn closing_the_pull_request_keeps_the_undo_of_the_commit_message(cx: &mut TestAppContext) {
    let panel = Panel::new(cx);
    panel.type_message(cx, "my own words");
    let request = panel.write(cx, Field::Commit);
    panel.answer(cx, request.id, Ok(json!({"title": "Add b"})));
    panel.run(cx, |view, _, cx| view.leave_pull_request(cx));
    assert!(panel.run(cx, |view, _, _| matches!(
        &view.writing,
        Writing::Replaced { typed, .. } if typed.title == "my own words"
    )));
}

#[gpui::test]
fn a_pull_request_is_written_for_the_base_in_the_form(cx: &mut TestAppContext) {
    let panel = Panel::new(cx);
    panel.run(cx, |view, window, cx| {
        view.settle_writing(window, cx);
        view.pr_base
            .update(cx, |input, cx| input.set_value(" develop ", window, cx));
        view.pr_repository
            .update(cx, |input, cx| input.set_value("sample/app", window, cx));
    });
    let request = panel.write(cx, Field::PullRequest);
    assert_eq!(
        request.params["text"],
        json!({"kind": "pullRequest", "base": "develop", "baseRepository": "sample/app"})
    );
    panel.answer(
        cx,
        request.id,
        Ok(json!({"title": "Add a", "body": "## What"})),
    );
    let draft = panel.run(cx, |view, _, cx| view.draft(Field::PullRequest, cx));
    assert_eq!(
        (draft.title.as_str(), draft.body.as_str()),
        ("Add a", "## What")
    );
}
