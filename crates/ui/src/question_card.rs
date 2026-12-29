//! The agent's question card, from open to answered, as one module.
//!
//! An open question shows in the composer: in a chat as the tray docked on
//! the composer, in an Intern as the inline card above it. Either way it is the
//! question, then its options as rows with a key badge. Once answered, the
//! transcript keeps one answered card for both: the question muted, and the
//! answer as the one row left under it, its badge filled. Answering moves
//! between the two in place ([`AnswerMorph`]): the unchosen rows collapse and
//! fade, the question fades to muted, the chosen row stays where it was and
//! becomes the answer line (a typed answer opens as that line instead), and
//! the card settles where the transcript row lands.
//!
//! Every look is a [`Look`]: the open tray, the inline card and the answered
//! card each have one, and the move draws [`Look::lerp`] between the open one
//! and the answered one from the same pieces ([`badge`], [`option_row`],
//! [`prompt`], [`card_frame`]) the open cards draw with. So the move's first
//! frame is the open card and its last frame is [`answered_card`].
//!
//! The card lands exactly where the transcript will keep it. From the click,
//! the transcript lays out the answered row unpainted ([`reserved_card`],
//! fed by [`AnswerInFlight`]) and reports where its card sits
//! ([`AnswerSlot`]). The composer draws the moving card over the window from
//! the open card's place into that slot, position, width and look in one
//! move ([`AnswerMorph::frame`]), and holds it there until the transcript
//! paints the row. The row was already laid out, so nothing moves then: a
//! short chat's top-aligned row and a long chat's pinned bottom row alike.
//!
//! Exactly one card shows at any time. The composer holds the answered card
//! from the click until the transcript has the question resolved
//! ([`AnswerMorph::stage`]); the answer is only delivered once the move has
//! finished ([`AnswerMorph::delivery_delay`]), so the transcript cannot paint
//! it while the composer still moves it; and the transcript never paints the
//! question the composer is serving (`row_model::hide_open_question`).

use std::time::{Duration, Instant};

use std::sync::Arc;

use gpui::{
    AnyElement, Bounds, Div, FontWeight, Global, Hsla, Pixels, Point, SharedString, div,
    prelude::*, px,
};
use zuse_doc::SessionMessageEntry;
use zuse_protocol::view::single_line;
use zuse_protocol::{UserInputAnswer, UserInputQuestion};
use zuse_viewport::privacy::SensitiveText;

use crate::attachments::{self, UserImageAttachment};
use crate::composer::answer_files::AnswerUpload;
use crate::motion::{self, MotionSpec};
use crate::theme::Theme;

/// The answer's in-place move: short, settling fast.
pub(crate) const MORPH: MotionSpec = MotionSpec::new(260, motion::EASE_OUT_QUINT);

/// Between the open tray's option rows.
pub(crate) const TRAY_ROW_GAP: f32 = 2.;
/// The open tray's options scroll past this height.
pub(crate) const OPTIONS_MAX_H: f32 = 240.;
const PROMPT_MAX_H: f32 = 220.;
/// The tray's eyebrow and multiple-choice hint: a 16px line and a 4px gap.
pub(crate) const NOTE_LINE: f32 = 16.;
pub(crate) const NOTE_GAP: f32 = 4.;
/// An answered question entering the card above the one that was open: its
/// question line, gap, answer row and the gap below. Wrapped text settles at
/// the end.
const PAIR_H: f32 = 21. + 10. + 24. + 10.;
/// An answer's files entering with it: the gap and one row of tiles.
const FILES_H: f32 = 10. + crate::composer::STRIP_THUMB;

/// How option keys read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keys {
    /// 1, 2, 3: the tray, whose number keys pick.
    Numbers,
    /// A, B, C.
    Letters,
}

impl Keys {
    fn glyph(self, index: usize) -> String {
        match self {
            Keys::Letters if index < 26 => char::from(b'A' + index as u8).to_string(),
            _ => (index + 1).to_string(),
        }
    }
}

/// Everything that differs between the open tray, the inline Intern card and
/// the answered card. The move interpolates between two of them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Look {
    pub fill: Hsla,
    pub border: Hsla,
    pub pad_x: f32,
    pub pad_top: f32,
    pub pad_bottom: f32,
    pub radius_top: f32,
    pub radius_bottom: f32,
    /// The question's left inset from the card padding.
    pub text_inset: f32,
    pub question_size: f32,
    pub question_line: f32,
    pub question_color: Hsla,
    pub question_weight: FontWeight,
    /// Between the question and the first row, and between answered
    /// questions.
    pub section_gap: f32,
    /// Between option rows.
    pub row_gap: f32,
    pub row_px: f32,
    pub row_py: f32,
    pub row_min_h: f32,
    pub row_radius: f32,
    pub badge_size: f32,
    pub badge_radius: f32,
    pub badge_text: f32,
    pub badge_fill: Hsla,
    pub badge_ink: Hsla,
    /// A picked option's badge: its fill, its ink, and whether it shows a
    /// check instead of its key.
    pub picked_fill: Hsla,
    pub picked_ink: Hsla,
    pub picked_check: bool,
    pub label_size: f32,
    pub label_line: f32,
    pub label_color: Hsla,
    pub keys: Keys,
}

