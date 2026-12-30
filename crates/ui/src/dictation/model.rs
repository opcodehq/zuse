use super::{
    setup,
    sources::{self, Offer},
    words::Words,
};
use crate::localization::message as tr;
use crate::{
    popover,
    settings::{self, widgets},
    theme::Theme,
};
use gpui::{App, Context, Entity, Global, Task, Window, div, prelude::*, px};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use zuse_i18n::messages as msg;
use zuse_protocol::dictation::DictationSource;
struct VoiceGlobal {
    card: Entity<VoiceCard>,
}
impl Global for VoiceGlobal {}
pub(crate) fn init(_root: PathBuf, cx: &mut App) {
    let sources = super::sources::shared(cx);
    let card = cx.new(|cx| {
        cx.observe(&sources, |_, _, cx| cx.notify()).detach();
        VoiceCard {
            scroll: widgets::PageScroll::default(),
            inputs: Inputs::default(),
            input_select: widgets::SelectState::default(),
            source_select: widgets::SelectState::default(),
            shortcut: None,
            words: None,
        }
    });
    cx.set_global(VoiceGlobal { card });
}
pub(crate) fn enabled(cx: &App) -> bool {
    settings::current(cx).dictation_enabled
}
pub(crate) fn card(cx: &mut App) -> Entity<VoiceCard> {
    if !cx.has_global::<VoiceGlobal>() {
        init(PathBuf::new(), cx);
    }
    cx.global::<VoiceGlobal>().card.clone()
}
pub(crate) struct VoiceCard {
    scroll: widgets::PageScroll,
    inputs: Inputs,
    input_select: widgets::SelectState,
    source_select: widgets::SelectState,
    shortcut: Option<Entity<settings::shortcuts::ShortcutField>>,
    words: Option<Entity<Words>>,
}
/// Microphones as last enumerated, refreshed off the UI thread while the page
/// is visible so newly connected devices appear.
#[derive(Default)]
struct Inputs {
    devices: Vec<zuse_voice::InputDevice>,
    default: Option<String>,
    checked: Option<Instant>,
    task: Option<Task<()>>,
}
const INPUT_REFRESH: Duration = Duration::from_secs(3);
impl popover::ScrollRailHost for VoiceCard {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }
    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}
