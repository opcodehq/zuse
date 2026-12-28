//! Wrapped on screen: the story of a year with agents, one card at a time
//! over the whole window, ending in a picture to save or copy.
//!
//! The engines count and tell ([`zuse_protocol::wrapped`]); this only asks
//! them and draws what they answer.
mod card;
mod collect;

use crate::localization::message as tr;
use crate::state::EngineHandle;
use gpui::{prelude::*, *};
use std::sync::Arc;
use std::time::{Duration, Instant};
use zuse_i18n::messages::wrapped as text;
use zuse_protocol::wrapped::Story;

/// One of the user's computers.
pub struct Source {
    pub device: String,
    pub label: String,
    /// The engine to ask, absent while the computer cannot be reached.
    pub engine: Option<EngineHandle>,
}

pub enum WrappedEvent {
    Close,
}
impl EventEmitter<WrappedEvent> for Wrapped {}

enum State {
    Loading(#[allow(dead_code)] Task<()>),
    Failed(SharedString),
    Told {
        story: Story,
        picture: Option<Arc<Image>>,
    },
}

pub struct Wrapped {
    year: i32,
    sources: Arc<Vec<Source>>,
    state: State,
    /// The card shown. One past the last card is the picture.
    at: usize,
    /// What became of saving or copying the picture.
    outcome: Option<Outcome>,
    swipe: Swipe,
    focus: FocusHandle,
}

struct Outcome {
    text: SharedString,
    failed: bool,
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
            outcome: None,
            swipe: Swipe::default(),
            focus: cx.focus_handle(),
        };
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
                    Ok((story, picture)) => State::Told { story, picture },
                    Err(error) => State::Failed(error.into()),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Every card and the picture after them; 0 with nothing to tell.
    fn pages(&self) -> usize {
        match &self.state {
            State::Told { story, .. } if !story.cards.is_empty() => story.cards.len() + 1,
            _ => 0,
        }
    }

    fn turn(&mut self, turn: Turn, cx: &mut Context<Self>) {
        let at = match turn {
            Turn::Next => (self.at + 1).min(self.pages().saturating_sub(1)),
            Turn::Back => self.at.saturating_sub(1),
        };
        self.show(at, cx);
    }

    fn show(&mut self, at: usize, cx: &mut Context<Self>) {
        if at != self.at && at < self.pages() {
            self.at = at;
            self.outcome = None;
            cx.notify();
        }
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
            "end" => self.show(self.pages().saturating_sub(1), cx),
            "tab" if event.keystroke.modifiers.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn copy(&mut self, picture: &Image, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_image(picture));
        self.finish(tr(cx, text::copied), false, cx);
    }

    fn save(&mut self, picture: Arc<Image>, cx: &mut Context<Self>) {
        let folder = crate::files::download::downloads_folder();
        let name = format!("zuse-wrapped-{}.png", self.year);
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
    use super::{Swipe, Turn};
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
}