impl Look {
    /// The open question in a chat: a tray docked on the composer, running
    /// `tuck` under its top edge.
    pub(crate) fn tray(tuck: f32, theme: &Theme) -> Self {
        let accent = crate::popover::action_fill(theme);
        Self {
            fill: crate::composer::context_tray_fill(theme),
            border: gpui::transparent_black(),
            pad_x: 12.,
            pad_top: 12.,
            pad_bottom: 10. + tuck,
            radius_top: crate::composer::COMPOSER_RADIUS,
            radius_bottom: 0.,
            text_inset: 10.,
            question_size: 14.,
            question_line: 21.,
            question_color: theme.text_strong,
            question_weight: FontWeight::MEDIUM,
            section_gap: 10.,
            row_gap: TRAY_ROW_GAP,
            row_px: 10.,
            row_py: 8.,
            row_min_h: 36.,
            row_radius: 10.,
            badge_size: 20.,
            badge_radius: 6.,
            badge_text: 11.,
            badge_fill: gpui::transparent_black(),
            badge_ink: theme.text_faint,
            picked_fill: accent,
            picked_ink: crate::popover::action_text(theme),
            picked_check: true,
            label_size: 13.,
            label_line: 19.,
            label_color: theme.text,
            keys: Keys::Numbers,
        }
    }

    /// The open question in an Intern: the inline card above the composer.
    pub(crate) fn inline(theme: &Theme) -> Self {
        Self {
            fill: theme.user_bubble_fill(),
            border: gpui::transparent_black(),
            pad_x: 12.,
            pad_top: 12.,
            pad_bottom: 12.,
            radius_top: crate::transcript::INTERN_BUBBLE_RADIUS,
            radius_bottom: crate::transcript::INTERN_BUBBLE_RADIUS,
            text_inset: 0.,
            question_size: 14.,
            question_line: 20.,
            question_color: theme.text,
            question_weight: FontWeight::SEMIBOLD,
            section_gap: 9.,
            row_gap: 9.,
            row_px: 0.,
            row_py: 4.,
            row_min_h: 0.,
            row_radius: 8.,
            badge_size: 24.,
            badge_radius: 12.,
            badge_text: 12.,
            badge_fill: theme.muted_fill(),
            badge_ink: theme.text_muted,
            picked_fill: theme.text_strong,
            picked_ink: theme.surface_card,
            picked_check: false,
            label_size: 14.,
            label_line: 20.,
            label_color: theme.text,
            keys: Keys::Letters,
        }
    }

    /// The answered card the transcript keeps, chats and Interns alike.
    pub(crate) fn answered(theme: &Theme) -> Self {
        let accent = crate::popover::action_fill(theme);
        let on_accent = crate::popover::action_text(theme);
        Self {
            fill: theme.user_bubble_fill(),
            border: gpui::transparent_black(),
            pad_x: 14.,
            pad_top: 12.,
            pad_bottom: 12.,
            radius_top: crate::transcript::INTERN_BUBBLE_RADIUS,
            radius_bottom: crate::transcript::INTERN_BUBBLE_RADIUS,
            text_inset: 0.,
            question_size: 14.,
            question_line: 21.,
            question_color: theme.text_muted,
            question_weight: FontWeight::MEDIUM,
            section_gap: 10.,
            row_gap: 2.,
            row_px: 0.,
            row_py: 2.,
            row_min_h: 0.,
            row_radius: 8.,
            badge_size: 20.,
            badge_radius: 6.,
            badge_text: 11.,
            badge_fill: accent,
            badge_ink: on_accent,
            picked_fill: accent,
            picked_ink: on_accent,
            picked_check: false,
            label_size: 14.,
            label_line: 20.,
            label_color: theme.text,
            keys: Keys::Letters,
        }
    }

    /// `self` at 0, `to` at 1. Weights and keys switch halfway.
    pub(crate) fn lerp(&self, to: &Look, t: f32) -> Look {
        let n = |a: f32, b: f32| motion::lerp(a, b, t);
        let c = |a: Hsla, b: Hsla| motion::mix(a, b, t);
        let half = t >= 0.5;
        Look {
            fill: c(self.fill, to.fill),
            border: c(self.border, to.border),
            pad_x: n(self.pad_x, to.pad_x),
            pad_top: n(self.pad_top, to.pad_top),
            pad_bottom: n(self.pad_bottom, to.pad_bottom),
            radius_top: n(self.radius_top, to.radius_top),
            radius_bottom: n(self.radius_bottom, to.radius_bottom),
            text_inset: n(self.text_inset, to.text_inset),
            question_size: n(self.question_size, to.question_size),
            question_line: n(self.question_line, to.question_line),
            question_color: c(self.question_color, to.question_color),
            question_weight: if half {
                to.question_weight
            } else {
                self.question_weight
            },
            section_gap: n(self.section_gap, to.section_gap),
            row_gap: n(self.row_gap, to.row_gap),
            row_px: n(self.row_px, to.row_px),
            row_py: n(self.row_py, to.row_py),
            row_min_h: n(self.row_min_h, to.row_min_h),
            row_radius: n(self.row_radius, to.row_radius),
            badge_size: n(self.badge_size, to.badge_size),
            badge_radius: n(self.badge_radius, to.badge_radius),
            badge_text: n(self.badge_text, to.badge_text),
            badge_fill: c(self.badge_fill, to.badge_fill),
            badge_ink: c(self.badge_ink, to.badge_ink),
            picked_fill: c(self.picked_fill, to.picked_fill),
            picked_ink: c(self.picked_ink, to.picked_ink),
            picked_check: if half {
                to.picked_check
            } else {
                self.picked_check
            },
            label_size: n(self.label_size, to.label_size),
            label_line: n(self.label_line, to.label_line),
            label_color: c(self.label_color, to.label_color),
            keys: if half { to.keys } else { self.keys },
        }
    }
}

