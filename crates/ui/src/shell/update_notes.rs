//! The hover card on the sidebar update pill: the update's status plus what
//! the offered release changes.

use crate::theme::Theme;
use gpui::{
    Context, FontWeight, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::*, px,
};
use zuse_update::ReleaseNotesSection;

/// Enough to judge the release at a glance; the link has the rest.
const MAX_ITEMS: usize = 4;

pub(super) struct UpdateNotesCard {
    pub status: SharedString,
    pub version: String,
    pub sections: Vec<ReleaseNotesSection>,
}

impl Render for UpdateNotesCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx);
        let url = zuse_update::release_page(&self.version);
        let total: usize = self.sections.iter().map(|s| s.items.len()).sum();
        let mut remaining = MAX_ITEMS;
        let mut changes = div().w_full().min_w_0().flex().flex_col().gap(px(12.0));
        for section in &self.sections {
            if remaining == 0 {
                break;
            }
            let shown = section.items.len().min(remaining);
            if shown == 0 {
                continue;
            }
            remaining -= shown;
            changes = changes.child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(section.title.clone()),
                    )
                    .children(section.items[..shown].iter().map(|item| {
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_start()
                            .gap(px(8.0))
                            .child(div().flex_none().text_color(theme.text_muted).child("•"))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .line_clamp(2)
                                    .text_ellipsis()
                                    .text_color(theme.text)
                                    .child(item.clone()),
                            )
                    })),
            );
        }
        let hidden = total.saturating_sub(MAX_ITEMS);
        let card = crate::popover::glass_surface(theme, div())
            .occlude()
            .w(px(340.0))
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .rounded(px(crate::popover::CARD_RADIUS))
            .font_family(theme.font_sans.clone())
            .text_size(crate::typography::text_xs())
            .line_height(crate::typography::ui_rems(17.0))
            .text_color(theme.text_muted)
            .child(div().w_full().min_w_0().child(self.status.clone()))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(crate::typography::text_xs())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(format!("What's new in v{}", self.version)),
            )
            .child(changes)
            .child(
                div()
                    .w_full()
                    .pt(px(10.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(if hidden > 0 {
                        format!("+{hidden} more")
                    } else {
                        String::new()
                    })
                    .child(
                        div()
                            .id("update-notes-release-page")
                            .cursor_pointer()
                            .role(gpui::Role::Link)
                            .text_color(theme.accent)
                            .hover(|el| el.underline())
                            .child("Full release notes")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
            );
        crate::frost::floating_glass(crate::popover::CARD_RADIUS, crate::frost::MENU_BLUR, card)
    }
}
