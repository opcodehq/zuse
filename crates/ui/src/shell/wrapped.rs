//! Where Wrapped shows up in the window: its card in the sidebar around the
//! new year, and the story itself in place of the app while it is told.
use super::*;
use crate::wrapped::{Source, Wrapped, WrappedEvent};
use zuse_protocol::interns::InternAvatar;
use zuse_protocol::wrapped::Edition;
use zuse_viewport::intern_avatar::intern_avatar;

impl Shell {
    pub(super) fn wrapped_edition() -> Edition {
        Edition::on(chrono::Local::now().date_naive())
    }

    pub(super) fn open_wrapped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sources = self
            .usage_computers(None, cx)
            .into_iter()
            .map(|computer| Source {
                controller: computer
                    .online
                    .then(|| self.usage_controller(Some(&computer.id), cx))
                    .flatten(),
                device: computer.id,
                label: computer.label,
            })
            .collect();
        let year = Self::wrapped_edition().year;
        let wrapped = cx.new(|cx| Wrapped::new(year, sources, cx));
        wrapped.update(cx, |wrapped, cx| wrapped.focus(window, cx));
        cx.subscribe_in(&wrapped, window, |this, _, WrappedEvent::Close, _, cx| {
            this.wrapped = None;
            this.focus_composer(cx);
            cx.notify();
        })
        .detach();
        self.set_voice_stage_open(false, cx);
        self.wrapped = Some(wrapped);
        cx.notify();
    }

    /// The whole window while the story is told. Like the bedtime lock it
    /// replaces the app, so no shortcut reaches what is behind it.
    pub(super) fn render_wrapped(
        &mut self,
        wrapped: Entity<Wrapped>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_time = None;
        let ground = Theme::of(cx).bg;
        self.render_takeover("wrapped-root", ground, wrapped, window, cx)
    }

    /// Announces the story from late December to mid January, until dismissed.
    pub(super) fn render_wrapped_card(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let edition = Self::wrapped_edition();
        if !edition.announced || self.settings.wrapped_dismissed_year == Some(edition.year) {
            return None;
        }
        let year = edition.year.to_string();
        let title = tr(cx, |l| msg::wrapped::entry_title(l, year.as_str()));
        let hide = tr(cx, msg::wrapped::hide);
        let ring = theme.text;
        let accent_ink = gpui::rgb(0x10110c);
        let peeking = ["ace", "hex"].map(|mascot| {
            let avatar = InternAvatar {
                mascot: mascot.into(),
                color: "violet".into(),
            };
            div().ml(px(-8.)).child(intern_avatar(&avatar, 46.))
        });
        Some(
            div()
                .id("wrapped-card")
                .debug_selector(|| "wrapped-card".into())
                .flex_none()
                .role(gpui::Role::Button)
                .aria_label(tr(cx, |l| msg::wrapped::open(l, year.as_str())))
                .tab_index(0)
                .relative()
                .overflow_hidden()
                .mx(px(Theme::SPACE_SM))
                .my(px(Theme::SPACE_XS))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(10.))
                .border_1()
                .border_color(gpui::rgb(0xe6f451))
                .bg(gpui::rgb(0xe6f451))
                .text_color(accent_ink)
                .cursor_pointer()
                .hover(|el| el.opacity(0.92))
                .focus_visible(move |el| el.border_color(ring))
                .on_click(cx.listener(|this, _, window, cx| this.open_wrapped(window, cx)))
                .child(
                    div()
                        .absolute()
                        .right(px(26.))
                        .bottom(px(-14.))
                        .flex()
                        .children(peeking),
                )
                .child(
                    div()
                        .pr(px(22.))
                        .text_size(crate::typography::text_sm())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .pr(px(104.))
                        .text_size(crate::typography::text_xs())
                        .child(tr(cx, msg::wrapped::entry_detail)),
                )
                .child(
                    div()
                        .id("wrapped-card-hide")
                        .role(gpui::Role::Button)
                        .aria_label(hide.clone())
                        .tab_index(0)
                        .absolute()
                        .top(px(7.))
                        .right(px(7.))
                        .size(px(18.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|el| el.bg(gpui::black().opacity(0.1)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.settings.wrapped_dismissed_year = Some(edition.year);
                            this.schedule_save(cx);
                            cx.notify();
                        }))
                        .tip(hide)
                        .child(icon(icons::CLOSE).size(px(9.)).text_color(accent_ink)),
                )
                .into_any_element(),
        )
    }
}