/// One question the user answered, as the transcript keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnsweredQuestion {
    pub question: SharedString,
    pub answer: SharedString,
    /// The option the answer is, when it is exactly one of them: its badge
    /// keeps that option's key.
    pub choice: Option<usize>,
    /// The files given with it, or as it: then `answer` is empty.
    pub files: Vec<UserImageAttachment>,
}

/// Pair each saved answer with its question, in question order. Answers
/// that say nothing and have no files, or for a question the part no longer
/// lists, are left out.
pub(crate) fn answered_questions(
    questions: &[UserInputQuestion],
    answers: &[UserInputAnswer],
) -> Vec<AnsweredQuestion> {
    questions
        .iter()
        .filter_map(|question| {
            let answer = answers
                .iter()
                .find(|answer| answer.question_id == question.id)?;
            let labels: Vec<String> = answer
                .labels
                .iter()
                .map(|label| single_line(label))
                .filter(|label| !label.is_empty())
                .collect();
            if labels.is_empty() && answer.attachments.is_empty() {
                return None;
            }
            let choice = match labels.as_slice() {
                [only] => question
                    .options
                    .iter()
                    .position(|option| single_line(option) == *only),
                _ => None,
            };
            let text = if question.question.trim().is_empty() {
                &question.header
            } else {
                &question.question
            };
            Some(AnsweredQuestion {
                question: single_line(text).into(),
                answer: labels.join(", ").into(),
                choice,
                files: attachments::listed(&answer.attachments),
            })
        })
        .collect()
}

/// What a row's badge shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Badge {
    /// An option's key.
    Key(usize),
    /// A picked option.
    Picked(usize),
    /// A typed or multiple answer.
    Check,
}

pub(crate) fn badge(kind: Badge, look: &Look) -> Div {
    let (fill, ink) = match kind {
        Badge::Picked(_) => (look.picked_fill, look.picked_ink),
        _ => (look.badge_fill, look.badge_ink),
    };
    let tile = div()
        .flex_none()
        .size(px(look.badge_size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(look.badge_radius))
        .bg(fill)
        .text_color(ink)
        .text_size(px(look.badge_text))
        .font_weight(FontWeight::MEDIUM);
    let check = || {
        crate::icons::icon(crate::icons::CHECK)
            .size(px(13.))
            .text_color(ink)
    };
    match kind {
        Badge::Check => tile.child(check()),
        Badge::Picked(_) if look.picked_check => tile.child(check()),
        Badge::Key(index) | Badge::Picked(index) => tile.child(look.keys.glyph(index)),
    }
}

/// An option or answer row: the badge, then the label.
pub(crate) fn option_row(look: &Look, badge: Div, label: SharedString, label_color: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .min_h(px(look.row_min_h))
        .px(px(look.row_px))
        .py(px(look.row_py))
        .rounded(px(look.row_radius))
        .child(badge)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(look.label_size))
                .line_height(px(look.label_line))
                .text_color(label_color)
                .child(SensitiveText::new(label)),
        )
}

/// The question itself.
pub(crate) fn prompt(look: &Look, text: SharedString) -> Div {
    div()
        .min_w_0()
        .max_h(px(PROMPT_MAX_H))
        .text_size(px(look.question_size))
        .line_height(px(look.question_line))
        .text_color(look.question_color)
        .font_weight(look.question_weight)
        .child(SensitiveText::new(text))
}

/// The tray's quiet line above a question: its label and, across pages, step
/// dots with the counter. `None` when there is neither.
pub(crate) fn eyebrow(
    label: Option<SharedString>,
    page: usize,
    count: usize,
    theme: &Theme,
) -> Option<Div> {
    let paged = count > 1;
    if label.is_none() && !paged {
        return None;
    }
    let accent = crate::popover::action_fill(theme);
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(11.))
            .line_height(px(NOTE_LINE))
            .text_color(theme.text_muted)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .children(label.map(SensitiveText::new)),
            )
            .when(paged, |row| {
                row.child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(4.))
                        .children((0..count).map(|step| {
                            div()
                                .h(px(4.))
                                .w(px(if step == page { 14. } else { 4. }))
                                .rounded_full()
                                .bg(if step <= page {
                                    accent
                                } else {
                                    crate::theme::ink(0.14)
                                })
                        })),
                )
                .child(div().flex_none().child(format!(
                    "{}/{}",
                    page + 1,
                    count.max(1)
                )))
            }),
    )
}

/// The tray's multiple-choice hint under the question.
pub(crate) fn note(text: SharedString, theme: &Theme) -> Div {
    div()
        .text_size(px(11.))
        .line_height(px(NOTE_LINE))
        .text_color(theme.text_muted)
        .child(text)
}

