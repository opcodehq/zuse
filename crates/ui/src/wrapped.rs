//! Wrapped on screen: the story of a year with agents, a deck of posters over
//! the whole window, each of them ready to post, copy or save.
//!
//! The engines count, tell and draw ([`zuse_protocol::wrapped`]); this only
//! asks them and shows the cards they answer with.
mod collect;
mod deck;

use crate::localization::message as tr;
use crate::state::Controller;
use gpui::{prelude::*, *};
use std::sync::Arc;
use std::time::{Duration, Instant};
use zuse_i18n::messages::wrapped as text;

/// One of the user's computers.
pub struct Source {
    pub device: String,
    pub label: String,
    /// Where to ask, absent while the computer cannot be reached.
    pub controller: Option<Controller>,
}

pub enum WrappedEvent {
    Close,
}
impl EventEmitter<WrappedEvent> for Wrapped {}

enum State {
    Loading(#[allow(dead_code)] Task<()>),
    Failed(SharedString),
    Told(Told),
}

struct Told {
    /// Empty when there is too little to tell.
    cards: Arc<[Poster]>,
    missing: String,
    notes: Vec<String>,
    /// What to say when posting a card.
    post: String,
}

struct Poster {
    name: String,
    /// The colour that goes around it.
    tint: u32,
    alt: SharedString,
    image: Arc<Image>,
}

pub struct Wrapped {
    year: i32,
    sources: Arc<Vec<Source>>,
    state: State,
    /// The card in the middle.
    at: usize,
    slide: Slide,
    /// What became of posting, saving or copying the card.
    outcome: Option<Outcome>,
    /// Whether how it counts is spelled out below the card.
    explained: bool,
    swipe: Swipe,
    focus: FocusHandle,
}

struct Outcome {
    text: SharedString,
    failed: bool,
}

/// The deck on its way to the card in the middle.
#[derive(Clone, Copy)]
struct Slide {
    /// Where it was when it set off, in cards.
    from: f32,
    since: Instant,
    /// Tells one slide from the next.
    count: usize,
}

impl Slide {
    const TIME: Duration = Duration::from_millis(520);

    fn position(&self, to: usize, now: Instant) -> f32 {
        let run = now.duration_since(self.since).as_secs_f32() / Self::TIME.as_secs_f32();
        self.after(to, run.min(1.))
    }

    /// Fast at first, then a long, quiet stop. `run` is from 0 to 1.
    fn after(&self, to: usize, run: f32) -> f32 {
        let settled = 1. - (1. - run).powi(4);
        self.from + (to as f32 - self.from) * settled
    }
}

/// A sideways scroll, counted once however long it runs.
#[derive(Default)]
struct Swipe {
    travelled: f32,
    turned: bool,
    last: Option<Instant>,
}

impl Swipe {
    const DISTANCE: f32 = 60.;
    const PAUSE: Duration = Duration::from_millis(180);

