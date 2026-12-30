//! What waits for the owner, one card at a time, right above the message box:
//! what the chat's agent needs, what it made, and the reply. The lead's reply
//! shows in grey until the owner takes it with Tab, so Enter never sends
//! words nobody looked at.
use super::{tell, waiting};
use crate::attachments::{
    AttachmentKey, AttachmentLoadGuard, AttachmentSnapshot, PreviewImage, attachment_snapshot_for,
    begin_load_for, lightbox, read_attachment_image, store_error_for, store_loaded_for,
};
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::icons;
use crate::motion;
use crate::popover;
use crate::state::AppState;
use crate::theme::Theme;
use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, Image, IntoElement, Pixels,
    Render, SharedString, Size, Stateful, Subscription, Task, Window, div, img, prelude::*, px,
};
use std::collections::HashMap;
use std::sync::Arc;
use zuse_protocol::lead::{LeadCase, LeadCommand};
use zuse_viewport::privacy::SensitiveText;

const REPLY_TEXT: f32 = 15.0;
const REPLY_LINE: f32 = 22.0;
const REPLY_PAD: f32 = 15.0;
/// The part of the card a reply or a picture may take.
const REPLY_SHARE: f32 = 0.86;
const PICTURE_SHARE: f32 = 0.85;
const CARD_PAD: f32 = 20.0;
const CARD_RADIUS: f32 = 24.0;
const PICTURE_RADIUS: f32 = 14.0;
/// How far the next cards show behind the first.
const PEEK: f32 = 10.0;

pub(crate) enum LeadDeckEvent {
    OpenChat(String),
}

pub(crate) struct LeadDeck {
    state: Entity<AppState>,
    reply: Entity<ComposerInput>,
    /// The case on top, and which of its pictures.
    case: Option<String>,
    picture: usize,
    /// The next card takes the caret only when the owner moved on themselves.
    /// If a card goes away while they type, the rest of their words must not
    /// land in another chat's reply. The first one leaves it where it is.
    follow: bool,
    /// The width the composer gives the card.
    width: f32,
    open: Option<PreviewImage>,
    open_focus: FocusHandle,
    loads: HashMap<AttachmentKey, Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<LeadDeckEvent> for LeadDeck {}

impl Focusable for LeadDeck {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.reply.focus_handle(cx)
    }
}

