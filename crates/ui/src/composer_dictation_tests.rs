use super::*;
use crate::dictation::{Event, Phase, Transcriber};
use gpui::{AppContext, TestAppContext};
use std::{cell::RefCell, collections::VecDeque};

#[derive(Default)]
struct FakeState {
    events: VecDeque<Event>,
    finishes: usize,
    drops: usize,
}

struct Fake(Rc<RefCell<FakeState>>);
impl Transcriber for Fake {
    fn poll(&mut self) -> Option<Event> {
        self.0.borrow_mut().events.pop_front()
    }
    fn finish(&mut self) {
        self.0.borrow_mut().finishes += 1;
    }
}
impl Drop for Fake {
    fn drop(&mut self) {
        self.0.borrow_mut().drops += 1;
    }
}

fn start(input: &mut ComposerInput, cx: &mut Context<ComposerInput>) -> Rc<RefCell<FakeState>> {
    let fake = Rc::new(RefCell::new(FakeState::default()));
    input.begin_dictation(Box::new(Fake(fake.clone())), cx);
    fake
}

fn deliver(
    input: &mut ComposerInput,
    fake: &Rc<RefCell<FakeState>>,
    events: impl IntoIterator<Item = Event>,
    cx: &mut Context<ComposerInput>,
) {
    fake.borrow_mut().events.extend(events);
    input.poll_dictation(input.dictation.generation, cx);
}

#[gpui::test]
fn dictation_failure_cancels_send_and_retry_preserves_draft(cx: &mut TestAppContext) {
    let input = cx.new(|cx| ComposerInput::new("Draft", cx));
    let mut events = cx.events::<DictationInputEvent, _>(&input);
    input.update(cx, |input, cx| {
        let fake = start(input, cx);
        deliver(input, &fake, [Event::Partial("keep me".into())], cx);
        input.finish_dictation(true, cx);
        deliver(input, &fake, [Event::Failed("Disconnected".into())], cx);
        assert_eq!(input.content, "keep me");
        assert_eq!(input.dictation.phase, Phase::Failed("Disconnected".into()));
        assert_eq!(fake.borrow().drops, 1);
        for error in [
            Event::Denied("Permission denied".into()),
            Event::Unavailable("Locale unavailable".into()),
        ] {
            let fake = start(input, cx);
            deliver(input, &fake, [error], cx);
            assert_eq!(input.content, "keep me");
            assert!(!input.dictation.phase.active());
            assert_eq!(fake.borrow().drops, 1);
        }
        let fake = start(input, cx);
        deliver(
            input,
            &fake,
            [
                Event::Partial(" again".into()),
                Event::Final(" again".into()),
            ],
            cx,
        );
        assert_eq!(input.content, "keep me again");
    });
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, DictationInputEvent::Submit(_)));
    }
}

#[gpui::test]
fn dictation_releasing_input_releases_microphone(cx: &mut TestAppContext) {
    let input = cx.new(|cx| ComposerInput::new("Draft", cx));
    let fake = input.update(cx, |input, cx| start(input, cx));
    drop(input);
    cx.update(|_| {}); // Entity cleanup runs at the end of the update.
    assert_eq!(fake.borrow().drops, 1);
}

#[gpui::test]
fn dictation_completed_send_event_cannot_send_a_replacement_draft(cx: &mut TestAppContext) {
    let state = cx.new(|_| AppState::new());
    let composer = cx.new(|cx| Composer::new(state, cx));
    composer.update(cx, |composer, cx| {
        composer.input.update(cx, |input, cx| {
            let fake = start(input, cx);
            input.finish_dictation(true, cx);
            deliver(input, &fake, [Event::Final("old draft".into())], cx);
            // The Submit effect is queued; invalidate it before effects flush.
            input.set_text("new draft", cx);
        });
    });
    composer.read_with(cx, |composer, cx| {
        assert!(composer.failure.is_none());
        assert!(!composer.sending);
        assert_eq!(composer.input.read(cx).text(), "new draft");
    });
}