/// The card's surface.
pub(crate) fn card_frame(look: &Look) -> Div {
    div()
        .flex()
        .flex_col()
        .px(px(look.pad_x))
        .pt(px(look.pad_top))
        .pb(px(look.pad_bottom))
        .rounded_t(px(look.radius_top))
        .rounded_b(px(look.radius_bottom))
        .border_1()
        .border_color(look.border)
        .bg(look.fill)
}

fn answer_badge(item: &AnsweredQuestion) -> Badge {
    item.choice.map_or(Badge::Check, Badge::Key)
}

/// Draws an answer's file tiles, by its place among the answered questions.
/// Both tile rows ([`attachments::tile_row`]) take the same space.
pub(crate) type FileTiles<'a> = &'a mut dyn FnMut(usize, &AnsweredQuestion) -> Div;

/// The tiles while the composer holds the card: what is here of each file,
/// under how much of them has been sent.
fn held_tiles(sent: Option<u8>, theme: &Theme) -> impl FnMut(usize, &AnsweredQuestion) -> Div {
    let theme = theme.clone();
    move |_, item| {
        attachments::tile_row().children(
            item.files
                .iter()
                .map(|file| attachments::held_tile(file, sent, &theme)),
        )
    }
}

/// One answered question, settled: the muted question, its answer row, then
/// its files. `gap_below` separates it from the next one.
fn answered_pair(item: &AnsweredQuestion, files: Option<Div>, gap_below: bool, look: &Look) -> Div {
    div()
        .flex()
        .flex_col()
        .when(gap_below, |d| d.pb(px(look.section_gap)))
        .child(
            div()
                .pl(px(look.text_inset))
                .child(prompt(look, item.question.clone())),
        )
        .when(!item.answer.is_empty(), |d| {
            d.child(div().pt(px(look.section_gap)).child(option_row(
                look,
                badge(answer_badge(item), look),
                item.answer.clone(),
                look.label_color,
            )))
        })
        .children(files.map(|files| div().pt(px(look.section_gap)).child(files)))
}

/// `tiles` for `item`, when it has files.
fn tiles_of(tiles: FileTiles, ix: usize, item: &AnsweredQuestion) -> Option<Div> {
    (!item.files.is_empty()).then(|| tiles(ix, item))
}

/// An answered question, kept in the transcript after the composer card
/// closes. Its only controls are its files ([`FileTiles`]).
pub(crate) fn answered_card(
    answered: &[AnsweredQuestion],
    tiles: FileTiles,
    theme: &Theme,
) -> AnyElement {
    div()
        .py(px(4.0))
        .w_full()
        .child(settled_card(answered, tiles, theme).w_full())
        .into_any_element()
}

/// An answer on its way, as the transcript sees it: the row the answered
/// card will land in is laid out (unpainted) from the click, so the composer
/// can move the card exactly there and nothing moves when it is handed over.
#[derive(Debug, Clone, PartialEq)]
pub struct AnswerInFlight {
    pub request_id: String,
    pub answered: Arc<[AnsweredQuestion]>,
}

/// Where the transcript laid out the landing row's card, window coordinates,
/// as of the last frame.
pub(crate) struct AnswerSlot {
    pub request_id: String,
    pub bounds: Bounds<Pixels>,
}

impl Global for AnswerSlot {}

/// The slot for `request_id`, if the transcript has laid it out.
pub(crate) fn answer_slot(request_id: &str, cx: &gpui::App) -> Option<Bounds<Pixels>> {
    cx.try_global::<AnswerSlot>()
        .filter(|slot| slot.request_id == request_id)
        .map(|slot| slot.bounds)
}

/// The landing row while the answer travels: exactly [`answered_card`]'s
/// layout, unpainted, reporting where its card sits.
pub(crate) fn reserved_card(
    answered: &[AnsweredQuestion],
    request_id: SharedString,
    theme: &Theme,
) -> AnyElement {
    div()
        .py(px(4.0))
        .w_full()
        .opacity(0.)
        .on_children_prepainted(move |bounds, _, cx| {
            if let Some(card) = bounds.first() {
                cx.set_global(AnswerSlot {
                    request_id: request_id.to_string(),
                    bounds: *card,
                });
            }
        })
        .child(settled_card(answered, &mut held_tiles(None, theme), theme).w_full())
        .into_any_element()
}

fn settled_card(answered: &[AnsweredQuestion], tiles: FileTiles, theme: &Theme) -> Div {
    let look = Look::answered(theme);
    let last = answered.len().saturating_sub(1);
    card_frame(&look).children(
        answered
            .iter()
            .enumerate()
            .map(|(ix, item)| answered_pair(item, tiles_of(tiles, ix, item), ix < last, &look)),
    )
}

/// Which open card the answer was given in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// A chat's tray, docked on the composer.
    Tray,
    /// An Intern's inline card above the composer.
    Inline,
}

/// Something the open card showed around the question and its options that
/// the answered card drops: it collapses and fades. Heights are as last laid
/// out, without the gap.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Extra {
    /// The tray's label and step dots, above the question.
    Eyebrow {
        label: Option<SharedString>,
        page: usize,
        count: usize,
    },
    /// The inline card's page counter, above the question.
    Counter { text: SharedString, height: f32 },
    /// The inline card's "Something else" row, under the options.
    Custom {
        index: usize,
        label: SharedString,
        height: f32,
    },
    /// The inline card's answer box or Continue button, under the options.
    Blank { height: f32 },
}