impl LeadDeck {
    pub(crate) fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let reply = cx.new(|cx| {
            ComposerInput::new("What do you think?", cx)
                .with_text_metrics(REPLY_TEXT, REPLY_LINE)
                .on_solid()
        });
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&reply, |_, _, cx| cx.notify()),
            cx.subscribe(&reply, |this, reply, event, cx| match event {
                ComposerInputEvent::Submitted | ComposerInputEvent::ModifiedSubmitted => {
                    let text = reply.read(cx).text().to_owned();
                    this.send(text, cx);
                }
                ComposerInputEvent::PromptSuggestionAccept => this.take(cx),
                _ => {}
            }),
        ];
        Self {
            state,
            reply,
            case: None,
            picture: 0,
            follow: false,
            width: 0.0,
            open: None,
            open_focus: cx.focus_handle(),
            loads: HashMap::new(),
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    fn cases(&self, cx: &gpui::App) -> Vec<LeadCase> {
        super::open_in(self.state.read(cx))
            .map(waiting)
            .unwrap_or_default()
    }

    /// Whether a card waits in the open conversation.
    pub(crate) fn has_cards(&self, cx: &gpui::App) -> bool {
        super::open_in(self.state.read(cx))
            .and_then(|intern| intern.lead.as_ref())
            .is_some_and(|lead| !lead.cases.is_empty())
    }

    /// With versions to choose from, the reply picks the one on show.
    fn suggestion(&self, case: &LeadCase) -> String {
        case.images
            .get(self.picture)
            .and_then(|image| image.reply.clone())
            .unwrap_or_else(|| case.reply.clone())
    }

    fn on_top(&self, cx: &gpui::App) -> Option<LeadCase> {
        let cases = self.cases(cx);
        let at = cases
            .iter()
            .position(|case| Some(&case.id) == self.case.as_ref())
            .unwrap_or(0);
        cases.into_iter().nth(at)
    }

    fn take(&mut self, cx: &mut Context<Self>) {
        if let Some(case) = self.on_top(cx) {
            let text = self.suggestion(&case);
            self.reply.update(cx, |reply, cx| reply.set_text(text, cx));
        }
    }

    pub(crate) fn take_from_outside(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let reply = self.reply.focus_handle(cx);
        if !self.has_cards(cx) || reply.is_focused(window) {
            return false;
        }
        if self.reply.read(cx).is_empty() {
            self.take(cx);
        }
        window.focus(&reply, cx);
        true
    }

    fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_owned();
        let Some(case) = self.on_top(cx).filter(|_| !text.is_empty()) else {
            return;
        };
        self.decide(
            LeadCommand::Send {
                case_id: case.id,
                text,
            },
            cx,
        );
    }

    fn decide(&mut self, lead: LeadCommand, cx: &mut Context<Self>) {
        self.follow = true;
        let answer = tell(&self.state.clone(), lead, cx);
        cx.spawn(async move |_, cx| {
            if let Err(error) = answer.await {
                cx.update(|cx| crate::toast::error(cx, error));
            }
        })
        .detach();
        cx.notify();
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let cases = self.cases(cx);
        let Some(at) = cases
            .iter()
            .position(|case| Some(&case.id) == self.case.as_ref())
        else {
            return;
        };
        let next = (at as isize + by).rem_euclid(cases.len() as isize) as usize;
        self.follow = true;
        self.show(&cases[next], window, cx);
    }

    fn show(&mut self, case: &LeadCase, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.case.replace(case.id.clone()).is_none();
        self.picture = 0;
        self.reply.update(cx, |reply, cx| reply.set_text("", cx));
        if std::mem::take(&mut self.follow) {
            window.focus(&self.reply.focus_handle(cx), cx);
        } else if !first && self.reply.focus_handle(cx).is_focused(window) {
            window.blur();
        }
        cx.notify();
    }

    fn show_picture(
        &mut self,
        case: &LeadCase,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A reply taken for the last picture isn't one for this.
        if self.reply.read(cx).text() == self.suggestion(case) {
            self.reply.update(cx, |reply, cx| reply.set_text("", cx));
        }
        self.picture = at;
        window.focus(&self.reply.focus_handle(cx), cx);
        cx.notify();
    }

    fn picture(&mut self, path: &str, cx: &mut Context<Self>) -> AttachmentSnapshot {
        let state = self.state.read(cx);
        let (Some(device), Some(engine)) = (state.local_device_id.clone(), state.engine().cloned())
        else {
            return AttachmentSnapshot::Loading;
        };
        let key = AttachmentKey::new(&device, path, None);
        if begin_load_for(&key) {
            let (claim, path, done) = (
                AttachmentLoadGuard(key.clone()),
                path.to_owned(),
                key.clone(),
            );
            let task = cx.spawn(async move |this, cx| {
                let _claim = claim;
                match read_attachment_image(&engine, cx.background_executor(), None, &path, None)
                    .await
                {
                    Some(loaded) => store_loaded_for(&done, loaded.name.into(), loaded.image),
                    None => store_error_for(&done),
                }
                let _ = this.update(cx, |this, cx| {
                    this.loads.remove(&done);
                    cx.notify();
                });
            });
            self.loads.insert(key.clone(), task);
        }
        attachment_snapshot_for(&key)
    }

    fn render_header(
        &self,
        case: &LeadCase,
        at: usize,
        count: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.state.read(cx);
        let chat = state.chats.iter().find(|chat| chat.id == case.chat_id);
        let harness = chat
            .and_then(|chat| chat.config.as_ref())
            .map(|config| config.harness);
        let (glyph, tint) = harness.map_or((icons::CHAT_ROUND_LINE, None), |harness| {
            crate::pickers::harness_brand_icon(harness)
        });
        let project = chat
            .and_then(|chat| chat.space_id.as_deref())
            .and_then(|id| state.spaces.iter().find(|space| space.id == id))
            .map(|space| {
                space.name.clone().unwrap_or_else(|| {
                    std::path::Path::new(&space.path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
            });
        let seconds = (chrono::Utc::now().timestamp_millis() - case.stopped_at) / 1000;
        let age = match crate::pull_request_card::age_of(seconds) {
            age if age == "now" => "just now".into(),
            age => format!("{age} ago"),
        };
        let line = match project {
            Some(project) => format!("{project} · stopped {age}"),
            None => format!("Stopped {age}"),
        };
        let open = case.chat_id.clone();
        let hover = theme.element_hover;
        let title = div()
            .id("lead-chat")
            .debug_selector(|| "lead-chat".into())
            .role(gpui::Role::Button)
            .aria_label(format!("Open {}", case.title))
            .ml(px(-8.0))
            .my(px(-6.0))
            .py(px(6.0))
            .pl(px(8.0))
            .pr(px(12.0))
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(11.0))
            .rounded(px(12.0))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(
                cx.listener(move |_, _, _, cx| cx.emit(LeadDeckEvent::OpenChat(open.clone()))),
            )
            .child(
                div()
                    .flex_none()
                    .size(px(34.0))
                    .rounded(px(10.0))
                    .bg(theme.text.opacity(0.07))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        icons::icon(glyph)
                            .size(px(18.0))
                            .text_color(tint.unwrap_or(theme.text)),
                    ),
            )
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .line_height(px(18.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_strong)
                            .child(SensitiveText::new(case.title.clone())),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(line),
                    ),
            );
        let arrow = |id: &'static str, glyph, label: &'static str| {
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label)
                .size(px(26.0))
                .rounded(px(8.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(
                    icons::icon(glyph)
                        .size(px(12.0))
                        .text_color(theme.text_muted),
                )
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(title)
            .child(div().flex_1())
            .when(count > 1, |header| {
                header.child(
                    div()
                        .flex_none()
                        .mr(px(-6.0))
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .text_size(px(13.0))
                        .text_color(theme.text_muted)
                        .child(
                            arrow("lead-previous", icons::ALT_ARROW_LEFT, "Previous chat")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.step(-1, window, cx)),
                                ),
                        )
                        .child(format!("{} of {count}", at + 1))
                        .child(
                            arrow("lead-next", icons::ALT_ARROW_RIGHT, "Next chat").on_click(
                                cx.listener(|this, _, window, cx| this.step(1, window, cx)),
                            ),
                        ),
                )
            })
            .into_any_element()
    }

    /// A pile with the picture on show on top and its neighbours peeking out
    /// at the sides. The top one opens full size; a neighbour or a name brings
    /// that one to the top.
    fn render_pictures(
        &mut self,
        case: &LeadCase,
        inner: f32,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = case.images.len();
        let shown = self.picture.min(count - 1);
        // As tall as the window leaves once the rest of the card has its place.
        let tallest = (f32::from(window.viewport_size().height) - 470.0).clamp(160.0, 560.0);
        let widest = inner * PICTURE_SHARE;
        let mut layers: Vec<(isize, usize, Stateful<gpui::Div>, f32)> = vec![];
        for (at, image) in case.images.iter().enumerate() {
            let half = (count as isize - 1) / 2;
            let away = (at as isize - shown as isize + half + count as isize)
                .rem_euclid(count as isize)
                - half;
            if away.abs() > 1 {
                continue;
            }
            let picture = self.picture(&image.path, cx);
            let loaded = match &picture {
                AttachmentSnapshot::Loaded(loaded) => {
                    natural_size(&loaded.image, window, cx).map(|size| (loaded.image.clone(), size))
                }
                _ => None,
            };
            let scale = if away == 0 { 1.0 } else { 0.9 };
            let (width, height) = loaded.as_ref().map_or((360.0, 200.0), |(_, size)| {
                let (w, h) = (
                    f32::from(size.width).max(1.0),
                    f32::from(size.height).max(1.0),
                );
                let fit = (widest / w).min(tallest / h).min(1.0);
                (w * fit, h * fit)
            });
            let (width, height) = (width.min(widest) * scale, height * scale);
            let failed = matches!(picture, AttachmentSnapshot::Error { .. });
            let label = if away == 0 {
                format!("Open {}", image.name)
            } else {
                format!("Show {}", image.name)
            };
            let content = match &loaded {
                Some((image, _)) => img(image.clone())
                    .size_full()
                    .rounded(px(PICTURE_RADIUS))
                    .object_fit(gpui::ObjectFit::Contain)
                    .into_any_element(),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.0))
                    .text_color(theme.text_muted)
                    .child(if failed {
                        "This picture couldn't be loaded"
                    } else {
                        "Loading picture…"
                    })
                    .into_any_element(),
            };
            let press = {
                let case = case.clone();
                let preview = loaded
                    .as_ref()
                    .map(|(picture, _)| PreviewImage::new(image.name.clone(), picture.clone()));
                cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window, cx| {
                    if away != 0 {
                        this.show_picture(&case, at, window, cx);
                    } else if let Some(preview) = &preview {
                        this.open = Some(preview.clone());
                        window.focus(&this.open_focus, cx);
                        cx.notify();
                    }
                })
            };
            let layer = div()
                .id(("lead-picture", at))
                .debug_selector(move || format!("lead-picture-{at}"))
                .role(gpui::Role::Button)
                .aria_label(label)
                .absolute()
                .left(px((inner - width) / 2.0 + away as f32 * inner * 0.1))
                .w(px(width))
                .h(px(height))
                .rounded(px(PICTURE_RADIUS))
                // A press on one never reaches the ones behind it.
                .occlude()
                .bg(theme.surface_card)
                .border_1()
                .border_color(theme.border)
                .shadow_lg()
                .cursor_pointer()
                .on_click(press)
                .child(content)
                .when(away != 0, |layer| {
                    layer.child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(PICTURE_RADIUS))
                            .bg(gpui::black().opacity(0.38)),
                    )
                });
            layers.push((away, at, layer, height));
        }
        let height = layers.iter().map(|(_, _, _, h)| *h).fold(0.0, f32::max);
        // The one on show is painted last, over its neighbours.
        layers.sort_by_key(|(away, at, _, _)| (std::cmp::Reverse(away.abs()), *at));
        let pile = div().relative().w_full().h(px(height)).children(
            layers
                .into_iter()
                .map(|(_, _, layer, h)| layer.top(px((height - h) / 2.0))),
        );
        let names = (count > 1).then(|| {
            div()
                .mt(px(12.0))
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(px(2.0))
                .children(case.images.iter().enumerate().map(|(at, image)| {
                    let case = case.clone();
                    let on = at == shown;
                    let strong = theme.text;
                    div()
                        .id(("lead-name", at))
                        .debug_selector(move || format!("lead-name-{at}"))
                        .role(gpui::Role::Button)
                        .aria_label(image.name.clone())
                        .aria_selected(on)
                        .h(px(26.0))
                        .px(px(10.0))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .text_color(if on {
                            theme.text_strong
                        } else {
                            theme.text_muted
                        })
                        .when(on, |name| name.bg(theme.text.opacity(0.09)))
                        .hover(move |style| style.text_color(strong))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_picture(&case, at, window, cx)
                        }))
                        .child(image.name.clone())
                }))
        });
        div()
            .mt(px(14.0))
            .child(pile)
            .children(names)
            .into_any_element()
    }

    fn render_reply(
        &self,
        suggestion: &str,
        inner: f32,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let input = self.reply.read(cx);
        let shown = if input.is_empty() {
            suggestion
        } else {
            input.text()
        };
        let most = inner * REPLY_SHARE;
        let width = (text_width(shown, theme, window) + 2.0 * REPLY_PAD + 4.0).clamp(120.0, most);
        let height = input
            .measured_content_height()
            .clamp(REPLY_LINE, 9.0 * REPLY_LINE);
        div()
            .flex()
            .justify_end()
            .child(
                div()
                    .id("lead-reply")
                    .debug_selector(|| "lead-reply".into())
                    .w(px(width))
                    .px(px(REPLY_PAD))
                    .py(px(9.0))
                    .rounded(px(18.0))
                    .rounded_br(px(6.0))
                    .bg(theme.solid)
                    .cursor_text()
                    .on_click(cx.listener(|this, _, window, cx| {
                        window.focus(&this.reply.focus_handle(cx), cx)
                    }))
                    .child(div().h(px(height)).child(self.reply.clone())),
            )
            .into_any_element()
    }

    fn render_footer(&self, case: &LeadCase, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let empty = self.reply.read(cx).is_empty();
        let suggestion = self.suggestion(case);
        let hint = |cap: &'static str, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(popover::key_cap(theme).child(cap))
                .child(label)
        };
        let hint = if !empty {
            Some(hint("Enter", "to send").into_any_element())
        } else if !suggestion.is_empty() {
            Some(
                hint("Tab", "to use this reply")
                    .id("lead-take")
                    .debug_selector(|| "lead-take".into())
                    .role(gpui::Role::Button)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.take(cx);
                        window.focus(&this.reply.focus_handle(cx), cx);
                    }))
                    .into_any_element(),
            )
        } else {
            None
        };
        let hover = theme.element_hover;
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(gpui::Role::Button)
                .aria_label(label)
                .tab_index(0)
                .h(px(34.0))
                .px(px(14.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .rounded_full()
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(|style| style.border_color(theme.text_strong))
                .cursor_pointer()
                .text_size(px(14.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(label)
        };
        let skip = case.id.clone();
        let sendable = !empty || !suggestion.is_empty();
        div()
            .mt(px(14.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .children(hint)
            .child(div().flex_1())
            .child(
                button("lead-skip", "Skip")
                    .text_color(theme.text_muted)
                    .hover(move |style| style.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let case_id = skip.clone();
                        this.decide(LeadCommand::Skip { case_id }, cx)
                    })),
            )
            .child(
                button("lead-send", "Send")
                    .bg(popover::action_fill(theme))
                    .text_color(popover::action_text(theme))
                    .hover(|style| style.opacity(0.9))
                    .when(!sendable, |send| send.opacity(0.4))
                    .child(
                        icons::icon(icons::ARROW_UP)
                            .size(px(14.0))
                            .text_color(popover::action_text(theme)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let typed = this.reply.read(cx).text().to_owned();
                        let text = if typed.trim().is_empty() {
                            suggestion.clone()
                        } else {
                            typed
                        };
                        this.send(text, cx)
                    })),
            )
            .into_any_element()
    }
}

