//! Settings → General → Composer: spelling, auto-correct and the words the
//! person taught it.
use super::*;
use crate::dictation::setup;
use crate::localization::message as tr;
use crate::settings::SpellingSettings;
use crate::settings::storage::size;
use crate::spelling_dictionary::{self as dictionary, Status};
use zuse_i18n::messages as msg;
use zuse_protocol::dictation::DownloadProblem;

impl ShortcutsPage {
    pub(super) fn spelling_rows(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        if dictionary::status(cx) != Status::Ready {
            return vec![install_row(theme, cx)];
        }
        let settings = crate::settings::current(cx).spelling;
        let mut rows = vec![
            Self::spelling_switch(
                theme,
                "general-spelling-check",
                settings.check,
                tr(cx, msg::native::spelling_check),
                tr(cx, msg::native::spelling_check_detail),
                |settings| &mut settings.check,
                cx,
            ),
            Self::spelling_switch(
                theme,
                "general-spelling-auto-correct",
                settings.auto_correct,
                tr(cx, msg::native::spelling_auto_correct),
                tr(cx, msg::native::spelling_auto_correct_detail),
                |settings| &mut settings.auto_correct,
                cx,
            ),
        ];
        if !settings.words.is_empty() {
            rows.push(
                widgets::card_row(theme, false)
                    .flex_col()
                    .flex_nowrap()
                    .items_stretch()
                    .gap(px(8.0))
                    .child(general_details(
                        theme,
                        &tr(cx, msg::native::spelling_words),
                        &tr(cx, msg::native::spelling_words_detail),
                    ))
                    .child(div().flex().flex_wrap().gap(px(6.0)).children(
                        settings.words.into_iter().enumerate().map(|(ix, word)| {
                            let remove =
                                tr(cx, |l| msg::native::dictation_word_remove(l, word.clone()));
                            widgets::removable_chip(
                                theme,
                                ("spelling-word-remove", ix),
                                None,
                                word.clone(),
                                remove,
                                cx.listener(move |_, _, _, cx| {
                                    change(cx, |settings| {
                                        settings.words.remove(&word);
                                    })
                                }),
                            )
                        }),
                    )),
            );
        }
        rows.push(dictionary_row(theme, cx));
        rows
    }

    fn spelling_switch(
        theme: &Theme,
        id: &'static str,
        on: bool,
        title: String,
        detail: String,
        field: fn(&mut SpellingSettings) -> &mut bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let switch = widgets::toggle_switch(theme, on, id)
            .id(id)
            .role(gpui::Role::Switch)
            .tab_index(0)
            .on_key_down(contain_activation)
            .aria_label(title.clone())
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                change(cx, |settings| {
                    let value = field(settings);
                    *value = !*value;
                })
            }));
        widgets::card_row(theme, false)
            .items_start()
            .child(general_details(theme, &title, &detail))
            .child(
                div()
                    .h(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(switch),
            )
    }
}

/// All there is before the dictionary is here: what it is for, and getting it.
fn install_row(theme: &Theme, cx: &gpui::App) -> gpui::Div {
    use msg::native as t;
    let download = tr(cx, |l| {
        t::dictation_download(l, size(zuse_spelling::DOWNLOAD_SIZE))
    });
    let try_again = tr(cx, msg::common::startup_surface_try_again);
    let (note, tone, label, act): (_, _, _, fn(&mut gpui::App)) = match dictionary::status(cx) {
        Status::Downloading => (
            Some(widgets::meta_line(
                theme,
                vec![tr(cx, t::spelling_downloading).into_any_element()],
            )),
            widgets::ActionTone::Outlined,
            tr(cx, msg::common::cancel),
            dictionary::cancel,
        ),
        Status::Failed(problem) => {
            let why = match problem {
                DownloadProblem::Other => tr(cx, t::spelling_download_failed),
                problem => setup::problem(problem, cx),
            };
            (
                Some(widgets::inline_error(theme, why).mt(px(4.0))),
                widgets::ActionTone::Filled,
                try_again,
                dictionary::download,
            )
        }
        Status::Missing | Status::Ready => (
            None,
            widgets::ActionTone::Filled,
            download,
            dictionary::download,
        ),
    };
    widgets::card_row(theme, false)
        .items_start()
        .child(
            general_details(
                theme,
                &tr(cx, t::spelling_check),
                &tr(cx, t::spelling_install_detail),
            )
            .children(note),
        )
        .child(setup::button(theme, "spelling-download", tone, label, act))
}

fn dictionary_row(theme: &Theme, cx: &gpui::App) -> gpui::Div {
    let detail = tr(cx, |l| {
        msg::native::spelling_dictionary_detail(l, size(zuse_spelling::DOWNLOAD_SIZE))
    });
    widgets::card_row(theme, false)
        .items_start()
        .child(general_details(
            theme,
            &tr(cx, msg::native::spelling_dictionary),
            &detail,
        ))
        .child(setup::button(
            theme,
            "spelling-remove",
            widgets::ActionTone::Outlined,
            tr(cx, msg::common::remove),
            dictionary::remove,
        ))
}

fn change(cx: &mut gpui::App, edit: impl FnOnce(&mut SpellingSettings)) {
    crate::settings::update(SavePolicy::Immediate, cx, |settings| {
        edit(&mut settings.spelling)
    });
    cx.refresh_windows();
}
