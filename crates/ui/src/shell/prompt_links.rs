//! Prompt links in the window: opening one as a new-chat draft, and copying
//! one. A link's prompt goes straight into an empty draft; it is shown whole
//! first when a draft is waiting, or when the message box would not show all
//! of it. Nothing here sends, or touches access, branch or worktree.
use zuse_protocol::HarnessId;
use zuse_protocol::prompt_link::{LinkedRepository, PromptLink, PromptLinkError};

use super::*;
use crate::state::MissingRepository;
use crate::toast::ToastKind;

/// A link's prompt, shown before it becomes a draft.
pub(super) struct PromptReview {
    link: PromptLink,
    /// A draft is waiting where the prompt would go.
    draft: bool,
    /// Keyboard focus, so Escape closes the dialog; taken on first render.
    focus: FocusHandle,
    focus_pending: bool,
}

/// What to do with a draft that is already there.
#[derive(Clone, Copy, PartialEq)]
enum Placing {
    /// None was seen; ask if one turns up.
    IntoEmpty,
    After,
    Instead,
}

impl Shell {
    /// Turn the link the app was opened with into a draft, once there is a
    /// window to show it in and the projects are known.
    pub(super) fn open_pending_prompt_link(&mut self, cx: &mut Context<Self>) {
        if !self.state.read(cx).spaces_synced || !self.composer_on_screen(cx) {
            return;
        }
        let link = match self.state.update(cx, |state, _| state.take_prompt_link()) {
            Some(Ok(link)) => link,
            Some(Err(error)) => {
                let notice = match error {
                    PromptLinkError::NoPrompt => msg::native::prompt_link_no_prompt,
                    PromptLinkError::TooLong => msg::native::prompt_link_too_long,
                    PromptLinkError::OnlyHidden => msg::native::prompt_link_only_hidden,
                    PromptLinkError::UnreadableRepository => {
                        msg::native::prompt_link_bad_repository
                    }
                };
                self.show_notice(ToastKind::Error, tr(cx, notice), cx);
                return;
            }
            None => return,
        };
        let draft = self.chat_surface.read(cx).new_chat_draft_waits(cx);
        if draft
            || link.hidden_characters > 0
            || crate::composer::linked_prompt::shortens_addresses(&link.prompt)
        {
            self.review_prompt_link(link, draft, cx);
        } else {
            self.place_prompt_link(link, Placing::IntoEmpty, cx);
        }
    }

    fn review_prompt_link(&mut self, link: PromptLink, draft: bool, cx: &mut Context<Self>) {
        self.prompt_review = Some(PromptReview {
            link,
            draft,
            focus: cx.focus_handle(),
            focus_pending: true,
        });
        cx.notify();
    }

    pub(super) fn close_prompt_review(&mut self, cx: &mut Context<Self>) {
        self.prompt_review = None;
        self.focus_composer(cx);
        cx.notify();
    }

    fn place_reviewed_prompt(&mut self, placing: Placing, cx: &mut Context<Self>) {
        if let Some(review) = self.prompt_review.take() {
            self.place_prompt_link(review.link, placing, cx);
        }
    }

    fn place_prompt_link(&mut self, link: PromptLink, placing: Placing, cx: &mut Context<Self>) {
        match &link.repository {
            Some(repository) => self.open_linked_project(repository, cx),
            None => self.open_new_session(None, cx),
        }
        // The composer changes to the new chat's draft once this update ends.
        let shell = cx.entity();
        cx.defer(move |cx| shell.update(cx, |shell, cx| shell.place_in_canvas(link, placing, cx)));
    }

    fn place_in_canvas(&mut self, link: PromptLink, placing: Placing, cx: &mut Context<Self>) {
        if !self.canvas_in_front(cx) {
            let notice = tr(cx, msg::native::prompt_link_no_chat);
            self.show_notice(ToastKind::Error, notice, cx);
            return;
        }
        let composer = self.chat(cx).composer().clone();
        if placing == Placing::IntoEmpty && composer.read(cx).has_draft(cx) {
            self.review_prompt_link(link, true, cx);
            return;
        }
        composer.update(cx, |composer, cx| {
            composer.place_linked_prompt(link.prompt, placing == Placing::Instead, cx);
            let pickers = composer.pickers().clone();
            pickers.update(cx, |pickers, cx| {
                pickers.use_linked_run(link.agent, link.model, cx)
            });
        });
    }

