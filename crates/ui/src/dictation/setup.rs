//! Getting a speech model: the card above the microphone, and the same states
//! as a row in Settings → Voice.
use super::{
    sources::{self, Offer},
    waveform,
};
use crate::localization::message as tr;
use crate::settings::{
    storage::size,
    widgets::{self, ActionTone},
};
use crate::theme::Theme;
use gpui::{App, Div, SharedString, div, prelude::*, px};
use zuse_i18n::messages as msg;
use zuse_protocol::dictation::{
    DictationModelAction as Action, DictationOption, DictationReadiness as Readiness,
    DictationSource, DownloadProblem,
};

/// 46 bars of the waveform, edge to edge, inside the padding.
const CARD_WIDTH: f32 = 301.0;

/// Name of a choice under "Transcribe with", and where its audio goes.
pub(super) fn describe(source: DictationSource, cx: &App) -> (String, String) {
    use msg::native as t;
    match source {
        DictationSource::System => (
            tr(cx, t::dictation_system),
            tr(cx, t::dictation_system_note),
        ),
        DictationSource::Local => (tr(cx, t::dictation_local), tr(cx, t::dictation_local_note)),
        DictationSource::LocalMultilingual => (
            tr(cx, t::dictation_multilingual),
            tr(cx, t::dictation_multilingual_note),
        ),
        DictationSource::Codex | DictationSource::Unknown => {
            ("Codex".into(), tr(cx, t::dictation_codex_note))
        }
    }
}

pub(crate) fn problem(problem: DownloadProblem, cx: &App) -> String {
    use msg::native as t;
    match problem {
        DownloadProblem::Connection => tr(cx, t::dictation_problem_connection),
        DownloadProblem::DiskFull => tr(cx, t::dictation_problem_disk),
        DownloadProblem::Checksum => tr(cx, t::dictation_problem_checksum),
        DownloadProblem::Other => tr(cx, t::dictation_problem_other),
    }
}

/// How a download goes, in words, and how far it is when that is known.
fn progress(option: &DictationOption, cx: &App) -> Option<(String, Option<f32>)> {
    use msg::native as t;
    match option.readiness {
        Readiness::Downloading { received } => {
            let Some((received, total)) = received.zip(option.size) else {
                return Some((tr(cx, t::dictation_downloading_note), None));
            };
            let text = tr(cx, |l| {
                t::dictation_progress(l, size(received), size(total))
            });
            Some((text, Some(received as f32 / total.max(1) as f32)))
        }
        Readiness::Checking => Some((tr(cx, t::dictation_checking), Some(1.0))),
        _ => None,
    }
}

fn bar(theme: &Theme, fraction: f32) -> Div {
    div()
        .w_full()
        .h(px(4.0))
        .rounded_full()
        .overflow_hidden()
        .bg(crate::theme::ink(0.10))
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(theme.accent)
                .w(gpui::relative(fraction.clamp(0.0, 1.0))),
        )
}

pub(crate) fn button(
    theme: &Theme,
    id: &'static str,
    tone: ActionTone,
    label: impl Into<SharedString>,
    on_click: impl Fn(&mut App) + 'static,
) -> gpui::Stateful<Div> {
    let label = label.into();
    widgets::text_action(theme, tone, label.clone())
        .id(id)
        .debug_selector(|| id.into())
        .role(gpui::Role::Button)
        .aria_label(label)
        .tab_index(0)
        .focus_visible(|style| style.border_1().border_color(theme.accent))
        .on_click(move |_, _, cx| on_click(cx))
}

fn download_label(option: &DictationOption, cx: &App) -> String {
    match option.size {
        Some(bytes) => tr(cx, |l| msg::native::dictation_download(l, size(bytes))),
        None => tr(cx, msg::native::dictation_download_system),
    }
}

/// The one thing to do about a model now: get it, stop getting it, try again,
/// or delete it.
fn action(
    theme: &Theme,
    option: DictationOption,
    commit: ActionTone,
    cx: &App,
) -> Option<gpui::Stateful<Div>> {
    let DictationOption {
        source, readiness, ..
    } = option;
    let (id, tone, label, action) = match readiness {
        Readiness::NeedsDownload => (
            "dictation-download",
            commit,
            download_label(&option, cx),
            Action::Download,
        ),
        Readiness::Failed { .. } => (
            "dictation-retry",
            commit,
            tr(cx, msg::common::startup_surface_try_again),
            Action::Download,
        ),
        Readiness::Downloading { .. } | Readiness::Checking => (
            "dictation-cancel",
            ActionTone::Outlined,
            tr(cx, msg::common::cancel),
            Action::Cancel,
        ),
        // The system keeps its own model.
        Readiness::Ready if option.size.is_none() => return None,
        Readiness::Ready => (
            "dictation-remove",
            ActionTone::Outlined,
            tr(cx, msg::common::remove),
            Action::Remove,
        ),
    };
    Some(button(theme, id, tone, label, move |cx| {
        if action == Action::Download {
            sources::choose(source, cx);
        }
        sources::change(source, action, cx);
    }))
}