/// How wide `text` is before it wraps: the bubble hugs its longest line.
fn text_width(text: &str, theme: &Theme, window: &Window) -> f32 {
    let size = crate::typography::ui_rems(REPLY_TEXT).to_pixels(window.rem_size());
    text.lines()
        .map(|line| {
            let run = gpui::TextRun {
                len: line.len(),
                font: gpui::font(theme.font_sans.clone()),
                color: theme.text,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(line.to_owned().into(), size, &[run], None);
            f32::from(line.width)
        })
        .fold(0.0, f32::max)
}

fn natural_size(
    image: &Arc<Image>,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Option<Size<Pixels>> {
    let image = image.clone().use_render_image(window, cx)?;
    let size = image.size(0);
    Some(gpui::size(
        px(size.width.0 as f32),
        px(size.height.0 as f32),
    ))
}

impl Render for LeadDeck {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cases = self.cases(cx);
        let Some(at) = cases
            .iter()
            .position(|case| Some(&case.id) == self.case.as_ref())
            .or_else(|| (!cases.is_empty()).then_some(0))
        else {
            self.case = None;
            self.follow = false;
            self.open = None;
            return div();
        };
        let case = cases[at].clone();
        if self.case.as_ref() != Some(&case.id) {
            self.show(&case, window, cx);
        }
        let suggestion: SharedString = self.suggestion(&case).into();
        self.reply.update(cx, |reply, cx| {
            reply.set_prompt_suggestion((!suggestion.is_empty()).then_some(suggestion.clone()), cx)
        });
        let theme = Theme::of(cx).clone();
        let inner = (self.width - 2.0 * CARD_PAD).max(200.0);
        let behind = (cases.len() - 1).min(2);
        let header = self.render_header(&case, at, cases.len(), &theme, cx);
        let pictures = (!case.images.is_empty())
            .then(|| self.render_pictures(&case, inner, &theme, window, cx));
        let card = div()
            .id("lead-card")
            .debug_selector(|| "lead-card".into())
            .role(gpui::Role::Article)
            .aria_label(case.title.clone())
            .relative()
            .flex()
            .flex_col()
            .pt(px(18.0))
            .px(px(CARD_PAD))
            .pb(px(16.0))
            .rounded(px(CARD_RADIUS))
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .child(header)
            .children(pictures)
            .child(
                div()
                    .mt(px(14.0))
                    .mb(px(16.0))
                    .text_size(px(15.0))
                    .line_height(px(23.0))
                    .text_color(theme.text)
                    .child(SensitiveText::new(case.ask.clone())),
            )
            .child(self.render_reply(&suggestion, inner, &theme, window, cx))
            .child(self.render_footer(&case, &theme, cx));
        let weak = cx.weak_entity();
        let open = self.open.clone().map(|preview| {
            lightbox(
                window,
                &preview,
                &self.open_focus,
                move |window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.open = None;
                        window.focus(&this.reply.focus_handle(cx), cx);
                        cx.notify();
                    });
                },
                cx,
            )
        });
        let back = |depth: usize| {
            div()
                .absolute()
                .top(px(PEEK * (behind - depth) as f32))
                .left(px(20.0 * depth as f32))
                .right(px(20.0 * depth as f32))
                .h(px(60.0))
                .rounded(px(22.0))
                .bg(theme
                    .surface_raised
                    .opacity(if depth == 1 { 0.7 } else { 0.45 }))
                .border_1()
                .border_color(theme.border)
        };
        div()
            .relative()
            .w_full()
            .pt(px(PEEK * behind as f32))
            .children((1..=behind).rev().map(back))
            .child(motion::fade_quick(
                SharedString::from(format!("lead-card-{}", case.id)),
                card,
            ))
            .children(open)
    }
}