    /// A new chat in the project that is a checkout of `repository`, where
    /// the sidebar's "New chat in project" would start it. Without one, the
    /// composer offers to clone it or choose its folder.
    fn open_linked_project(&mut self, repository: &LinkedRepository, cx: &mut Context<Self>) {
        use zuse_protocol::presentation::repository_checkout;
        let (own, cloud) = {
            let state = self.state.read(cx);
            let own = state
                .local_device_id
                .as_deref()
                .and_then(|device| repository_checkout(&state.spaces, device, &repository.key))
                .map(|space| space.id.clone());
            let cloud = crate::cloud_destination::matching_project(
                &repository.key,
                state.cloud_sidebar_projects_slice(cx),
            )
            .filter(|project| project["canCreate"] != false)
            .cloned();
            (own, cloud)
        };
        let elsewhere = self.sidebar_project_spaces(cx).into_iter().find(|space| {
            repository_checkout(
                std::slice::from_ref(space),
                &space.device_id,
                &repository.key,
            )
            .is_some()
                && self.sidebar_project_online(space, cx)
        });
        if own.is_none()
            && let Some(space) = elsewhere
        {
            self.open_shared_project_session(space, None, cx);
        } else if own.is_some() || cloud.is_some() {
            self.open_new_chat_in_project_on(crate::computers::LOCAL, cloud, own, cx);
        } else {
            self.open_new_session(None, cx);
            let missing = MissingRepository::new(&repository.key, Some(&repository.clone_url));
            if let Some(missing) = missing {
                let pickers = self.chat(cx).composer().read(cx).pickers().clone();
                pickers.update(cx, |pickers, cx| {
                    pickers.open_linked_repository(missing, cx)
                });
            }
        }
    }

    /// Copy a link to the draft in front, with its project, agent and model
    /// when `run` is asked for. The prompt alone never names a project.
    pub(super) fn copy_draft_link(&mut self, run: bool, cx: &mut Context<Self>) {
        let composer = self.conversation_composer(cx);
        let Some((text, more)) = composer.read(cx).linkable_draft(cx) else {
            return;
        };
        copy_prompt_link(&text, more, cx, |link, cx| {
            if run {
                let pickers = composer.read(cx).pickers().clone();
                pickers.read(cx).describe_in_link(link, cx);
            }
        });
    }

    pub(super) fn render_prompt_review(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let review = self.prompt_review.as_mut()?;
        if std::mem::take(&mut review.focus_pending) {
            window.focus(&review.focus, cx);
        }
        let review = self.prompt_review.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let (title, body): (String, String) = if review.draft {
            (
                tr(cx, msg::native::prompt_link_draft_title),
                tr(cx, msg::native::prompt_link_draft_body),
            )
        } else {
            (
                tr(cx, msg::native::prompt_link_review_title),
                tr(cx, msg::native::prompt_link_review_body),
            )
        };
        let link = &review.link;
        let hidden = (link.hidden_characters > 0).then(|| {
            tr(cx, |l| {
                msg::native::prompt_link_hidden_plural(l, link.hidden_characters)
            })
        });
        let shortened = crate::composer::linked_prompt::shortens_addresses(&link.prompt)
            .then(|| tr(cx, msg::native::prompt_link_addresses));
        let warnings = hidden.into_iter().chain(shortened).map(|text| {
            div()
                .mt(px(10.))
                .flex()
                .items_start()
                .gap(px(7.))
                .text_size(crate::typography::text_sm())
                .line_height(px(18.))
                .text_color(theme.text)
                .child(
                    icon(crate::icons::DANGER_TRIANGLE)
                        .flex_none()
                        .mt(px(2.))
                        .size(px(14.))
                        .text_color(theme.warning),
                )
                .child(div().flex_1().min_w_0().child(text))
        });
        let prompt = div()
            .id("prompt-review-text")
            .mt(px(14.))
            .max_h((viewport.height - px(360.)).clamp(px(96.), px(320.)))
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(theme.hairline(0.05))
            .text_size(crate::typography::text_md())
            .line_height(px(20.))
            .text_color(theme.text)
            .child(SensitiveText::new(link.prompt.clone()));
        let detail = |mark: AnyElement, name: String| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .child(mark)
                .child(div().min_w_0().truncate().child(name))
        };
        let project = link.repository.as_ref().map(|repository| {
            let mark = crate::icons::brand_icon(crate::icons::FOLDER, 14., theme.text_muted);
            detail(mark, repository.name.clone())
        });
        let run = linked_run_look(link).map(|(mark, tint, name)| {
            let mark = crate::icons::brand_icon(mark, 14., tint.unwrap_or(theme.text_muted));
            detail(mark, name)
        });
        let details: Vec<_> = project.into_iter().chain(run).collect();
        let action = |label: String, id: &'static str, primary: bool| {
            if primary {
                popover::btn_primary(&theme, &label).id(id)
            } else {
                popover::btn_ghost(&theme, &label, id).id(id)
            }
        };
        let place = |placing| {
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                this.place_reviewed_prompt(placing, cx)
            })
        };
        let footer = popover::dialog_footer(&theme).child(
            action(tr(cx, msg::common::cancel), "prompt-review-cancel", false)
                .on_click(cx.listener(|this, _, _, cx| this.close_prompt_review(cx))),
        );
        let footer = if review.draft {
            footer
                .child(
                    action(
                        tr(cx, msg::native::prompt_link_replace),
                        "prompt-review-replace",
                        false,
                    )
                    .on_click(place(Placing::Instead)),
                )
                .child(
                    action(
                        tr(cx, msg::native::prompt_link_add),
                        "prompt-review-add",
                        true,
                    )
                    .on_click(place(Placing::After)),
                )
        } else {
            footer.child(
                action(
                    tr(cx, msg::native::prompt_link_use),
                    "prompt-review-use",
                    true,
                )
                .on_click(place(Placing::IntoEmpty)),
            )
        };
        let card = popover::dialog_card(&theme)
            .id("prompt-review")
            .track_focus(&review.focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_prompt_review(cx);
                }
            }))
            .w(px(520.))
            .child(popover::dialog_title(&theme, &title))
            .child(popover::dialog_body(&theme, body).mt(px(4.)))
            .children(warnings)
            .child(prompt)
            .when(!details.is_empty(), |card| {
                card.child(
                    div()
                        .mt(px(12.))
                        .flex()
                        .flex_wrap()
                        .gap_x(px(16.))
                        .gap_y(px(4.))
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text)
                        .children(details),
                )
            })
            .child(footer)
            .into_any_element();
        Some(popover::modal("prompt-review-modal", viewport, card))
    }
}