/// The page that was open when the user answered, as its card drew it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OpenPage {
    pub source: Source,
    pub question: SharedString,
    pub page: usize,
    pub above: Vec<Extra>,
    /// The tray's multiple-choice hint under the question.
    pub hint: Option<SharedString>,
    pub options: Vec<SharedString>,
    /// Each option row's height as last laid out, without its gap.
    pub heights: Vec<f32>,
    pub below: Vec<Extra>,
}

impl OpenPage {
    fn look(&self, tuck: f32, theme: &Theme) -> Look {
        match self.source {
            Source::Tray => Look::tray(tuck, theme),
            Source::Inline => Look::inline(theme),
        }
    }
}

/// Where the answered card shows for one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// In the composer: moving, or settled and waiting for the transcript.
    Composer,
    /// Another chat is in front; this one's card waits.
    Away,
    /// The transcript keeps it (or the question went away): let go.
    Done,
}

/// One answer, from the click until the transcript keeps it.
#[derive(Debug, Clone)]
pub(crate) struct AnswerMorph {
    pub request_id: String,
    /// The chat (composer key) it was answered in.
    pub chat_key: String,
    /// What the answered card will show: the same pairing the transcript
    /// makes from the delivered answers.
    pub answered: Vec<AnsweredQuestion>,
    /// Its files on their way, while they are.
    pub upload: Option<AnswerUpload>,
    page: OpenPage,
    /// Where the open card was on screen at the click, window coordinates,
    /// without the part the tray tucks under the composer.
    from: Option<Bounds<Pixels>>,
    clicked: Instant,
    /// When the move began: once the transcript has laid out the row it
    /// lands in, or [`SLOT_WAIT`] after the click.
    started: Option<Instant>,
    duration: Duration,
}

/// How long the move waits for the transcript to lay out its landing row
/// before it starts anyway.
pub(crate) const SLOT_WAIT: Duration = Duration::from_millis(48);

/// The card at one frame of the move: where it is drawn (window
/// coordinates) and how wide, plus the eased progress.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    pub origin: Point<Pixels>,
    pub width: Pixels,
    pub t: f32,
}

impl AnswerMorph {
    /// `None` when nothing was answered: the transcript then keeps its plain
    /// chip and there is no card to move.
    pub(crate) fn new(
        request_id: String,
        chat_key: String,
        questions: &[UserInputQuestion],
        answers: &[UserInputAnswer],
        page: OpenPage,
        from: Option<Bounds<Pixels>>,
        reduced_motion: bool,
        now: Instant,
    ) -> Option<Self> {
        // Tool permission approvals are never rendered as answered question cards.
        if questions
            .iter()
            .any(|q| q.approval_prompt.is_some() || q.approval.is_some())
        {
            return None;
        }
        let answered = answered_questions(questions, answers);
        // The open page moves only when it is the card's last answer;
        // otherwise the card simply appears settled.
        let open_is_last = page.page + 1 == questions.len()
            && questions.get(page.page).is_some_and(|open| {
                answered
                    .last()
                    .is_some_and(|item| *item.question == *single_line(open.question_text()))
            });
        let still = reduced_motion || !open_is_last;
        (!answered.is_empty()).then(|| Self {
            request_id,
            chat_key,
            answered,
            upload: None,
            page,
            from,
            clicked: now,
            started: None,
            duration: if still { Duration::ZERO } else { MORPH.total() },
        })
    }

    /// How long the answer waits before it is sent: past the latest the
    /// move can settle, so the transcript cannot keep it while the composer
    /// still moves it.
    pub(crate) fn delivery_delay(&self) -> Duration {
        if self.duration.is_zero() {
            Duration::ZERO
        } else {
            SLOT_WAIT + self.duration + Duration::from_millis(32)
        }
    }

    /// Start the move once the landing row is laid out (`slot_known`), or
    /// after [`SLOT_WAIT`] without it.
    pub(crate) fn start(&mut self, slot_known: bool, now: Instant) {
        if self.started.is_none()
            && (slot_known || now.saturating_duration_since(self.clicked) >= SLOT_WAIT)
        {
            self.started = Some(now);
        }
    }

    /// Eased progress: 0 until the move starts, 1 once settled.
    pub(crate) fn progress(&self, now: Instant) -> f32 {
        if self.duration.is_zero() {
            return 1.;
        }
        let Some(started) = self.started else {
            return 0.;
        };
        let raw =
            now.saturating_duration_since(started).as_secs_f32() / self.duration.as_secs_f32();
        MORPH.curve.eval(raw.clamp(0., 1.))
    }

    /// Where the card is drawn at `now`: from the open card's place and
    /// width to the transcript row's (`slot`, as last laid out). Without a
    /// slot it stays where it was; without either, `None`.
    pub(crate) fn frame(&self, slot: Option<Bounds<Pixels>>, now: Instant) -> Option<Frame> {
        let t = self.progress(now);
        let (from, to) = match (self.from, slot) {
            (Some(from), Some(to)) => (from, to),
            (Some(only), None) | (None, Some(only)) => (only, only),
            (None, None) => return None,
        };
        let n = |a: Pixels, b: Pixels| px(motion::lerp(f32::from(a), f32::from(b), t));
        Some(Frame {
            origin: gpui::point(n(from.origin.x, to.origin.x), n(from.origin.y, to.origin.y)),
            width: n(from.size.width, to.size.width),
            t,
        })
    }

