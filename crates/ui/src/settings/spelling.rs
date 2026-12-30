//! Settings → General → Composer: spelling, auto-correct and the words the
//! person taught it.
use super::*;
use crate::localization::message as tr;
use crate::settings::SpellingSettings;
use zuse_i18n::messages as msg;

impl ShortcutsPage {
    pub(super) fn spelling_rows(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<gpui::Div> {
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

fn change(cx: &mut gpui::App, edit: impl FnOnce(&mut SpellingSettings)) {
    crate::settings::update(SavePolicy::Immediate, cx, |settings| {
        edit(&mut settings.spelling)
    });
    cx.refresh_windows();
}