/// The mark, its tint and the name of the agent and model `link` asks for, as
/// the message box shows a pick.
fn linked_run_look(link: &PromptLink) -> Option<(&'static str, Option<gpui::Hsla>, String)> {
    let asked = link.model.as_ref().or(link.agent.as_ref())?;
    let agent = link.agent.clone();
    let Some(harness) = agent.and_then(|agent| HarnessId::try_from(agent).ok()) else {
        return Some((crate::icons::BOT, None, asked.clone()));
    };
    let (mark, tint) = crate::pickers::harness_brand_icon(harness);
    let name = match &link.model {
        Some(model) => zuse_model::AgentIdentity {
            harness,
            model: Some(model.clone()),
        }
        .label(),
        None if matches!(harness, HarnessId::CustomAcp(_)) => asked.clone(),
        None => crate::pickers::harness_display_name(harness).to_owned(),
    };
    Some((mark, tint, name))
}

impl ChatSurface {
    /// Whether an unsent new chat is waiting in the message box in front or
    /// in this computer's own.
    fn new_chat_draft_waits(&self, cx: &App) -> bool {
        self.chat
            .composer()
            .read(cx)
            .key_has_draft(&self.unsent_canvas_key(cx), cx)
            || self.chat.own_composer.read(cx).key_has_draft("", cx)
    }
}

/// Copy a link to `text`, or say why it can't be one. `more`: something the
/// link can't carry goes with the text.
pub(crate) fn copy_prompt_link(
    text: &str,
    more: bool,
    cx: &mut App,
    describe: impl FnOnce(&mut PromptLink, &App),
) {
    match PromptLink::new(text) {
        Ok(mut link) => {
            describe(&mut link, cx);
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.web_url()));
            let copied = if more {
                msg::native::prompt_link_copied_text
            } else {
                msg::native::prompt_link_copied
            };
            let notice = tr(cx, copied);
            crate::toast::show(cx, ToastKind::Success, notice);
        }
        Err(error) => {
            let notice = match error {
                PromptLinkError::TooLong => msg::native::prompt_link_copy_too_long,
                _ => msg::native::prompt_link_copy_empty,
            };
            let notice = tr(cx, notice);
            crate::toast::show(cx, ToastKind::Error, notice);
        }
    }
}

#[cfg(test)]
mod tests;
