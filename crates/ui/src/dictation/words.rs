//! Settings, Voice: the names and terms this computer writes the person's way.
use super::sources;
use crate::icons;
use crate::localization::message as tr;
use crate::settings::widgets::{self, ActionTone};
use crate::theme::{Theme, wash};
use crate::tooltip::TooltipExt as _;
use gpui::{Context, Entity, Task, Window, div, prelude::*, px};
use zuse_i18n::messages as msg;
use zuse_protocol::dictation::{ChangeDictationWords, DictationWord};
use zuse_viewport::input::{Submitted, TextInput};

pub(super) struct Words {
    write: Entity<TextInput>,
    heard: Entity<TextInput>,
    error: Option<String>,
    changing: Option<Task<()>>,
}

impl Words {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sources = sources::shared(cx);
        cx.observe(&sources, |_, _, cx| cx.notify()).detach();
        let mut input = |placeholder: String, cx: &mut Context<Self>| {
            let input = cx.new(|cx| TextInput::new(&placeholder, window, cx));
            cx.subscribe(&input, |this, _, _: &Submitted, cx| this.add(cx))
                .detach();
            input
        };
        Self {
            write: input(tr(cx, msg::native::dictation_word_write), cx),
            heard: input(tr(cx, msg::native::dictation_word_heard), cx),
            error: None,
            changing: None,
        }
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let write = self.write.read(cx).value(cx);
        if write.trim().is_empty() {
            self.write.update(cx, |input, cx| input.focus(cx));
            return;
        }
        let heard = vec![self.heard.read(cx).value(cx)];
        let word = DictationWord { write, heard };
        self.change(ChangeDictationWords::Save(word), cx);
    }

    fn change(&mut self, change: ChangeDictationWords, cx: &mut Context<Self>) {
        if self.changing.is_some() {
            return;
        }
        let changed = sources::change_words(&change, cx);
        self.changing = Some(cx.spawn(async move |this, cx| {
            let changed = changed.await;
            this.update(cx, |this, cx| {
                this.changing = None;
                this.error = changed.err();
                if let (None, ChangeDictationWords::Save(word)) = (&this.error, change) {
                    let sent = [Some(&word.write), word.heard.first()];
                    for (input, sent) in [&this.write, &this.heard].into_iter().zip(sent) {
                        // What was typed meanwhile is the next word.
                        if Some(&input.read(cx).value(cx)) == sent {
                            input.update(cx, |input, cx| input.set_value(String::new(), cx));
                        }
                    }
                    this.write.update(cx, |input, cx| input.focus(cx));
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn chip(theme: &Theme, ix: usize, word: &DictationWord, cx: &Context<Self>) -> gpui::Div {
        let remove = tr(cx, |l| {
            msg::native::dictation_word_remove(l, word.write.clone())
        });
        let write = word.write.clone();
        div()
            .max_w_full()
            .min_h(px(26.0))
            .pl(px(10.0))
            .pr(px(3.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(px(7.0))
            .bg(wash(0.06))
            .text_size(crate::typography::text_xs())
            .when(!word.heard.is_empty(), |chip| {
                chip.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text_muted)
                        .child(format!("{} →", word.heard.join(", "))),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_strong)
                    .child(word.write.clone()),
            )
            .child(
                div()
                    .id(("dictation-word-remove", ix))
                    .flex_none()
                    .size(px(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(|button| button.bg(wash(0.10)))
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .aria_label(remove.clone())
                    .focus_visible(|button| button.border_1().border_color(theme.accent))
                    .tip(remove)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(ChangeDictationWords::Remove(write.clone()), cx);
                    }))
                    .child(
                        icons::icon(icons::CLOSE)
                            .size(px(10.0))
                            .text_color(theme.text_muted),
                    ),
            )
    }
}

impl Render for Words {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        // An engine that can't keep words doesn't list any.
        let Some(words) = sources::options(cx).and_then(|options| options.words.clone()) else {
            return div();
        };
        let form = widgets::card_row(&theme, true)
            .child(
                div()
                    .flex_1()
                    .min_w(px(140.0))
                    .child(widgets::input_box(&theme, self.write.clone())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(140.0))
                    .child(widgets::input_box(&theme, self.heard.clone())),
            )
            .child(
                widgets::text_action(&theme, ActionTone::Outlined, tr(cx, msg::common::add))
                    .id("dictation-word-add")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| widgets::inline_error(&theme, error).w_full()),
            );
        let chips = (!words.is_empty()).then(|| {
            let chips = words.iter().enumerate();
            widgets::card_row(&theme, false).child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(chips.map(|(ix, word)| Self::chip(&theme, ix, word, cx))),
            )
        });
        let card = widgets::section_card(&theme)
            .mt_0()
            .child(form)
            .children(chips);
        widgets::group(
            &theme,
            tr(cx, msg::native::dictation_words),
            tr(cx, msg::native::dictation_words_about),
        )
        .child(card)
    }
}
