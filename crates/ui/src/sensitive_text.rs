//! Turns hiding sensitive text on and off on this computer, and shows that it
//! is on. [`zuse_viewport::privacy`] says what is hidden and how it looks.
use crate::{
    icons::{self, icon},
    localization::message as tr,
    settings::{
        self, SavePolicy,
        widgets::{ActionTone, text_action},
    },
    theme::{self, Theme},
    tooltip::TooltipExt as _,
    typography,
};
use gpui::{App, Div, Hsla, Role, SharedString, Stateful, Svg, div, prelude::*, px};
use zuse_i18n::messages as msg;
use zuse_viewport::privacy;

/// The button that shows the text again, wherever a window has it.
const SHOW: &str = "sensitive-text-hidden";

/// Hides sensitive text or shows it again. The choice outlasts a restart.
pub fn set_hidden(hidden: bool, cx: &mut App) {
    privacy::set_hidden(hidden, cx);
    settings::update(SavePolicy::Immediate, cx, |settings| {
        settings.hide_sensitive_text = hidden;
    });
}

pub fn toggle(cx: &mut App) {
    set_hidden(!privacy::is_hidden(cx), cx);
}

/// The closed eye in a window's top right corner while sensitive text is
/// hidden. A click shows the text again.
pub(crate) fn eye(tip: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let theme = Theme::of(cx);
    let hover = wash(0.2, theme);
    crate::shell::header_icon_button_base(SHOW, closed_eye(14., theme), |_, _, cx| toggle(cx))
        .role(Role::Button)
        .aria_label(tr(cx, msg::native::show_sensitive_text))
        .bg(wash(0.12, theme))
        .hover(move |button| button.bg(hover))
        .tip(tip)
}

/// Gives a window without a title bar of ours a row for the [`eye`].
pub(crate) fn with_eye_row(window: Div, cx: &App) -> Div {
    const HEIGHT: f32 = 32.;
    if !privacy::is_hidden(cx) {
        return window;
    }
    window.pt(px(HEIGHT)).child(
        div()
            .absolute()
            .top_0()
            .right(px(8.))
            .h(px(HEIGHT))
            .flex()
            .items_center()
            .child(eye(tr(cx, msg::native::show_sensitive_text), cx)),
    )
}

/// While sensitive text is hidden, covers a window whose view can't hide its
/// own. The view still runs, because it may send and connect as it renders.
pub(crate) fn cover_window(view: impl IntoElement, cx: &App) -> Div {
    let hidden = privacy::is_hidden(cx);
    div()
        .size_full()
        .when(hidden, |window| window.child(cover(cx)))
        .child(
            div()
                .size_full()
                .when(hidden, |view| view.hidden())
                .child(view),
        )
}

fn cover(cx: &App) -> Div {
    let theme = Theme::of(cx);
    let show = tr(cx, msg::native::show_sensitive_text);
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .bg(theme.bg)
        .font_family(theme.font_sans.clone())
        .text_size(typography::text_sm())
        .text_color(theme.text_muted)
        .child(
            div()
                .size(px(44.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .bg(wash(0.12, theme))
                .child(closed_eye(22., theme)),
        )
        .child(
            div()
                .mt(px(16.))
                .mb(px(20.))
                .child(tr(cx, msg::native::window_covered)),
        )
        .child(
            text_action(theme, ActionTone::Outlined, show.clone())
                .id(SHOW)
                .debug_selector(|| SHOW.into())
                .role(Role::Button)
                .aria_label(show)
                .tab_index(0)
                .on_click(|_, _, cx| toggle(cx)),
        )
}

fn closed_eye(size: f32, theme: &Theme) -> Svg {
    icon(icons::EYE_CLOSED)
        .size(px(size))
        .text_color(theme.accent)
}

/// Opaque, because some windows have a picture behind the eye.
fn wash(strength: f32, theme: &Theme) -> Hsla {
    theme::flatten(theme.accent.opacity(strength), theme.bg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Entity, Modifiers, Render, TestAppContext, Window};
    use std::{cell::Cell, rc::Rc};

    const TEXT: &str = "text-of-the-view";

    struct OlderView(Rc<Cell<bool>>);
    impl Render for OlderView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.set(true);
            div().size_full().debug_selector(|| TEXT.into())
        }
    }

    struct Host(Entity<OlderView>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            cover_window(self.0.clone(), cx)
        }
    }

    #[gpui::test]
    fn a_covered_window_runs_on_but_draws_nothing_of_its_own(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            cx.set_global(Theme::default());
            settings::init(Default::default(), dir.path(), cx);
            set_hidden(true, cx);
        });
        let ran = Rc::new(Cell::new(false));
        let view = cx.new(|_| OlderView(ran.clone()));
        let (_, cx) = cx.add_window_view(|_, _| Host(view));
        assert!(ran.get());
        assert!(cx.debug_bounds(TEXT).is_none());

        let show = cx.debug_bounds(SHOW).expect("the cover's button");
        cx.simulate_click(show.center(), Modifiers::default());
        cx.run_until_parked();
        assert!(!cx.update(|_, cx| privacy::is_hidden(cx)));
        assert!(cx.debug_bounds(SHOW).is_none());
        assert!(cx.debug_bounds(TEXT).is_some());
    }
}