    pub(crate) fn settled(&self, now: Instant) -> bool {
        self.progress(now) >= 1.
    }

    /// The option row that stays and becomes the answer line.
    pub(crate) fn kept(&self) -> Option<usize> {
        self.answered
            .last()
            .and_then(|item| item.choice)
            .filter(|ix| *ix < self.page.options.len())
    }

    /// Who shows the card while `chat_key` is in front with `transcript`.
    pub(crate) fn stage(&self, chat_key: &str, transcript: &[SessionMessageEntry]) -> Stage {
        if chat_key != self.chat_key {
            return Stage::Away;
        }
        if crate::composer::input_request_resolved(transcript, &self.request_id) {
            return Stage::Done;
        }
        // Superseded without an answer landing (a newer turn took over).
        // An empty transcript is still loading and proves nothing.
        let pending = crate::composer::pending_input_request(transcript);
        if !transcript.is_empty() && pending.is_none_or(|(id, _)| id != self.request_id) {
            return Stage::Done;
        }
        Stage::Composer
    }

    /// The card at `now`: the open card at the click, [`answered_card`]'s
    /// card once settled. `tuck` is how far the tray ran under the composer.
    pub(crate) fn card(&self, now: Instant, tuck: f32, theme: &Theme) -> Div {
        let t = self.progress(now);
        let sent = self.upload.as_ref().map(AnswerUpload::percent);
        let mut tiles = held_tiles(sent, theme);
        if t >= 1. {
            return settled_card(&self.answered, &mut tiles, theme);
        }
        let from = self.page.look(tuck, theme);
        let to = Look::answered(theme);
        let look = from.lerp(&to, t);
        let (earlier, open) = self.answered.split_at(self.answered.len() - 1);
        card_frame(&look)
            .children(earlier.iter().enumerate().map(|(ix, item)| {
                // Earlier pages arrive above the one that was open.
                let files = tiles_of(&mut tiles, ix, item);
                let height = PAIR_H + files.as_ref().map_or(0., |_| FILES_H);
                div()
                    .max_h(px(height * t))
                    .overflow_hidden()
                    .opacity(t)
                    .child(answered_pair(item, files, true, &to))
            }))
            .child(self.open_page(&open[0], &from, &look, t, theme))
            .children(tiles_of(&mut tiles, earlier.len(), &open[0]).map(|files| {
                // The files come out from under the answer.
                div()
                    .max_h(px(FILES_H * t))
                    .overflow_hidden()
                    .opacity(t)
                    .child(div().pt(px(look.section_gap)).child(files))
            }))
    }

    fn open_page(
        &self,
        open: &AnsweredQuestion,
        from: &Look,
        look: &Look,
        t: f32,
        theme: &Theme,
    ) -> Div {
        let collapse = |height: f32, child: Div| {
            div()
                .flex_none()
                .h(px(height * (1. - t)))
                .overflow_hidden()
                .opacity(1. - t)
                .child(child)
        };
        let page = &self.page;
        // Content above the question carries its gap below it; content under
        // it carries its gap above, so each collapses with its own gap.
        let extra = |extra: &Extra| -> Div {
            match extra {
                Extra::Eyebrow { label, page, count } => collapse(
                    NOTE_LINE + NOTE_GAP,
                    eyebrow(label.clone(), *page, *count, theme)
                        .unwrap_or_else(div)
                        .pb(px(NOTE_GAP)),
                ),
                Extra::Counter { text, height } => collapse(
                    height + from.section_gap,
                    div()
                        .pb(px(from.section_gap))
                        .text_size(px(12.))
                        .text_color(theme.text_muted)
                        .child(text.clone()),
                ),
                Extra::Custom {
                    index,
                    label,
                    height,
                } => collapse(
                    height + from.row_gap,
                    div().pt(px(from.row_gap)).child(option_row(
                        from,
                        badge(Badge::Key(*index), from),
                        label.clone(),
                        theme.text_muted,
                    )),
                ),
                Extra::Blank { height } => collapse(height + from.row_gap, div()),
            }
        };
        let header =
            div()
                .flex()
                .flex_col()
                .pl(px(look.text_inset))
                .children(page.above.iter().map(&extra))
                .child(prompt(look, page.question.clone()))
                .children(page.hint.clone().map(|hint| {
                    collapse(NOTE_LINE + NOTE_GAP, note(hint, theme).pt(px(NOTE_GAP)))
                }));
        let kept = self.kept();
        let answer_line = |look: &Look| {
            option_row(
                look,
                badge(answer_badge(open), look),
                open.answer.clone(),
                look.label_color,
            )
        };
        let mut rows = div().flex().flex_col();
        if kept.is_none() && !open.answer.is_empty() {
            // A typed or multiple answer: every option goes, and the answer
            // line opens under the question.
            rows = rows.child(
                div()
                    .max_h(px((look.section_gap + 24.) * t))
                    .overflow_hidden()
                    .opacity(t)
                    .child(div().pt(px(look.section_gap)).child(answer_line(look))),
            );
        }
        for (index, option) in page.options.iter().enumerate() {
            let gap = if index == 0 {
                from.section_gap
            } else {
                from.row_gap
            };
            if Some(index) == kept {
                // The chosen row stays put and becomes the answer line; its
                // hover tint fades with it.
                rows = rows.child(
                    div().pt(px(motion::lerp(gap, look.section_gap, t))).child(
                        option_row(
                            look,
                            badge(Badge::Key(index), look),
                            open.answer.clone(),
                            look.label_color,
                        )
                        .bg(crate::theme::ink(0.05 * (1. - t))),
                    ),
                );
                continue;
            }
            let height = page
                .heights
                .get(index)
                .copied()
                .filter(|h| *h > 0.)
                .unwrap_or(from.row_min_h.max(28.))
                + gap;
            rows = rows.child(collapse(
                height,
                div().pt(px(gap)).child(option_row(
                    from,
                    badge(Badge::Key(index), from),
                    option.clone(),
                    from.label_color,
                )),
            ));
        }
        rows = rows.children(page.below.iter().map(&extra));
        div().flex().flex_col().child(header).child(rows)
    }
}

