//! An Intern's Overview: its stage in its own colour, then its work, threads
//! and automations. The browser's is `features/interns/Overview.tsx`.
use super::*;
use zuse_protocol::presentation::intern_files::document_preview;
use zuse_viewport::intern_panel_parts::{OUTSET, own_color};

/// The stage under the panel's title bar and strip, which share its colour.
const STAGE_HEIGHT: f32 = 144.0;
/// With the offset below, wide eyes and an open mouth both stay inside the
/// stage, which would cut them flat.
const FACE: f32 = 148.0;
const PICTURE: f32 = 104.0;

/// `theme` for controls that sit on `fill`, where only `ink` reads.
fn on_color(theme: &Theme, (fill, ink): (gpui::Hsla, gpui::Hsla)) -> Theme {
    let wash = ink.opacity(0.14);
    Theme {
        bg: fill,
        surface_raised: fill.blend(wash),
        element_hover: wash,
        element_active: wash,
        border: ink.opacity(0.25),
        text_strong: ink,
        text: ink,
        text_muted: ink.opacity(0.72),
        text_faint: ink.opacity(0.6),
        ..theme.clone()
    }
}

impl Shell {
    /// The theme for what sits over the top of the Intern panel: the title
    /// bar's controls and the strip. The Overview wears the Intern's colour
    /// up there; every other page keeps the panel's own.
    pub(in crate::shell) fn intern_top_theme(&self, theme: &Theme, cx: &App) -> Theme {
        let stage = (self.intern_panel_on_right(cx)
            && self.intern_ui.panel_chat.is_some()
            && self.intern_ui.panel_chat == self.front_intern_chat(cx)
            && !self.intern_editor_open(cx)
            && *self.intern_ui.tabs.active() == InternPage::Section(InternTab::Overview))
        .then(|| self.selected_intern(cx))
        .flatten();
        match stage {
            Some(intern) => on_color(theme, own_color(&intern)),
            None => theme.clone(),
        }
    }

    pub(super) fn intern_overview(
        &mut self,
        intern: &Intern,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let computer = self.state.read(cx).cloud_intern_computer_status(&intern.id);
        let stage = self.intern_stage(intern, computer, cx);
        let issue = self.intern_setup_issue(intern, computer, theme, cx);
        let work = self.intern_issue_surface(intern, true, cx);
        // A task being written has the page to itself.
        let creating = self
            .intern_ui
            .issues
            .as_ref()
            .is_some_and(|panel| panel.read(cx).creating());
        let snapshot = self.intern_ui.snapshot;
        let automations =
            (!creating).then(|| self.intern_automations_section(intern, snapshot, theme, cx));
        div()
            .flex()
            .flex_col()
            .child(stage)
            .child(
                div()
                    .px(px(if creating { 16.0 } else { 16.0 - OUTSET }))
                    .pt(px(if creating { 16.0 } else { 8.0 }))
                    .pb(px(24.0))
                    .flex()
                    .flex_col()
                    .gap(px(20.0))
                    .children(issue.map(|issue| div().px(px(OUTSET)).pt(px(OUTSET)).child(issue)))
                    .child(work)
                    .children(automations),
            )
            .into_any_element()
    }

    /// The Intern itself: its face, its name and how it is doing, or what it
    /// is for when there is nothing out of the ordinary.
    fn intern_stage(
        &mut self,
        intern: &Intern,
        computer: Option<ComputerStatus>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let working = self
            .intern_thread_list(intern, true, cx)
            .iter()
            .filter(|entry| entry.mark == ThreadPhase::Working)
            .count();
        let status = match intern.status {
            InternStatus::Active => match working {
                0 => None,
                1 => Some("1 thread working".to_owned()),
                n => Some(format!("{n} threads working")),
            },
            InternStatus::Paused => Some("Paused".into()),
            InternStatus::Stopped => Some("Stopped".into()),
            InternStatus::Archived => Some("Archived".into()),
        };
        // Active is the normal state and says nothing. A cloud Intern's
        // computer always shows whether it is starting, running or asleep.
        let status = status
            .into_iter()
            .chain(computer.map(|computer| computer.label().to_owned()))
            .collect::<Vec<_>>()
            .join(" · ");
        let line = if status.is_empty() {
            document_preview(&intern.config.purpose)
        } else {
            Some(status.clone())
        };
        let face = super::super::intern_avatar::intern_face_in(
            self.intern_state(cx).read(cx),
            self.state.read(cx),
            intern,
            cx,
        )
        .on_own_color();
        let (fill, ink) = own_color(intern);
        let picture = zuse_viewport::intern_avatar::has_picture(&face);
        let face = if picture {
            zuse_viewport::intern_avatar::round_picture(&face, PICTURE)
                .right(px(16.0))
                .bottom(px(20.0))
        } else {
            intern_mascot(&face, FACE)
                .right(px(-10.0))
                .bottom(px(-10.0))
        };
        div()
            .debug_selector(|| "intern-stage".into())
            .relative()
            .h(px(STAGE_HEIGHT))
            .flex_none()
            .overflow_hidden()
            .bg(fill)
            .text_color(ink)
            .px(px(16.0))
            .pb(px(16.0))
            .flex()
            .flex_col()
            .justify_end()
            .child(face.absolute())
            .child(
                div()
                    .max_w(px(245.0))
                    .truncate()
                    .text_size(crate::typography::ui_rems(34.0))
                    .line_height(crate::typography::ui_rems(40.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(intern.config.name.clone()),
            )
            .child(
                div()
                    .when(!status.is_empty(), |d| {
                        d.debug_selector(|| "intern-overview-status".into())
                    })
                    .mt(px(2.0))
                    .h(crate::typography::ui_rems(19.0))
                    .max_w(px(235.0))
                    .truncate()
                    .text_size(crate::typography::ui_rems(13.0))
                    .line_height(crate::typography::ui_rems(19.0))
                    .text_color(ink.opacity(0.82))
                    .children(line.map(SensitiveText::new)),
            )
            .into_any_element()
    }
}