/// The card's heading and what it says below, for a model that isn't loading.
fn headline(option: Option<DictationOption>, offer: &Offer, cx: &App) -> (String, String) {
    use msg::native as t;
    match option.map(|option| option.readiness) {
        Some(Readiness::Ready) if super::enabled(cx) => {
            (tr(cx, t::dictation_ready_title), tr(cx, t::dictation_ready))
        }
        Some(Readiness::Ready) => (tr(cx, t::dictation_off), tr(cx, t::dictation_off_body)),
        Some(Readiness::Failed { problem: why }) => {
            (tr(cx, t::dictation_failed_title), problem(why, cx))
        }
        Some(_) => (
            tr(cx, t::dictation_setup_title),
            tr(cx, t::dictation_setup_body),
        ),
        None => match offer {
            Offer::Outdated => (
                tr(cx, t::dictation_outdated_title),
                tr(cx, t::dictation_outdated),
            ),
            Offer::Options(_) => (tr(cx, t::dictation_none_title), tr(cx, t::dictation_none)),
            Offer::Asking => (
                tr(cx, t::dictation_setup_title),
                tr(cx, t::dictation_setup_body),
            ),
        },
    }
}

/// What stands above the microphone until this computer can listen.
/// `other` leads to the other choices.
pub(crate) fn card(
    theme: &Theme,
    other: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static,
    cx: &mut App,
) -> Div {
    use msg::native as t;
    let shared = sources::shared(cx);
    let offer = shared.read(cx).offer.clone();
    let error = shared.read(cx).error.clone();
    let option = sources::pending(cx);
    let ready = option.filter(|option| option.readiness == Readiness::Ready);
    let loading = option.and_then(|option| progress(&option, cx));
    let fraction = match &loading {
        Some((_, fraction)) => fraction.unwrap_or(0.0),
        None => f32::from(ready.is_some() && super::enabled(cx)),
    };
    let commit = match ready {
        None => option.and_then(|option| action(theme, option, ActionTone::Solid, cx)),
        Some(_) if super::enabled(cx) => None,
        Some(DictationOption { source, .. }) => Some(button(
            theme,
            "dictation-turn-on",
            ActionTone::Solid,
            tr(cx, t::dictation_turn_on),
            move |cx| sources::choose(source, cx),
        )),
    };
    let other = (ready.is_none() && loading.is_none()).then(|| {
        let tone = match commit {
            Some(_) => ActionTone::Quiet,
            None => ActionTone::Filled,
        };
        widgets::text_action(theme, tone, tr(cx, t::dictation_other))
            .id("dictation-other")
            .role(gpui::Role::Button)
            .tab_index(0)
            .on_click(other)
    });
    let (title, text) = match loading {
        Some((words, _)) => (tr(cx, t::dictation_downloading), words),
        None => headline(option, &offer, cx),
    };
    let actions = (commit.is_some() || other.is_some()).then(|| {
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(6.0))
            .children(other)
            .children(commit)
    });
    crate::popover::popover_card(theme).child(
        div()
            .w(px(CARD_WIDTH))
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                waveform::filling(
                    fraction,
                    waveform::Paint {
                        ink: theme.accent,
                        quiet: crate::theme::ink(0.16),
                    },
                )
                .h(px(32.0)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(widgets::row_title(theme, title))
                    .child(match error {
                        Some(error) => widgets::inline_error(theme, error),
                        None => div()
                            .text_size(crate::typography::ui_rems(12.0))
                            .line_height(crate::typography::ui_rems(17.0))
                            .text_color(theme.text_muted)
                            .child(text),
                    }),
            )
            .children(actions),
    )
}

/// The chosen model in Settings: what it takes and how to get or remove it.
pub(super) fn row(theme: &Theme, option: DictationOption, cx: &mut App) -> Option<Div> {
    use msg::native as t;
    let action = action(theme, option, ActionTone::Filled, cx)?;
    let error = sources::shared(cx).read(cx).error.clone();
    let progress = progress(&option, cx);
    let text = match (option.readiness, option.size) {
        (Readiness::Ready, Some(bytes)) => tr(cx, |l| t::dictation_model_size(l, size(bytes))),
        _ => tr(cx, t::dictation_model_missing),
    };
    let failure = error.or(match option.readiness {
        Readiness::Failed { problem: why } => Some(problem(why, cx)),
        _ => None,
    });
    let state = match (failure, progress) {
        (Some(failure), _) => widgets::inline_error(theme, failure).mt(px(4.0)),
        (None, Some((words, fraction))) => div()
            .child(widgets::meta_line(theme, vec![words.into_any_element()]))
            .children(fraction.map(|fraction| bar(theme, fraction).mt(px(6.0)).max_w(px(240.0)))),
        (None, None) => widgets::meta_line(theme, vec![text.into_any_element()]),
    };
    Some(
        widgets::card_row(theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex()
                    .flex_col()
                    .child(widgets::row_title(theme, tr(cx, t::dictation_model)))
                    .child(state),
            )
            .child(action),
    )
}
