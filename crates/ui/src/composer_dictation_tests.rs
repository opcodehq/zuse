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

/// Tapped it listens until the next press; held, until the release.
#[gpui::test]
fn dictation_goes_on_after_a_tap_and_ends_with_a_hold(cx: &mut TestAppContext) {
    let state = cx.new(|_| AppState::new());
    let composer = cx.new(|cx| Composer::new(state, cx));
    composer.update(cx, |composer, cx| {
        for source in [HoldSource::Pointer, HoldSource::Button, HoldSource::Key] {
            let mut begin = |composer: &mut Composer, held: Duration| {
                let fake = composer.input.update(cx, |input, cx| {
                    let fake = start(input, cx);
                    deliver(input, &fake, [Event::Listening], cx);
                    fake
                });
                composer.dictation_hold = Some(DictationHold {
                    source,
                    started: Instant::now().checked_sub(held),
                });
                composer.release_dictation(source, cx);
                fake
            };
            let tapped = begin(composer, Duration::ZERO);
            assert_eq!(tapped.borrow().finishes, 0);
            let held = begin(composer, DICTATION_TAP);
            assert_eq!(held.borrow().finishes, 1);

            let tapped = begin(composer, Duration::ZERO);
            composer.press_dictation(source, cx);
            assert_eq!(tapped.borrow().finishes, 0);
            composer.release_dictation(source, cx);
            assert_eq!(tapped.borrow().finishes, 1);
        }
    });
}

#[gpui::test]
fn dictated_words_stay_apart_from_the_draft(cx: &mut TestAppContext) {
    let input = cx.new(|cx| ComposerInput::new("Draft", cx));
    input.update(cx, |input, cx| {
        input.set_text("Fix it.Thanks", cx);
        input.dictation.begin("Fix it.Thanks", 7..7);
        for text in ["Then", "Then test it."] {
            input.dictation.replace(&mut input.content, text);
        }
        assert_eq!(input.content, "Fix it. Then test it. Thanks");
    });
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