impl VoiceCard {
    /// "Transcribe with": off, or who listens, with where the audio goes.
    fn source_row(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let chosen = enabled(cx).then(|| sources::chosen(cx)).flatten();
        let mut listed: Vec<DictationSource> = sources::options(cx)
            .map(|options| options.options.iter().map(|option| option.source).collect())
            .unwrap_or_default();
        listed.retain(|source| *source != DictationSource::Unknown);
        // A choice that isn't available now stays visible.
        listed.extend(chosen.filter(|source| !listed.contains(source)));
        let selected = chosen.and_then(|source| listed.iter().position(|item| *item == source));
        let mut options = vec![widgets::SelectOption::new(tr(
            cx,
            msg::settings::settings_page_off,
        ))];
        options.extend(listed.iter().map(|source| {
            let (name, note) = setup::describe(*source, cx);
            widgets::SelectOption::new(name).note(note)
        }));
        let note = match (chosen, &sources::shared(cx).read(cx).offer) {
            (Some(DictationSource::Codex), Offer::Options(options))
                if options.get(DictationSource::Codex).is_none() =>
            {
                Some(tr(cx, msg::native::dictation_codex_missing))
            }
            (Some(source), Offer::Options(options))
                if source.on_device() && options.get(source).is_none() =>
            {
                Some(tr(cx, msg::native::dictation_none))
            }
            (Some(source), _) => Some(setup::describe(source, cx).1),
            (None, Offer::Outdated) => Some(tr(cx, msg::native::dictation_outdated)),
            (None, Offer::Options(options)) if options.options.is_empty() => {
                Some(tr(cx, msg::native::dictation_none))
            }
            (None, _) => None,
        };
        let label = tr(cx, msg::native::dictation_listener);
        let control = widgets::select(
            "voice-transcribe-with",
            label.clone(),
            theme,
            |card: &mut Self| &mut card.source_select,
        )
        .options(options, selected.map_or(0, |ix| ix + 1))
        .width(200.0)
        .menu_width(320.0)
        .on_select(move |_, ix, _, cx| {
            match ix.checked_sub(1).and_then(|ix| listed.get(ix)) {
                Some(source) => sources::choose(*source, cx),
                None => sources::turn_off(cx),
            }
            cx.refresh_windows();
        })
        .render(&self.source_select, cx);
        widgets::card_row(theme, true)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex()
                    .flex_col()
                    .child(widgets::row_title(theme, label))
                    .children(
                        note.map(|note| widgets::meta_line(theme, vec![note.into_any_element()])),
                    ),
            )
            .child(control)
    }

    fn refresh_inputs(&mut self, cx: &mut Context<Self>) {
        if self.inputs.task.is_some()
            || self
                .inputs
                .checked
                .is_some_and(|at| at.elapsed() < INPUT_REFRESH)
        {
            return;
        }
        let scan = cx.background_executor().spawn(async {
            (
                zuse_voice::input_devices(),
                zuse_voice::default_input_device(),
            )
        });
        self.inputs.task = Some(cx.spawn(async move |this, cx| {
            let (devices, default) = scan.await;
            this.update(cx, |this, cx| {
                let changed = this.inputs.devices != devices || this.inputs.default != default;
                this.inputs.devices = devices;
                this.inputs.default = default;
                this.inputs.checked = Some(Instant::now());
                if changed {
                    cx.notify();
                }
            })
            .ok();
            // A static settings page otherwise has no reason to render again,
            // so checking the age only in render misses hot-plugged devices.
            // Invalidate once when the scan expires. Only a visible card starts
            // the next scan, so leaving Settings does not keep polling devices.
            cx.background_executor().timer(INPUT_REFRESH).await;
            this.update(cx, |this, cx| {
                this.inputs.task = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Options for the microphone select and the index of the current one. A
    /// saved device that is unplugged stays listed so the choice is visible;
    /// recording falls back to the system default meanwhile.
    fn input_options(&self, saved: Option<&str>) -> (Vec<widgets::SelectOption>, usize) {
        let default_name = self.inputs.default.as_ref().and_then(|id| {
            self.inputs
                .devices
                .iter()
                .find(|d| &d.id == id)
                .map(|d| d.name.clone())
        });
        let mut options = vec![match default_name {
            Some(name) => widgets::SelectOption::new("System default").detail(name),
            None => widgets::SelectOption::new("System default"),
        }];
        options.extend(
            self.inputs
                .devices
                .iter()
                .map(|d| widgets::SelectOption::new(d.name.clone())),
        );
        let selected = match saved {
            None => 0,
            Some(id) => match self.inputs.devices.iter().position(|d| d.id == id) {
                Some(ix) => ix + 1,
                None => {
                    options.push(widgets::SelectOption::new("Disconnected microphone"));
                    options.len() - 1
                }
            },
        };
        (options, selected)
    }
}
impl Render for VoiceCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        sources::refresh(cx);
        let source_row = self.source_row(&theme, cx);
        let enabled = enabled(cx);
        let model_row = sources::chosen(cx)
            .filter(|_| enabled)
            .and_then(|source| sources::options(cx)?.get(source).copied())
            .and_then(|option| setup::row(&theme, option, cx));
        let microphone_row = enabled.then(|| {
            self.refresh_inputs(cx);
            let saved = settings::current(cx).dictation_input.clone();
            let (options, selected) = self.input_options(saved.as_deref());
            let ids: Vec<Option<String>> = std::iter::once(None)
                .chain(self.inputs.devices.iter().map(|d| Some(d.id.clone())))
                .chain(std::iter::once(saved))
                .collect();
            let control = widgets::select(
                "voice-microphone",
                "Microphone",
                &theme,
                |card: &mut Self| &mut card.input_select,
            )
            .options(options, selected)
            .width(200.0)
            .on_select(move |_, ix, _, cx| {
                let input = ids.get(ix).cloned().flatten();
                settings::update(settings::SavePolicy::Immediate, cx, |s| {
                    s.dictation_input = input
                });
                cx.notify();
            })
            .render(&self.input_select, cx);
            widgets::card_row(&theme, false)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .child(widgets::row_title(&theme, tr(cx, msg::native::microphone))),
                )
                .child(control)
        });
        // Always visible so the hold shortcut can be rebound.
        let shortcut_row = {
            let field = self
                .shortcut
                .get_or_insert_with(|| {
                    cx.new(|cx| {
                        settings::shortcuts::ShortcutField::new(
                            settings::ShortcutId::ToggleDictation,
                            cx,
                        )
                    })
                })
                .clone();
            widgets::card_row(&theme, false)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .flex()
                        .flex_col()
                        .child(widgets::row_title(&theme, tr(cx, msg::native::shortcut)))
                        .child(widgets::meta_line(
                            &theme,
                            vec![tr(cx, msg::native::dictation_shortcut).into_any_element()],
                        )),
                )
                .child(field)
        };
        let words = self
            .words
            .get_or_insert_with(|| cx.new(|cx| Words::new(window, cx)))
            .clone();
        let scrollbar = popover::rail(self, "voice-page-scrollbar", &theme, cx);
        div()
            .id("voice-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.scroll.set_list_hovered(*hovered) {
                    cx.notify();
                }
            }))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("voice-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::settings_page_column(window)
                                .child(widgets::section_title(
                                    &theme,
                                    &tr(cx, msg::native::voice),
                                    &tr(cx, msg::native::dictation_about),
                                ))
                                .child(
                                    widgets::section_stack()
                                        .child(
                                            widgets::group(
                                                &theme,
                                                tr(cx, msg::native::dictation),
                                                tr(cx, msg::native::dictation_how),
                                            )
                                            .child(
                                                widgets::section_card(&theme)
                                                    .mt_0()
                                                    .child(source_row)
                                                    .children(model_row)
                                                    .children(microphone_row)
                                                    .child(shortcut_row),
                                            ),
                                        )
                                        .child(words),
                                ),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}