trait QuestionText {
    fn question_text(&self) -> &str;
}

impl QuestionText for UserInputQuestion {
    fn question_text(&self) -> &str {
        if self.question.trim().is_empty() {
            &self.header
        } else {
            &self.question
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn question(id: &str, options: &[&str]) -> UserInputQuestion {
        UserInputQuestion {
            approval_prompt: None,
            approval: None,
            id: id.into(),
            header: "Focus".into(),
            question: "What do you want to focus on today?".into(),
            options: options.iter().map(|o| o.to_string()).collect(),
            multi_select: false,
            prefill: None,
            multiline: false,
            takes_files: false,
        }
    }

    pub(crate) fn page(options: &[&str]) -> OpenPage {
        OpenPage {
            source: Source::Tray,
            question: "What do you want to focus on today?".into(),
            page: 0,
            above: Vec::new(),
            hint: None,
            options: options
                .iter()
                .map(|o| SharedString::from(o.to_string()))
                .collect(),
            heights: vec![36.; options.len()],
            below: Vec::new(),
        }
    }

    pub(crate) fn answer(id: &str, label: &str) -> UserInputAnswer {
        UserInputAnswer {
            question_id: id.into(),
            labels: vec![label.into()],
            attachments: Vec::new(),
        }
    }

    #[test]
    fn the_chosen_option_is_the_answer_line_of_the_card_the_transcript_keeps() {
        let options = ["Close paying teams", "Ship product", "Write a post"];
        let questions = vec![question("focus", &options)];
        let answers = vec![answer("focus", "Ship product")];
        let start = Instant::now();
        let mut morph = AnswerMorph::new(
            "req".into(),
            "chat".into(),
            &questions,
            &answers,
            page(&options),
            None,
            false,
            start,
        )
        .unwrap();
        // The row that stays is the one clicked, and it keeps its key.
        assert_eq!(morph.kept(), Some(1));
        // The morph ends as exactly the card the transcript builds from the
        // delivered answer.
        assert_eq!(morph.answered, answered_questions(&questions, &answers));
        assert_eq!(&*morph.answered[0].answer, "Ship product");
        assert_eq!(morph.answered[0].choice, Some(1));
        // Short and settling: still until the landing row is laid out, then
        // settled by its length, and the answer leaves only after the latest
        // it can settle.
        assert_eq!(morph.progress(start + Duration::from_millis(30)), 0.);
        let laid_out = start + Duration::from_millis(16);
        morph.start(true, laid_out);
        assert!(!morph.settled(laid_out + Duration::from_millis(120)));
        assert!(morph.settled(laid_out + MORPH.total()));
        assert!(morph.delivery_delay() > SLOT_WAIT + MORPH.total());
        assert!((220..=280).contains(&(MORPH.total().as_millis() as u64)));
    }

    #[test]
    fn a_typed_answer_becomes_the_answer_line_and_every_option_goes() {
        let options = ["Close paying teams", "Ship product"];
        let questions = vec![question("focus", &options)];
        let answers = vec![answer("focus", "Hiring, mostly")];
        let morph = AnswerMorph::new(
            "req".into(),
            "chat".into(),
            &questions,
            &answers,
            page(&options),
            None,
            false,
            Instant::now(),
        )
        .unwrap();
        assert_eq!(morph.kept(), None);
        assert_eq!(&*morph.answered[0].answer, "Hiring, mostly");
        assert_eq!(morph.answered[0].choice, None);
    }

    #[test]
    fn reduced_motion_settles_at_once_and_sends_at_once() {
        let options = ["Yes", "No"];
        let questions = vec![question("q", &options)];
        let answers = vec![answer("q", "Yes")];
        let morph = AnswerMorph::new(
            "req".into(),
            "chat".into(),
            &questions,
            &answers,
            page(&options),
            None,
            true,
            Instant::now(),
        )
        .unwrap();
        assert!(morph.settled(morph.clicked));
        assert_eq!(morph.delivery_delay(), Duration::ZERO);
    }

    #[test]
    fn permission_approvals_never_morph_into_answered_question_cards() {
        let mut q = question("approve", &["Allow", "Deny"]);
        q.approval = Some(zuse_protocol::permission::ToolApproval::new(
            "zuse:exec_command",
            serde_json::json!({"command": "git status"}),
            "Allow",
            "Deny",
        ));
        let questions = vec![q];
        let answers = vec![answer("approve", "Allow")];
        assert!(
            AnswerMorph::new(
                "req".into(),
                "chat".into(),
                &questions,
                &answers,
                page(&["Allow", "Deny"]),
                None,
                false,
                Instant::now(),
            )
            .is_none()
        );
    }

    #[test]
    fn nothing_answered_means_no_card_to_move() {
        let questions = vec![question("q", &["Yes"])];
        assert!(
            AnswerMorph::new(
                "req".into(),
                "chat".into(),
                &questions,
                &[],
                page(&["Yes"]),
                None,
                false,
                Instant::now(),
            )
            .is_none()
        );
    }

    /// The move starts exactly as the open card looks and ends exactly as
    /// the answered card does, from either open card.
    #[test]
    fn the_move_starts_as_the_open_card_and_ends_as_the_answered_card() {
        let theme = Theme::default();
        let to = Look::answered(&theme);
        for from in [Look::tray(14., &theme), Look::inline(&theme)] {
            assert_eq!(from.lerp(&to, 0.), from);
            let end = from.lerp(&to, 1.);
            for (a, b) in [
                (end.pad_x, to.pad_x),
                (end.pad_bottom, to.pad_bottom),
                (end.radius_bottom, to.radius_bottom),
                (end.text_inset, to.text_inset),
                (end.section_gap, to.section_gap),
                (end.row_py, to.row_py),
                (end.badge_size, to.badge_size),
                (end.label_size, to.label_size),
            ] {
                assert!((a - b).abs() < 1e-4);
            }
            assert_eq!(end.fill, to.fill);
            assert_eq!(end.badge_fill, to.badge_fill);
            assert_eq!(end.question_color, to.question_color);
            assert_eq!(end.question_weight, to.question_weight);
            assert_eq!(end.keys, Keys::Letters);
        }
    }

    /// The card moves from where the open card was to exactly where the
    /// transcript laid out its row, position and width together, and waits
    /// for that row only briefly.
    #[test]
    fn the_card_lands_exactly_in_the_transcript_row() {
        let options = ["Yes", "No"];
        let questions = vec![question("q", &options)];
        let answers = vec![answer("q", "No")];
        let open = Bounds::new(
            gpui::point(px(40.), px(450.)),
            gpui::size(px(560.), px(160.)),
        );
        let row = Bounds::new(
            gpui::point(px(50.), px(152.)),
            gpui::size(px(552.), px(64.)),
        );
        let clicked = Instant::now();
        let mut morph = AnswerMorph::new(
            "req".into(),
            "chat".into(),
            &questions,
            &answers,
            page(&options),
            Some(open),
            false,
            clicked,
        )
        .unwrap();
        // Before the transcript lays the row out, it stays put.
        let at = morph.frame(None, clicked).unwrap();
        assert_eq!(
            (at.origin, at.width, at.t),
            (open.origin, open.size.width, 0.)
        );
        morph.start(false, clicked + Duration::from_millis(10));
        assert_eq!(morph.progress(clicked + Duration::from_millis(20)), 0.);
        // The row is laid out: the move starts from the open card.
        let laid_out = clicked + Duration::from_millis(16);
        morph.start(true, laid_out);
        let first = morph.frame(Some(row), laid_out).unwrap();
        assert_eq!(first.origin, open.origin);
        let middle = morph
            .frame(Some(row), laid_out + MORPH.total() / 2)
            .unwrap();
        assert!(middle.origin.y < open.origin.y && middle.origin.y > row.origin.y);
        assert!(middle.width < open.size.width && middle.width > row.size.width);
        let end = morph.frame(Some(row), laid_out + MORPH.total()).unwrap();
        assert_eq!(
            (end.origin, end.width, end.t),
            (row.origin, row.size.width, 1.)
        );
        // No row at all: it starts anyway after a moment, in place.
        let mut lost = morph.clone();
        lost.started = None;
        lost.start(false, clicked + SLOT_WAIT);
        assert!(lost.started.is_some());
    }

    /// Files are part of what was answered, and can be all of it.
    #[test]
    fn an_answer_shows_its_files_with_or_without_words() {
        let questions = vec![question("a", &["Yes", "No"]), question("b", &[])];
        let mut chosen = answer("a", "Yes");
        chosen.attachments = vec!["/up/1a2b3c4d-Image_1.png".into()];
        let files_only = UserInputAnswer {
            question_id: "b".into(),
            labels: Vec::new(),
            attachments: vec!["/up/notes.pdf".into(), "/up/plan.md".into()],
        };
        let answered = answered_questions(&questions, &[chosen, files_only]);
        assert_eq!(answered[0].choice, Some(0));
        assert_eq!(answered[0].files.len(), 1);
        assert_eq!(&*answered[1].answer, "");
        let names: Vec<_> = answered[1].files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["notes.pdf", "plan.md"]);
    }
}
