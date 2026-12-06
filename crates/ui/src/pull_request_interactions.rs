use super::*;
use crate::composer::ComposerInputEvent;
use crate::localization::message as tr;
use gpui::Focusable;
use zuse_i18n::messages as msg;

/// Suggestions shown after typing @.
const MENTION_LIMIT: usize = 8;

/// Someone the comment can @mention, as the suggestion menu shows them.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MentionChoice {
    pub login: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    /// Their part in this pull request, when they have one.
    pub role: Option<&'static str>,
}

/// People matching `query` (login or name): the author, reviewers and
/// commenters first, then the repository's other assignable users. Logins
/// that start with the query lead; the viewer is left out.
pub(super) fn mention_candidates(detail: &ChangeRequestDetail, query: &str) -> Vec<MentionChoice> {
    let query = query.to_lowercase();
    let viewer = detail.viewer_login.as_deref().unwrap_or_default();
    let actor = |actor: &zuse_protocol::ChangeRequestActor, role| MentionChoice {
        login: actor.login.clone(),
        name: None,
        avatar_url: actor.avatar_url.clone(),
        role,
    };
    let participants = std::iter::once(actor(&detail.author, Some("Author")))
        .chain(
            detail
                .reviews
                .iter()
                .map(|review| actor(&review.author, Some("Reviewer"))),
        )
        .chain(
            detail
                .activity_comments()
                .map(|comment| actor(&comment.author, None)),
        );
    let teammates = detail.mentionable.iter().map(|person| MentionChoice {
        login: person.login.clone(),
        name: person.name.clone(),
        avatar_url: person.avatar_url.clone(),
        role: None,
    });
    let mut choices: Vec<MentionChoice> = Vec::new();
    for choice in participants.chain(teammates) {
        if choice.login.is_empty() || choice.login.eq_ignore_ascii_case(viewer) {
            continue;
        }
        match choices
            .iter_mut()
            .find(|seen| seen.login.eq_ignore_ascii_case(&choice.login))
        {
            // The first sighting keeps its place; later ones fill gaps.
            Some(seen) => {
                seen.name = seen.name.take().or(choice.name);
                seen.avatar_url = seen.avatar_url.take().or(choice.avatar_url);
                seen.role = seen.role.or(choice.role);
            }
            None => choices.push(choice),
        }
    }
    let matches = |choice: &MentionChoice| {
        choice.login.to_lowercase().contains(&query)
            || choice
                .name
                .as_ref()
                .is_some_and(|name| name.to_lowercase().contains(&query))
    };
    choices.retain(matches);
    // Stable: participants keep their lead within each group.
    choices.sort_by_key(|choice| !choice.login.to_lowercase().starts_with(&query));
    choices.truncate(MENTION_LIMIT);
    choices
}