    /// Which way to turn, if this movement completes a swipe.
    fn moved(&mut self, x: f32, now: Instant) -> Option<Turn> {
        if self
            .last
            .is_none_or(|last| now.duration_since(last) > Self::PAUSE)
        {
            *self = Self::default();
        }
        self.last = Some(now);
        self.travelled += x;
        if self.turned || self.travelled.abs() < Self::DISTANCE {
            return None;
        }
        self.turned = true;
        Some(if self.travelled < 0. {
            Turn::Next
        } else {
            Turn::Back
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    Next,
    Back,
}

impl Wrapped {
    /// `sources` starts with this computer.
    pub fn new(year: i32, sources: Vec<Source>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            year,
            sources: Arc::new(sources),
            state: State::Failed(SharedString::default()),
            at: 0,
            slide: Slide {
                from: 0.,
                since: Instant::now(),
                count: 0,
            },
            outcome: None,
            explained: false,
            swipe: Swipe::default(),
            focus: cx.focus_handle(),
        };
        // Decoded, the cards take some 70 MB.
        cx.on_release(|this, cx| {
            for card in this.cards() {
                ImageSource::Image(card.image.clone()).evict(None, cx);
            }
        })
        .detach();
        this.load(cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let locale = crate::localization::localizer(cx).locale();
        let told =
            gpui_tokio::Tokio::spawn(cx, collect::story(self.year, self.sources.clone(), locale));
        self.state = State::Loading(cx.spawn(async move |this, cx| {
            let told = told.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.state = match told {
                    Ok(told) => State::Told(told),
                    Err(error) => State::Failed(error.into()),
                };
                // The first card comes in from the side.
                this.set_off(-1.);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn cards(&self) -> &[Poster] {
        match &self.state {
            State::Told(told) => &told.cards,
            _ => &[],
        }
    }

    fn turn(&mut self, turn: Turn, cx: &mut Context<Self>) {
        let at = match turn {
            Turn::Next => self.at + 1,
            Turn::Back => self.at.saturating_sub(1),
        };
        self.show(at, cx);
    }

    fn show(&mut self, at: usize, cx: &mut Context<Self>) {
        if at != self.at && at < self.cards().len() {
            self.set_off(self.slide.position(self.at, Instant::now()));
            self.at = at;
            self.outcome = None;
            cx.notify();
        }
    }

    fn set_off(&mut self, from: f32) {
        self.slide = Slide {
            from,
            since: Instant::now(),
            count: self.slide.count + 1,
        };
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A focused button answers Enter and Space itself.
        let on_story = self.focus.is_focused(window);
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(WrappedEvent::Close),
            "right" | "down" | "pagedown" => self.turn(Turn::Next, cx),
            "left" | "up" | "pageup" => self.turn(Turn::Back, cx),
            "space" | "enter" if on_story => self.turn(Turn::Next, cx),
            "home" => self.show(0, cx),
            "end" => self.show(self.cards().len().saturating_sub(1), cx),
            "tab" if event.keystroke.modifiers.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// A post cannot be given a picture, so it waits in the clipboard.
    fn post(&mut self, cx: &mut Context<Self>) {
        let State::Told(told) = &self.state else {
            return;
        };
        let words: String = url::form_urlencoded::byte_serialize(told.post.as_bytes()).collect();
        if self.put_in_clipboard(cx) {
            cx.open_url(&format!("https://x.com/intent/post?text={words}"));
            self.finish(tr(cx, text::post_ready), false, cx);
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if self.put_in_clipboard(cx) {
            self.finish(tr(cx, text::copied), false, cx);
        }
    }

    fn put_in_clipboard(&self, cx: &mut Context<Self>) -> bool {
        let Some(card) = self.cards().get(self.at) else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_image(&card.image));
        true
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.cards().get(self.at) else {
            return;
        };
        let picture = card.image.clone();
        let folder = crate::files::download::downloads_folder();
        let name = format!("zuse-wrapped-{}-{}.png", self.year, card.name);
        let destination = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |this, cx| {
            let saved = match destination.await {
                Ok(Ok(Some(path))) => {
                    let write = async move { std::fs::write(path, &picture.bytes) };
                    cx.background_executor().spawn(write).await.is_ok()
                }
                Ok(Err(_)) => false,
                // Closed without choosing a place.
                Ok(Ok(None)) | Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| {
                let message = if saved {
                    text::saved
                } else {
                    text::save_failed
                };
                this.finish(tr(cx, message), !saved, cx);
            });
        })
        .detach();
    }

    fn finish(&mut self, text: String, failed: bool, cx: &mut Context<Self>) {
        self.outcome = Some(Outcome {
            text: text.into(),
            failed,
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Slide, Swipe, Turn};
    use std::time::{Duration, Instant};

    #[test]
    fn one_swipe_turns_one_card_however_far_it_runs() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut swipe = Swipe::default();
        assert_eq!(swipe.moved(-40., at(0)), None);
        assert_eq!(swipe.moved(-40., at(16)), Some(Turn::Next));
        assert_eq!(swipe.moved(-400., at(32)), None);
        // After a pause the next one counts again, the other way too.
        assert_eq!(swipe.moved(80., at(400)), Some(Turn::Back));
    }

    #[test]
    fn a_slide_ends_on_its_card_and_can_be_turned_back_halfway() {
        let start = Instant::now();
        let slide = Slide {
            from: 0.,
            since: start,
            count: 0,
        };
        let halfway = slide.position(1, start + Slide::TIME / 4);
        assert!(halfway > 0. && halfway < 1.);
        assert_eq!(slide.position(1, start + Slide::TIME * 2), 1.);
        let back = Slide {
            from: halfway,
            ..slide
        };
        assert_eq!(back.position(0, start), halfway);
    }
}