impl PullRequestDetailPage {
    pub(super) fn comment_event(&mut self, event: &ComposerInputEvent, cx: &mut Context<Self>) {
        match event {
            ComposerInputEvent::Submitted | ComposerInputEvent::ModifiedSubmitted => {
                self.send_comment(cx)
            }
            ComposerInputEvent::Edited | ComposerInputEvent::CursorMoved => {
                if matches!(event, ComposerInputEvent::Edited) {
                    self.save_draft(cx);
                }
                let input = self.comment_input.read(cx);
                self.mention_token =
                    crate::composer::mention_token(input.text(), input.cursor_offset());
                self.mention_choices = match (&self.mention_token, &self.detail) {
                    (Some(token), Some(detail)) => mention_candidates(detail, &token.query),
                    _ => Vec::new(),
                };
                self.mention_index = 0;
                self.sync_mention_controls(cx);
            }
            ComposerInputEvent::MentionNavigate(delta) => {
                if !self.mention_choices.is_empty() {
                    self.mention_index = (self.mention_index as isize + delta)
                        .rem_euclid(self.mention_choices.len() as isize)
                        as usize;
                }
            }
            ComposerInputEvent::MentionAccept => self.accept_person(cx),
            ComposerInputEvent::MentionDismiss => {
                self.mention_token = None;
                self.mention_choices.clear();
                self.sync_mention_controls(cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn sync_mention_controls(&mut self, cx: &mut Context<Self>) {
        let open = self.mention_token.is_some();
        let selected = !self.mention_choices.is_empty();
        self.comment_input.update(cx, |input, cx| {
            input.set_mention_controls(open, selected, cx)
        });
    }

    fn accept_person(&mut self, cx: &mut Context<Self>) {
        if let (Some(token), Some(login)) = (
            self.mention_token.take(),
            self.mention_choices
                .get(self.mention_index)
                .map(|choice| choice.login.clone()),
        ) {
            self.comment_input.update(cx, |input, cx| {
                input.replace_plain_token(token.range, &format!("@{login}"), cx)
            });
        }
        self.mention_choices.clear();
        self.sync_mention_controls(cx);
    }

    fn send_comment(&mut self, cx: &mut Context<Self>) {
        let body = self.comment_input.read(cx).text().to_owned();
        if self.submission.is_some() || self.detail.is_none() || body.trim().is_empty() {
            return;
        }
        if body.len() > 60_000 {
            self.comment_error = Some("Comment is too long (maximum 60,000 bytes).".into());
            return;
        }
        let Some(route) = self.route(cx) else {
            self.comment_error =
                Some("Connect to the pull request’s device to send your comment.".into());
            return;
        };
        self.task = None;
        self.loading = false;
        self.comment_error = None;
        let key = (self.target.clone(), self.url.clone());
        let pending = self.cache.borrow().submissions.get(&key).cloned();
        if let Some(pending) = pending {
            self.observe_submission(pending, cx);
            return;
        }
        self.save_draft(cx);
        let submission = cx.new(|_| CommentSubmission {
            body: body.clone(),
            result: None,
        });
        self.cache
            .borrow_mut()
            .submissions
            .insert(key, submission.clone());
        self.observe_submission(submission.clone(), cx);
        let mut params = self.params(false);
        route.apply(&mut params);
        let engine = route.engine;
        params["body"] = body.clone().into();
        let (cache, target, url) = (self.cache.clone(), self.target.clone(), self.url.clone());
        // Detached: leaving the pull request neither stops the post nor loses
        // its outcome.
        cx.spawn(async move |_, cx| {
            let result = engine
                .client()
                .call(methods::POST_CHANGE_REQUEST_COMMENT, params)
                .await
                .map_err(|error| {
                    format!(
                        "Couldn’t confirm your comment was posted. {} Your draft is kept; check GitHub before sending again.",
                        super::failure_reason(&error)
                    )
                })
                .and_then(|value| {
                    serde_json::from_value::<zuse_protocol::ChangeRequestComment>(value).map_err(
                        |_| {
                            "Your comment was posted, but its reply couldn’t be read. Refresh to see it."
                                .to_owned()
                        },
                    )
                });
            let result = cx
                .background_executor()
                .spawn(async move {
                    result.map(|comment| {
                        let parsed =
                            super::super::pull_request_media::parse_description(&comment.body);
                        (comment, parsed)
                    })
                })
                .await;
            // Settle shared state before notifying any replacement view. A
            // completion owns only its submitted body, never later draft edits.
            {
                let mut cache = cache.borrow_mut();
                cache.submissions.remove(&(target.clone(), url.clone()));
                let matches_submission = cache.drafts.get(&(target.clone(), url.clone()))
                    .is_some_and(|(text, _)| text == &body);
                if result.is_ok() {
                    cache.evict(&target, &url);
                }
                if matches_submission {
                    match &result {
                        Ok(_) => cache.set_draft(&target, &url, "", None),
                        Err(error) => cache.set_draft(&target, &url, &body, Some(error.clone())),
                    }
                }
            }
            let _ = submission.update(cx, |submission, cx| {
                submission.result = Some(result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn observe_submission(
        &mut self,
        submission: Entity<CommentSubmission>,
        cx: &mut Context<Self>,
    ) {
        self.submission = Some(submission.clone());
        self.submission_subscription = Some(cx.observe(&submission, |page, submission, cx| {
            let submission = submission.read(cx);
            let Some(result) = submission.result.clone() else {
                return;
            };
            let body = submission.body.clone();
            page.submission = None;
            page.submission_subscription = None;
            match result {
                Ok((comment, parsed)) => {
                    // Discard any read started before the accepted write.
                    page.task = None;
                    page.loading = false;
                    if let Some(detail) = &mut page.detail {
                        if comment.id.is_empty()
                            || !detail
                                .comments
                                .iter()
                                .any(|existing| existing.id == comment.id)
                        {
                            page.activity_bodies.insert(detail.comments.len(), parsed);
                            detail.comments.push(comment);
                        }
                    } else {
                        page.load(true, cx);
                    }
                    if page.comment_input.read(cx).text() == body {
                        page.comment_input
                            .update(cx, |input, cx| input.set_text("", cx));
                    }
                    page.comment_error = None;
                    if let (Some(detail), Some(parsed)) = (&page.detail, &page.body) {
                        page.cache.borrow_mut().put(
                            page.target.clone(),
                            page.url.clone(),
                            DetailSnapshot {
                                discussion_loaded: page.discussion_loaded,
                                detail: detail.clone(),
                                body: parsed.clone(),
                                activity: page.activity_bodies.clone(),
                                fetched: page.fetched.unwrap_or_else(Instant::now),
                                detail_fetched: page.detail_fetched,
                                diff: page.diff.clone(),
                                diff_refresh_owed: page.diff_refresh_owed,
                            },
                        );
                    }
                }
                Err(error) => page.comment_error = Some(error),
            }
            page.save_draft(cx);
            page.refresh_from_board(cx);
            cx.notify();
        }));
    }

    /// Keep the unsent comment for the next visit to this pull request.
    fn save_draft(&self, cx: &App) {
        self.cache.borrow_mut().set_draft(
            &self.target,
            &self.url,
            self.comment_input.read(cx).text(),
            self.comment_error.clone(),
        );
    }

    pub(super) fn comment_composer(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let sending = self.submission.is_some();
        let narrow = self.page_width.is_some_and(|width| width < NARROW_PAGE);
        let can_send = !sending
            && self.detail.is_some()
            && !self.comment_input.read(cx).text().trim().is_empty();
        let mut stack = div().relative().flex().flex_col().gap(px(8.0));
        if let Some(submission) = &self.submission {
            let excerpt: String = submission
                .read(cx)
                .body
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(160)
                .collect();
            // A quiet status line above the composer: a spinner, then the
            // comment's opening words, faded.
            stack = stack.child(
                div()
                    .id("pr-comment-pending")
                    .debug_selector(|| "pr-comment-pending".into())
                    .px(px(16.0))
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(crate::loaders::mini_glyph_spinner(
                        "pr-comment-pending-spinner",
                        1.5,
                        theme.loader_glyph(),
                        cx.entity_id(),
                        cx,
                    ))
                    .child(
                        div()
                            .flex_none()
                            .child(tr(cx, msg::native::posting_comment)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_muted.opacity(0.7))
                            .child(excerpt),
                    ),
            );
        }
        if self.mention_token.is_some() {
            let popup_theme = theme.for_popup();
            let mut menu = crate::popover::popover_card(&popup_theme)
                .id("pr-mention-menu")
                .debug_selector(|| "pr-mention-menu".into())
                .w_full()
                .max_h(px(240.0))
                .overflow_y_scroll()
                .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                    page.mention_token = None;
                    page.mention_choices.clear();
                    page.sync_mention_controls(cx);
                    cx.notify();
                }));
            if self.mention_choices.is_empty() {
                menu = menu.child(
                    div()
                        .p(px(12.0))
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .child(tr(
                            cx,
                            msg::native::no_matching_participants_you_can_type_any_username,
                        )),
                );
            }
            for (index, choice) in self.mention_choices.iter().enumerate() {
                menu = menu.child(
                    crate::popover::menu_row(
                        &popup_theme,
                        index == self.mention_index,
                        format!("pr-mention-{}-{index}", cx.entity_id()),
                    )
                    .id(SharedString::from(format!("pr-mention-{index}")))
                    .debug_selector(move || format!("pr-mention-{index}"))
                    .w_full()
                    .child(super::super::pull_request_media::avatar_with_url(
                        &choice.login,
                        choice.avatar_url.as_deref(),
                        format!("pr-mention-avatar-{index}").into(),
                        18.0,
                        theme,
                    ))
                    .child(div().flex_none().child(choice.login.clone()))
                    .children(choice.name.clone().map(|name| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(popup_theme.text_muted)
                            .child(name)
                    }))
                    .child(div().flex_1())
                    .children(choice.role.map(|role| {
                        div()
                            .flex_none()
                            .text_size(crate::typography::text_xs())
                            .text_color(popup_theme.text_muted)
                            .child(role)
                    }))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|page, _, window, cx| {
                            window.focus(&page.comment_input.read(cx).focus_handle(cx), cx)
                        }),
                    )
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.mention_index = index;
                        page.accept_person(cx);
                        cx.notify();
                    })),
                );
            }
            stack = stack.child(crate::popover::full_width_menu_above(
                "pr-mention-popup",
                menu.into_any_element(),
                None,
            ));
        }
        let row_height = crate::composer::COMPACT_TOTAL_HEIGHT - crate::composer::PILL_BORDER_V;
        let mut surface = div()
            .id("pr-comment-surface")
            .debug_selector(|| "pr-comment-surface".into())
            .min_h(px(60.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.composer_surface_border())
            .bg(theme.composer_surface_bg())
            .flex()
            .flex_col()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|page, _, window, cx| {
                    window.focus(&page.comment_input.read(cx).focus_handle(cx), cx)
                }),
            );
        if let Some(error) = &self.comment_error {
            surface = surface.child(
                div()
                    .id("pr-comment-error")
                    .debug_selector(|| "pr-comment-error".into())
                    .px(px(16.0))
                    .pt(px(12.0))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.danger)
                    .child(error.clone()),
            );
        }
        surface = surface.child(
            div()
                .flex()
                .flex_col()
                .pl(px(16.0))
                .pr(px(8.0))
                .gap(px(crate::composer::ACTION_PRIMARY_GAP))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .w_full()
                        .min_h(px(26.0))
                        .max_h(px(140.0))
                        .py(px(8.0))
                        .flex()
                        .items_start()
                        .overflow_hidden()
                        .child(div().w_full().child(self.comment_input.clone())),
                )
                .child(
                    div()
                        .self_end()
                        .h(px(row_height))
                        .flex_none()
                        .flex()
                        .items_center()
                        .child(
                            // While `gh` posts, a spinner stands in for the arrow.
                            if sending {
                                div()
                                    .id("pr-send-comment")
                                    .size(px(28.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(crate::loaders::mini_glyph_spinner(
                                        "pr-send-spinner",
                                        1.5,
                                        theme.loader_glyph(),
                                        cx.entity_id(),
                                        cx,
                                    ))
                            } else {
                                crate::composer::send_circle("pr-send-comment", !can_send, theme)
                            }
                            .debug_selector(|| "pr-send-comment".into())
                            .role(gpui::Role::Button)
                            .aria_label(if sending {
                                "Sending comment"
                            } else {
                                "Send comment"
                            })
                            .tab_index(0)
                            .focus_visible(|style| style.border_2().border_color(theme.accent))
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    cx.stop_propagation();
                                    if can_send {
                                        page.send_comment(cx);
                                    }
                                },
                            )),
                        ),
                ),
        );
        stack = stack.child(crate::frost::frosted(6.0, 16.0, surface));
        // Docked in the flow between the content and the section navigation:
        // the content ends above it instead of scrolling behind two stacked
        // floating layers. Same column as the content, so their edges align.
        div()
            .id("pr-comment-dock")
            .debug_selector(|| "pr-comment-dock".into())
            .flex_none()
            .w_full()
            .pb(px(NAV_CLEARANCE))
            // The content column's gutter, so the dock lines up with the thread.
            .child(
                widgets::page_column()
                    .max_w(px(DETAIL_COLUMN_MAX))
                    .pt_0()
                    .pb_0()
                    .px(px(if narrow { NARROW_PAD_X } else { DETAIL_PAD_X } + 8.0))
                    .child(stack),
            )
            .into_any_element()
    }

    /// Start a paint pass over the page's Mermaid fences, sized to its column.
    pub(super) fn begin_diagram_frame(&mut self, window: &Window, cx: &mut Context<Self>) {
        let released = {
            let mut diagrams = self.diagrams.borrow_mut();
            let mut released = diagrams.begin_frame(crate::theme::style_generation());
            let column = self
                .page_width
                .unwrap_or(DETAIL_COLUMN_MAX)
                .min(DETAIL_COLUMN_MAX);
            released.extend(diagrams.set_view((column.max(1.0), 4096.0), window.scale_factor()));
            released
        };
        if !released.is_empty() {
            crate::image_media::release_media(released, cx);
        }
    }

    /// Draw requested diagrams one at a time off the UI thread. Pull request
    /// text is written by anyone, so the renderer's complexity limits apply.
    pub(super) fn ensure_diagram_worker(&mut self, cx: &mut Context<Self>) {
        if self.diagram_worker.is_some() || !self.diagrams.borrow_mut().take_new_requests() {
            return;
        }
        self.diagram_worker = Some(cx.spawn(async move |this, cx| {
            loop {
                let job = this.update(cx, |this, cx| {
                    let job = this.diagrams.borrow_mut().next_job();
                    if job.is_none() {
                        this.diagram_worker = None;
                    }
                    job.map(|code| {
                        (
                            code,
                            crate::markdown::mermaid::Palette::from_theme(Theme::of(cx)),
                            crate::theme::style_generation(),
                        )
                    })
                });
                let Ok(Some((code, palette, style))) = job else {
                    return;
                };
                let source = code.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let svg = crate::markdown::mermaid::render(&source, &palette)?;
                        crate::image_media::decode_image("image/svg+xml", svg.into_bytes())
                    })
                    .await;
                let finished = this.update(cx, |this, cx| {
                    let finished = this.diagrams.borrow_mut().finish(code, style, result);
                    if let Some((_, released)) = finished {
                        crate::image_media::release_media(released, cx);
                        cx.notify();
                    }
                });
                if finished.is_err() {
                    return;
                }
            }
        }));
    }

    pub(super) fn open_diagram(
        &mut self,
        source: crate::image_media::MediaImage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_diagram_zoom(cx);
        let viewport = window.viewport_size();
        let available = crate::markdown::mermaid_cache::MAX_RETAINED_BYTES
            .saturating_sub(self.diagrams.borrow().retained_bytes());
        let enlarged = source.enlarged(
            (
                f32::from(viewport.width) * 0.9,
                f32::from(viewport.height) * 0.85,
            ),
            window.scale_factor(),
            available,
            None,
        );
        self.image_previous_focus = window.focused(cx);
        self.image_preview = Some(
            crate::attachments::PreviewImage::new("Mermaid diagram", enlarged.image)
                .with_plate(crate::markdown::mermaid::Palette::plate(Theme::of(cx))),
        );
        self.diagram_zoom = Some(source);
        window.focus(&self.image_focus, cx);
        cx.notify();
    }

    /// Release a diagram lightbox's dedicated raster; the page's own preview
    /// stays with the diagram cache.
    pub(super) fn close_diagram_zoom(&mut self, cx: &mut gpui::App) {
        let Some(source) = self.diagram_zoom.take() else {
            return;
        };
        if let Some(preview) = self.image_preview.take()
            && !Arc::ptr_eq(&preview.image, &source.image)
        {
            cx.defer(move |cx| gpui::ImageSource::Image(preview.image).evict(None, cx));
        }
    }

    pub(super) fn close_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_diagram_zoom(cx);
        self.image_task = None;
        self.image_preview = None;
        self.image_failed = None;
        if let Some(focus) = self.image_previous_focus.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(super) fn open_image(&mut self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.image_failed = None;
        self.image_previous_focus = window.focused(cx);
        if let Some((cached_source, preview)) = &self.image_cached
            && cached_source == source
        {
            preview.viewer.reset();
            self.image_preview = Some(preview.clone());
            window.focus(&self.image_focus, cx);
            cx.notify();
            return;
        }
        let source = source.to_owned();
        let client = cx.http_client();
        window.focus(&self.image_focus, cx);
        self.image_task = Some(cx.spawn(async move |this, cx| {
            use futures::AsyncReadExt;
            let result: Result<_, ()> = async {
                let mut response = crate::pull_request_media::fetch_pr_image(client, &source)
                    .await
                    .map_err(|_| ())?;
                if !response.status().is_success() {
                    return Err(());
                }
                let mime = response
                    .headers()
                    .get("content-type")
                    .and_then(|h| h.to_str().ok())
                    .unwrap_or("image/png")
                    .to_owned();
                let mut bytes = Vec::new();
                response
                    .body_mut()
                    .take(20 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .await
                    .map_err(|_| ())?;
                cx.background_executor()
                    .spawn(async move { crate::image_media::decode_image(&mime, bytes) })
                    .await
                    .map_err(|_| ())
            }
            .await;
            let _ = this.update(cx, |page, cx| {
                page.image_task = None;
                match result {
                    Ok(image) => {
                        let preview = crate::attachments::PreviewImage::new(
                            "Pull request image",
                            image.image,
                        );
                        page.image_cached = Some((source, preview.clone()));
                        page.image_preview = Some(preview);
                    }
                    Err(()) => page.image_failed = Some(source),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pull_request_test_support::{self as fixture, ScriptedRpc};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[gpui::test]
    fn merge_comment_posts_only_after_github_accepts_the_merge(cx: &mut gpui::TestAppContext) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        let merges = Arc::new(AtomicUsize::new(0));
        let posts = Arc::new(AtomicUsize::new(0));
        let posted = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let rpc = {
            let (merges, posts, posted) = (merges.clone(), posts.clone(), posted.clone());
            ScriptedRpc::new(move |method, params| {
                let (merges, posts, posted) = (merges.clone(), posts.clone(), posted.clone());
                async move {
                    match method.as_str() {
                        methods::UPDATE_CHANGE_REQUEST_AT_HEAD => {
                            // The first attempt is refused; later ones go through.
                            let refusal = (merges.fetch_add(1, Ordering::SeqCst) == 0)
                                .then_some("Required checks have not passed");
                            zuse_rpc::RpcReply::value(&serde_json::json!({ "refusal": refusal }))
                        }
                        methods::POST_CHANGE_REQUEST_COMMENT => {
                            // The first post fails; the next one lands.
                            if posts.fetch_add(1, Ordering::SeqCst) == 0 {
                                return Err(zuse_rpc::RpcError::Failed("offline".into()));
                            }
                            let body = params["body"].as_str().unwrap().to_owned();
                            posted.lock().unwrap().push(body.clone());
                            zuse_rpc::RpcReply::value(&zuse_protocol::ChangeRequestComment {
                                body,
                                ..Default::default()
                            })
                        }
                        _ => Err(zuse_rpc::RpcError::Failed("offline".into())),
                    }
                }
            })
        };
        let cache: Rc<RefCell<PullRequestCache>> = Default::default();
        let key = (
            Some("device".to_owned()),
            "https://github.com/a/b/pull/1".to_owned(),
        );
        let (page, cx) = cx.add_window_view(|window, cx| {
            let state = fixture::state(cx, None);
            let mut page = PullRequestDetailPage::new(
                state.clone(),
                "https://github.com/a/b/pull/1".into(),
                Some("device".into()),
                cache.clone(),
                None,
                window,
                cx,
            );
            state.update(cx, |state, _| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(rpc.client()))
            });
            page.detail = Some(ChangeRequestDetail {
                url: "https://github.com/a/b/pull/1".into(),
                state: "OPEN".into(),
                // GitHub hasn't assessed it yet: Merge still goes through.
                mergeable: "UNKNOWN".into(),
                head_ref_oid: "a".repeat(40),
                ..Default::default()
            });
            page.body = Some(crate::markdown::parse_full(""));
            page.error = None;
            page
        });
        let merge = |page: &Entity<PullRequestDetailPage>, cx: &mut gpui::VisualTestContext| {
            page.update(cx, |page, cx| {
                assert!(super::summary::merge_goes_through(
                    page.detail.as_ref().unwrap()
                ));
                page.submit_merge(
                    zuse_protocol::ChangeRequestUpdate::Merge {
                        method: zuse_protocol::ChangeRequestMergeMethod::Squash,
                    },
                    cx,
                );
            });
        };
        let settle = |page: &Entity<PullRequestDetailPage>, cx: &mut gpui::VisualTestContext| {
            rpc.settle(cx, &runtime, |cx| {
                page.read_with(cx, |page, _| !page.updating_pr)
            });
        };
        // A draft in the comment box is the reader's own; merging never
        // touches it.
        page.update(cx, |page, cx| {
            page.comment_input
                .update(cx, |input, cx| input.set_text("Review later", cx));
            page.merge_comment
                .update(cx, |input, cx| input.set_text("Shipping it", cx))
        });
        merge(&page, cx);
        settle(&page, cx);
        page.read_with(cx, |page, cx| {
            assert!(
                posted.lock().unwrap().is_empty(),
                "a refused merge posts nothing"
            );
            assert_eq!(posts.load(Ordering::SeqCst), 0);
            assert_eq!(page.merge_comment.read(cx).text(), "Shipping it");
            assert!(page.update_notice.is_some());
        });
        // Accepted, but the post fails: the comment stays in the menu and
        // in the kept copy, and the notice says so.
        merge(&page, cx);
        settle(&page, cx);
        page.read_with(cx, |page, cx| {
            assert_eq!(posts.load(Ordering::SeqCst), 1);
            assert_eq!(page.merge_comment.read(cx).text(), "Shipping it");
            assert!(
                page.update_notice
                    .as_deref()
                    .is_some_and(|n| n.contains("comment wasn't posted"))
            );
            assert_eq!(page.comment_input.read(cx).text(), "Review later");
        });
        assert_eq!(
            cache.borrow().merge_comments.get(&key).map(String::as_str),
            Some("Shipping it")
        );
        // Accepted and posted: the menu and the kept copy clear.
        merge(&page, cx);
        settle(&page, cx);
        page.read_with(cx, |page, cx| {
            assert_eq!(*posted.lock().unwrap(), ["Shipping it"]);
            assert!(page.merge_comment.read(cx).is_empty());
            assert_eq!(
                page.comment_input.read(cx).text(),
                "Review later",
                "the comment box is untouched"
            );
        });
        assert!(cache.borrow().merge_comments.get(&key).is_none());
        assert_eq!(merges.load(Ordering::SeqCst), 3);
    }

    /// A merge whose page closes before GitHub answers still posts its
    /// comment, and a reopened page finds a comment that didn't post.
    #[gpui::test]
    fn merge_comment_outlives_its_page(cx: &mut gpui::TestAppContext) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        let posted = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let rpc = {
            let posted = posted.clone();
            ScriptedRpc::new(move |method, params| {
                let posted = posted.clone();
                async move {
                    match method.as_str() {
                        methods::UPDATE_CHANGE_REQUEST_AT_HEAD => {
                            zuse_rpc::RpcReply::value(&serde_json::json!({ "refusal": null }))
                        }
                        methods::POST_CHANGE_REQUEST_COMMENT => {
                            posted
                                .lock()
                                .unwrap()
                                .push(params["body"].as_str().unwrap().to_owned());
                            zuse_rpc::RpcReply::value(
                                &zuse_protocol::ChangeRequestComment::default(),
                            )
                        }
                        _ => Err(zuse_rpc::RpcError::Failed("offline".into())),
                    }
                }
            })
        };
        let cache: Rc<RefCell<PullRequestCache>> = Default::default();
        let url = "https://github.com/a/b/pull/1";
        let window = cx.add_window(|window, cx| {
            let state = fixture::state(cx, None);
            state.update(cx, |state, _| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(rpc.client()))
            });
            let mut page = PullRequestDetailPage::new(
                state,
                url.into(),
                Some("device".into()),
                cache.clone(),
                None,
                window,
                cx,
            );
            page.detail = Some(ChangeRequestDetail {
                url: url.into(),
                state: "OPEN".into(),
                mergeable: "MERGEABLE".into(),
                head_ref_oid: "a".repeat(40),
                ..Default::default()
            });
            page.error = None;
            page
        });
        window
            .update(cx, |page, _, cx| {
                page.merge_comment
                    .update(cx, |input, cx| input.set_text("Thanks!", cx));
                page.submit_merge(
                    zuse_protocol::ChangeRequestUpdate::Merge {
                        method: zuse_protocol::ChangeRequestMergeMethod::Squash,
                    },
                    cx,
                );
            })
            .unwrap();
        // The page goes away while the merge is in flight.
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        rpc.settle(cx, &runtime, |_| !posted.lock().unwrap().is_empty());
        cx.run_until_parked();
        assert_eq!(*posted.lock().unwrap(), ["Thanks!"]);
        assert!(cache.borrow().merge_comments.is_empty());
        // A comment kept from a failed post comes back with the page.
        cache.borrow_mut().merge_comments.insert(
            (Some("device".to_owned()), url.to_owned()),
            "Kept".to_owned(),
        );
        let (page, cx) = cx.add_window_view(|window, cx| {
            let state = fixture::state(cx, None);
            PullRequestDetailPage::new(
                state,
                url.into(),
                Some("device".into()),
                cache.clone(),
                None,
                window,
                cx,
            )
        });
        page.read_with(cx, |page, cx| {
            assert_eq!(page.merge_comment.read(cx).text(), "Kept")
        });
    }

    /// Once the pull request has merged the merge menu is gone, so a
    /// comment that never posted is offered to the comment box instead,
    /// after the draft already there.
    #[gpui::test]
    fn unposted_merge_comment_moves_to_the_comment_box_after_merging(
        cx: &mut gpui::TestAppContext,
    ) {
        fixture::init(cx);
        let cache: Rc<RefCell<PullRequestCache>> = Default::default();
        let url = "https://github.com/a/b/pull/1";
        let key = (Some("device".to_owned()), url.to_owned());
        cache
            .borrow_mut()
            .merge_comments
            .insert(key.clone(), "Shipping it".to_owned());
        let (page, cx) = cx.add_window_view(|window, cx| {
            let state = fixture::state(cx, None);
            let mut page = PullRequestDetailPage::new(
                state,
                url.into(),
                Some("device".into()),
                cache.clone(),
                None,
                window,
                cx,
            );
            page.detail = Some(ChangeRequestDetail {
                url: url.into(),
                state: "OPEN".into(),
                head_ref_oid: "a".repeat(40),
                ..Default::default()
            });
            page.body = Some(crate::markdown::parse_full(""));
            page.loading = false;
            page.error = None;
            page
        });
        page.update(cx, |page, cx| {
            page.comment_input
                .update(cx, |input, cx| input.set_text("Review later", cx));
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("pr-merge-comment-recovery").is_none(),
            "an open pull request keeps it in the merge menu"
        );
        page.update(cx, |page, cx| {
            page.detail.as_mut().unwrap().state = "MERGED".into();
            cx.notify();
        });
        cx.run_until_parked();
        let move_button = cx
            .debug_bounds("pr-merge-comment-move")
            .expect("a merged pull request offers the comment");
        cx.simulate_click(move_button.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        page.read_with(cx, |page, cx| {
            assert_eq!(
                page.comment_input.read(cx).text(),
                "Review later\n\nShipping it"
            );
            assert!(page.merge_comment.read(cx).is_empty());
        });
        assert!(cache.borrow().merge_comments.get(&key).is_none());
        assert!(cx.debug_bounds("pr-merge-comment-recovery").is_none());
    }

    /// An engine that never answers the merge comment can't leave the page
    /// busy: the post times out like the update, and the comment stays kept.
    #[gpui::test]
    fn a_silent_merge_comment_times_out_and_stays_kept(cx: &mut gpui::TestAppContext) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        let started = Arc::new(AtomicUsize::new(0));
        let rpc = {
            let started = started.clone();
            ScriptedRpc::new(move |method, _| {
                let started = started.clone();
                async move {
                    match method.as_str() {
                        methods::UPDATE_CHANGE_REQUEST_AT_HEAD => {
                            zuse_rpc::RpcReply::value(&serde_json::json!({ "refusal": null }))
                        }
                        methods::POST_CHANGE_REQUEST_COMMENT => {
                            started.fetch_add(1, Ordering::SeqCst);
                            futures::future::pending().await
                        }
                        _ => Err(zuse_rpc::RpcError::Failed("offline".into())),
                    }
                }
            })
        };
        let cache: Rc<RefCell<PullRequestCache>> = Default::default();
        let url = "https://github.com/a/b/pull/1";
        let (page, cx) = cx.add_window_view(|window, cx| {
            let state = fixture::state(cx, None);
            state.update(cx, |state, _| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(rpc.client()))
            });
            let mut page = PullRequestDetailPage::new(
                state,
                url.into(),
                Some("device".into()),
                cache.clone(),
                None,
                window,
                cx,
            );
            page.detail = Some(ChangeRequestDetail {
                url: url.into(),
                state: "OPEN".into(),
                mergeable: "MERGEABLE".into(),
                head_ref_oid: "a".repeat(40),
                ..Default::default()
            });
            page.error = None;
            page
        });
        page.update(cx, |page, cx| {
            page.merge_comment
                .update(cx, |input, cx| input.set_text("Thanks!", cx));
            page.submit_merge(
                zuse_protocol::ChangeRequestUpdate::Merge {
                    method: zuse_protocol::ChangeRequestMergeMethod::Squash,
                },
                cx,
            );
        });
        rpc.settle(cx, &runtime, |_| started.load(Ordering::SeqCst) == 1);
        assert!(page.read_with(cx, |page, _| page.updating_pr));
        cx.executor().advance_clock(Duration::from_secs(61));
        cx.run_until_parked();
        page.read_with(cx, |page, cx| {
            assert!(!page.updating_pr, "the page is free again");
            assert!(
                page.update_notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("timed out")),
                "{:?}",
                page.update_notice
            );
            assert_eq!(page.merge_comment.read(cx).text(), "Thanks!");
        });
        assert_eq!(
            cache
                .borrow()
                .merge_comments
                .get(&(Some("device".to_owned()), url.to_owned()))
                .map(String::as_str),
            Some("Thanks!")
        );
        assert_eq!(started.load(Ordering::SeqCst), 1, "never retried");
    }

    fn comment_rpc(calls: Arc<AtomicUsize>) -> Arc<ScriptedRpc> {
        ScriptedRpc::new(move |method, params| {
            let calls = calls.clone();
            async move {
                assert_eq!(method.as_str(), methods::POST_CHANGE_REQUEST_COMMENT);
                assert_eq!(params["targetDeviceId"], "device");
                let attempt = calls.fetch_add(1, Ordering::SeqCst);
                if attempt % 2 == 1 {
                    return Err(zuse_rpc::RpcError::Failed("offline".into()));
                }
                zuse_rpc::RpcReply::value(&zuse_protocol::ChangeRequestComment {
                    body: params["body"].as_str().unwrap().into(),
                    author: zuse_protocol::ChangeRequestActor {
                        login: "writer".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })
            }
        })
    }

    #[gpui::test]
    fn pull_request_image_lightbox_reuses_cached_image_and_closes_with_escape(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::http_client::{FakeHttpClient, Response};
        let raster = image::RgbaImage::from_pixel(200, 100, image::Rgba([120, 160, 210, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        raster.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let bytes = png.into_inner();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let client = FakeHttpClient::create(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            let bytes = bytes.clone();
            async move {
                Ok(Response::builder()
                    .status(200)
                    .header("content-type", "image/png")
                    .body(bytes.into())
                    .unwrap())
            }
        });
        cx.update(|cx| {
            cx.set_global(Theme::default());
            cx.set_http_client(client);
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            let state = fixture::state(cx, None);
            PullRequestDetailPage::new(
                state,
                "https://github.com/a/b/pull/1".into(),
                None,
                Default::default(),
                None,
                window,
                cx,
            )
        });
        for _ in 0..2 {
            cx.update(|window, cx| {
                page.update(cx, |page, cx| {
                    page.open_image("https://example.com/a.png", window, cx)
                })
            });
            cx.run_until_parked();
            assert!(page.read_with(cx, |page, _| page.image_preview.is_some()));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            assert!(page.read_with(cx, |page, _| page.image_preview.is_none()));
        }
    }

    #[test]
    fn mentions_offer_participants_then_teammates_without_the_viewer() {
        let actor = |login: &str| zuse_protocol::ChangeRequestActor {
            login: login.into(),
            ..Default::default()
        };
        let person = |login: &str, name: Option<&str>| zuse_protocol::ChangeRequestPerson {
            login: login.into(),
            name: name.map(Into::into),
            avatar_url: Some(format!("https://avatars.example/{login}")),
        };
        let detail = ChangeRequestDetail {
            author: actor("octocat"),
            reviews: vec![zuse_protocol::ChangeRequestComment {
                author: actor("reviewer"),
                ..Default::default()
            }],
            viewer_login: Some("me".into()),
            mentionable: vec![
                person("aaron", Some("Aaron Teammate")),
                person("me", None),
                person("Reviewer", Some("Rae Viewer")),
                person("zed", Some("Octavia Zed")),
            ],
            ..Default::default()
        };
        let logins = |query: &str| -> Vec<String> {
            mention_candidates(&detail, query)
                .into_iter()
                .map(|choice| choice.login)
                .collect()
        };
        assert_eq!(logins(""), ["octocat", "reviewer", "aaron", "zed"]);
        // Login prefixes lead; a name match follows.
        assert_eq!(logins("oct"), ["octocat", "zed"]);
        assert_eq!(logins("me"), Vec::<String>::new());
        let reviewer = mention_candidates(&detail, "rev").remove(0);
        assert_eq!(reviewer.role, Some("Reviewer"));
        assert_eq!(reviewer.name.as_deref(), Some("Rae Viewer"));
        assert!(reviewer.avatar_url.is_some());
    }

    #[gpui::test]
    fn pull_request_comment_preserves_mentions_drafts_and_prevents_duplicate_submission(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        let calls = Arc::new(AtomicUsize::new(0));
        let rpc = comment_rpc(calls.clone());
        let (page, cx) = cx.add_window_view(|window, cx| {
            let state = fixture::state(cx, None);
            let mut page = PullRequestDetailPage::new(
                state.clone(),
                "https://github.com/a/b/pull/1".into(),
                Some("device".into()),
                Default::default(),
                None,
                window,
                cx,
            );
            state.update(cx, |state, _| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(rpc.client()))
            });
            page.detail = Some(ChangeRequestDetail {
                author: zuse_protocol::ChangeRequestActor {
                    login: "octocat".into(),
                    ..Default::default()
                },
                ..Default::default()
            });
            page.body = Some(crate::markdown::parse_full(""));
            page.error = None;
            page.tab = Tab::Activity;
            page
        });
        page.update(cx, |page, cx| {
            page.comment_input
                .update(cx, |input, cx| input.set_text("Hello @oct", cx));
            page.comment_event(&ComposerInputEvent::Edited, cx);
            let logins: Vec<_> = page
                .mention_choices
                .iter()
                .map(|choice| choice.login.as_str())
                .collect();
            assert_eq!(logins, ["octocat"]);
        });
        cx.run_until_parked();
        let menu = cx.debug_bounds("pr-mention-menu").unwrap();
        let composer = cx.debug_bounds("pr-comment-surface").unwrap();
        assert!(
            menu.bottom() <= composer.top(),
            "mentions float above the input"
        );
        assert_eq!(menu.left(), composer.left());
        assert_eq!(menu.right(), composer.right());
        page.update(cx, |page, cx| {
            page.comment_event(&ComposerInputEvent::MentionAccept, cx);
            assert_eq!(page.comment_input.read(cx).text(), "Hello @octocat ");
            page.send_comment(cx);
            page.send_comment(cx);
        });
        rpc.settle(cx, &runtime, |cx| {
            page.read_with(cx, |page, _| page.submission.is_none())
        });
        page.update(cx, |page, cx| {
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert!(page.comment_input.read(cx).text().is_empty());
            assert_eq!(
                page.detail.as_ref().unwrap().comments[0].body,
                "Hello @octocat "
            );
            assert_eq!(page.activity_bodies.len(), 1);
            page.comment_input
                .update(cx, |input, cx| input.set_text("Keep this draft", cx));
            page.send_comment(cx);
        });
        rpc.settle(cx, &runtime, |cx| {
            page.read_with(cx, |page, _| page.submission.is_none())
        });
        page.read_with(cx, |page, cx| {
            assert_eq!(calls.load(Ordering::SeqCst), 2);
            assert_eq!(page.comment_input.read(cx).text(), "Keep this draft");
            assert!(page.comment_error.is_some());
            assert_eq!(page.detail.as_ref().unwrap().comments.len(), 1);
        });
    }

    #[gpui::test]
    fn pull_request_pending_comment_is_shared_across_reopening(cx: &mut gpui::TestAppContext) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        for succeeds in [true, false] {
            let calls = Arc::new(AtomicUsize::new(0));
            let release = Arc::new(tokio::sync::Notify::new());
            let rpc = ScriptedRpc::new({
                let calls = calls.clone();
                let release = release.clone();
                move |method, params| {
                    let calls = calls.clone();
                    let release = release.clone();
                    async move {
                        assert_eq!(method, methods::POST_CHANGE_REQUEST_COMMENT);
                        assert_eq!(params["body"], "Submitted A");
                        calls.fetch_add(1, Ordering::SeqCst);
                        release.notified().await;
                        if !succeeds {
                            return Err(zuse_rpc::RpcError::Failed("offline".into()));
                        }
                        zuse_rpc::RpcReply::value(&zuse_protocol::ChangeRequestComment {
                            body: "Submitted A".into(),
                            ..Default::default()
                        })
                    }
                }
            });
            let cache = Rc::new(RefCell::new(PullRequestCache::default()));
            let state = cx.update(|cx| fixture::state(cx, Some(rpc.client())));
            let url = "https://github.com/a/b/pull/1";
            cache.borrow_mut().put(
                None,
                url.into(),
                DetailSnapshot {
                    discussion_loaded: true,
                    detail: ChangeRequestDetail::default(),
                    body: crate::markdown::parse_full(""),
                    activity: Vec::new(),
                    fetched: Instant::now(),
                    detail_fetched: Some(Instant::now()),
                    diff: None,
                    diff_refresh_owed: false,
                },
            );
            let open = |cx: &mut gpui::TestAppContext| {
                cx.add_window(|window, cx| {
                    PullRequestDetailPage::new(
                        state.clone(),
                        url.into(),
                        None,
                        cache.clone(),
                        None,
                        window,
                        cx,
                    )
                })
            };
            let first = open(cx);
            first
                .update(cx, |page, _, cx| {
                    page.comment_input
                        .update(cx, |input, cx| input.set_text("Submitted A", cx));
                    page.send_comment(cx);
                })
                .unwrap();
            rpc.settle(cx, &runtime, |_| calls.load(Ordering::SeqCst) == 1);
            first
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
            cx.run_until_parked();
            let reopened = open(cx);
            reopened
                .update(cx, |page, _, cx| {
                    assert!(page.submission.is_some());
                    assert_eq!(page.comment_input.read(cx).text(), "Submitted A");
                    page.send_comment(cx);
                    page.comment_input
                        .update(cx, |input, cx| input.set_text("Newer B", cx));
                    page.comment_event(&ComposerInputEvent::Edited, cx);
                    page.send_comment(cx);
                })
                .unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            release.notify_one();
            rpc.settle(cx, &runtime, |cx| {
                reopened
                    .update(cx, |page, _, _| page.submission.is_none())
                    .unwrap()
            });
            reopened
                .update(cx, |page, window, cx| {
                    assert_eq!(page.comment_input.read(cx).text(), "Newer B");
                    assert_eq!(
                        page.detail.as_ref().unwrap().comments.len(),
                        usize::from(succeeds)
                    );
                    assert_eq!(page.comment_error.is_some(), !succeeds);
                    window.remove_window();
                })
                .unwrap();
            cx.run_until_parked();
            assert!(cache.borrow().submissions.is_empty());
            assert_eq!(cache.borrow().drafts[&(None, url.into())].0, "Newer B");
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        }
    }

    #[gpui::test]
    fn pull_request_comment_outlives_the_view_and_a_failed_one_returns_as_a_draft(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        let calls = Arc::new(AtomicUsize::new(0));
        let rpc = comment_rpc(calls.clone());
        let url = "https://github.com/a/b/pull/1";
        let target = Some("device".to_owned());
        let cache = Rc::new(RefCell::new(PullRequestCache::default()));
        let state = cx.update(|cx| fixture::state(cx, Some(rpc.client())));
        let open = |cx: &mut gpui::TestAppContext| {
            cache.borrow_mut().put(
                target.clone(),
                url.into(),
                DetailSnapshot {
                    discussion_loaded: true,
                    detail: ChangeRequestDetail::default(),
                    body: crate::markdown::parse_full(""),
                    activity: Vec::new(),
                    fetched: Instant::now(),
                    detail_fetched: Some(Instant::now()),
                    diff: None,
                    diff_refresh_owed: false,
                },
            );
            cx.add_window(|window, cx| {
                PullRequestDetailPage::new(
                    state.clone(),
                    url.into(),
                    target.clone(),
                    cache.clone(),
                    None,
                    window,
                    cx,
                )
            })
        };
        // Each pair covers a successful and failed post. Closing happens
        // before the transport is polled, so completion is always detached.
        for newer in [None, Some("Newer draft"), Some("")] {
            for succeeds in [true, false] {
                let window = open(cx);
                window
                    .update(cx, |page, window, cx| {
                        page.comment_input
                            .update(cx, |input, cx| input.set_text("Submitted", cx));
                        page.send_comment(cx);
                        if let Some(newer) = newer {
                            page.comment_input
                                .update(cx, |input, cx| input.set_text(newer, cx));
                            page.comment_event(&ComposerInputEvent::Edited, cx);
                        }
                        window.remove_window();
                    })
                    .unwrap();
                // The detached task owns the only other cache reference.
                // Wait for it to finish, including parsing and cache writes.
                rpc.settle(cx, &runtime, |_| Rc::strong_count(&cache) == 1);
                assert_eq!(cache.borrow().entries.is_empty(), succeeds);
                let expected = newer.unwrap_or(if succeeds { "" } else { "Submitted" });
                let window = open(cx);
                window
                    .update(cx, |page, window, cx| {
                        assert_eq!(page.comment_input.read(cx).text(), expected);
                        assert_eq!(page.comment_error.is_some(), !succeeds && newer.is_none());
                        window.remove_window();
                    })
                    .unwrap();
                cx.run_until_parked();
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 6);
    }
}
