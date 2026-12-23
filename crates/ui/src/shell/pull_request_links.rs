//! Pull requests linked to chats, for the session card: the account-wide list
//! this computer's engine keeps, followed while connected.
use super::*;
use std::collections::HashMap;
use std::time::Instant;
use zuse_protocol::pull_request_links::OwnedPullRequest;

#[derive(Default)]
pub(super) struct PullRequestLinks {
    pub(super) owned: Vec<OwnedPullRequest>,
    task: Option<Task<()>>,
    metadata: std::collections::HashMap<String, LinkedPrMetadata>,
    metadata_refresh: Option<Task<()>>,
    metadata_generation: u64,
    metadata_wake: std::sync::Arc<tokio::sync::Notify>,
}

impl Shell {
    pub(super) fn refresh_pull_request_links(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if !matches!(state.connection, ConnectionStatus::Ready) {
            self.pull_request_links = PullRequestLinks::default();
            return;
        }
        self.sync_linked_pr_metadata(cx);
        let state = self.state.read(cx);
        if self.pull_request_links.task.is_some() {
            return;
        }
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        self.pull_request_links.task = Some(cx.spawn(async move |this, cx| {
            let mut delay = 1;
            loop {
                match engine
                    .client()
                    .subscribe_checked(methods::WATCH_PULL_REQUEST_LINKS, serde_json::json!({}))
                    .await
                {
                    Ok(mut stream) => {
                        while let Some(value) = stream.recv().await {
                            let Ok(owned) = serde_json::from_value::<Vec<OwnedPullRequest>>(value)
                            else {
                                break;
                            };
                            if this
                                .update(cx, |shell, cx| {
                                    shell.pull_request_links.owned = owned;
                                    shell.sync_linked_pr_metadata(cx);
                                    cx.notify();
                                })
                                .is_err()
                            {
                                return;
                            }
                            delay = 1;
                        }
                    }
                    Err(zuse_rpc::RpcError::UnknownMethod(_)) => return,
                    Err(_) => {}
                }
                cx.background_executor()
                    .timer(Duration::from_secs(delay))
                    .await;
                delay = (delay * 2).min(60);
            }
        }));
    }
}

/// A PR row is independent of its checkout; cloud computers can be asleep.
#[derive(Clone)]
pub(super) struct LinkedPrRow {
    pub(super) url: String,
    pub(super) title: String,
    pub(super) number: u64,
    pub(super) state: String,
    pub(super) draft: bool,
}

/// The window's linked pull requests as a chat area reads them.
#[derive(Clone, Default)]
pub(super) struct LinkedPrSnapshot {
    pub(super) owned: Vec<OwnedPullRequest>,
    pub(super) details: std::collections::HashMap<String, zuse_protocol::ChangeRequestDetail>,
}

/// The pull requests linked to a sidebar row: owned by its chat, or found
/// on its branch by an older engine.
fn linked_pr_rows(owned: &[OwnedPullRequest], state: &AppState, row: &str) -> Vec<LinkedPrRow> {
    let id = RowId::parse(row);
    let mut rows: Vec<_> = owned
        .iter()
        .filter(|pr| linked_pr_matches(pr, &id))
        .map(|pr| LinkedPrRow {
            url: pr.url.clone(),
            title: pr.title.clone(),
            number: pr.number,
            state: pr.state.to_ascii_uppercase(),
            draft: pr.draft,
        })
        .collect();
    // Retain branch discovery for older engines and PRs not yet claimed.
    if let Some(chat) = id
        .chat()
        .and_then(|id| state.chats.iter().find(|chat| chat.id == id))
        && let Some(pr) = state.change_request_for_chat(chat)
        && !rows.iter().any(|row| row.url == pr.url)
    {
        rows.push(LinkedPrRow {
            url: pr.url.clone(),
            title: pr.title.clone(),
            number: pr.number,
            state: match pr.state {
                zuse_protocol::ChangeRequestState::Open => "OPEN",
                zuse_protocol::ChangeRequestState::Closed => "CLOSED",
                zuse_protocol::ChangeRequestState::Merged => "MERGED",
            }
            .into(),
            draft: pr.is_draft,
        });
    }
    rows.sort_by(|a, b| a.url.cmp(&b.url));
    rows.dedup_by(|a, b| a.url == b.url);
    rows
}

struct LinkedPrMetadata {
    detail: Option<zuse_protocol::ChangeRequestDetail>,
    route: crate::state::PullRequestRoute,
    generation: u64,
    attempted_at: Option<Instant>,
}

/// At most four one-shot reads, with unseen keys ahead of retries. No watch slots are held.
fn summary_batch<'a>(
    attempts: impl Iterator<Item = (&'a String, Option<Instant>)>,
    now: Instant,
) -> Vec<String> {
    let mut due: Vec<_> = attempts
        .filter(|(_, attempted)| {
            attempted.is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(60))
        })
        .collect();
    due.sort_by(|(a_key, a_time), (b_key, b_time)| {
        a_time.cmp(b_time).then_with(|| a_key.cmp(b_key))
    });
    due.into_iter()
        .take(4)
        .map(|(key, _)| key.clone())
        .collect()
}

fn linked_pr_matches(pr: &OwnedPullRequest, row: &RowId) -> bool {
    match row {
        RowId::Chat(chat) => pr.workspace_id.is_none() && pr.chat_id() == Some(chat.as_str()),
        RowId::Cloud(workspace) => pr.workspace_id.as_deref() == Some(workspace.as_str()),
        RowId::Launch(_) => false,
    }
}

fn sum_linked_pr_counts<'a>(
    details: impl Iterator<Item = Option<&'a zuse_protocol::ChangeRequestDetail>>,
) -> Option<(u32, u32)> {
    let mut total = None;
    for detail in details {
        let detail = detail?;
        let (additions, deletions) = total.get_or_insert((0u32, 0u32));
        *additions = additions.saturating_add(detail.additions.min(u32::MAX as u64) as u32);
        *deletions = deletions.saturating_add(detail.deletions.min(u32::MAX as u64) as u32);
    }
    total
}

impl Shell {
    pub(super) fn linked_pr_rows(&self, row: &str, cx: &App) -> Vec<LinkedPrRow> {
        linked_pr_rows(&self.pull_request_links.owned, self.state.read(cx), row)
    }

    /// What a chat area shows of the pull requests linked to its chats.
    pub(super) fn linked_pr_snapshot(&self) -> LinkedPrSnapshot {
        LinkedPrSnapshot {
            owned: self.pull_request_links.owned.clone(),
            details: self
                .pull_request_links
                .metadata
                .iter()
                .filter_map(|(url, entry)| Some((url.clone(), entry.detail.clone()?)))
                .collect(),
        }
    }

    pub(super) fn linked_pr_diff_stat(&self, row: &str, cx: &App) -> Option<(u32, u32)> {
        let rows = self.linked_pr_rows(row, cx);
        if rows.is_empty() {
            return None;
        }
        sum_linked_pr_counts(rows.iter().map(|row| {
            self.pull_request_links
                .metadata
                .get(&row.url)?
                .detail
                .as_ref()
        }))
    }

    fn sync_linked_pr_metadata(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let mut routes = HashMap::new();
        for pr in &self.pull_request_links.owned {
            let target = match pr.workspace_id.as_deref() {
                Some(workspace) => {
                    if state.cloud_sidebar_workspace(workspace, cx).is_none() {
                        continue;
                    }
                    None
                }
                None => {
                    let Some(chat) = state
                        .chats
                        .iter()
                        .find(|chat| !chat.archived && pr.chat_id() == Some(chat.id.as_str()))
                    else {
                        continue;
                    };
                    (Some(chat.device_id.as_str()) != state.local_device_id.as_deref())
                        .then_some(chat.device_id.as_str())
                }
            };
            if let Some(route) = state.pull_request_route(target, cx) {
                routes.entry(pr.url.clone()).or_insert(route);
            }
        }
        for chat in state.chats.iter().filter(|chat| !chat.archived) {
            if let Some(pr) = state.change_request_for_chat(chat) {
                let target = (Some(chat.device_id.as_str()) != state.local_device_id.as_deref())
                    .then_some(chat.device_id.as_str());
                if let Some(route) = state.pull_request_route(target, cx) {
                    routes.entry(pr.url.clone()).or_insert(route);
                }
            }
        }
        let previous_len = self.pull_request_links.metadata.len();
        self.pull_request_links.metadata.retain(|url, entry| {
            routes
                .get(url)
                .is_some_and(|route| route.same(&entry.route))
        });
        let mut changed = previous_len != self.pull_request_links.metadata.len();
        for (url, route) in routes {
            if self.pull_request_links.metadata.contains_key(&url) {
                continue;
            }
            changed = true;
            self.pull_request_links.metadata_generation += 1;
            self.pull_request_links.metadata.insert(
                url,
                LinkedPrMetadata {
                    detail: None,
                    route,
                    generation: self.pull_request_links.metadata_generation,
                    attempted_at: None,
                },
            );
        }
        if changed {
            self.pull_request_links.metadata_wake.notify_one();
        }
        if self.pull_request_links.metadata.is_empty() {
            self.pull_request_links.metadata_refresh = None;
            return;
        }
        if self.pull_request_links.metadata_refresh.is_some() {
            return;
        }
        let wake = self.pull_request_links.metadata_wake.clone();
        self.pull_request_links.metadata_refresh = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok((requests, delay)) = this.update(cx, |shell, _| {
                    let metadata = &mut shell.pull_request_links.metadata;
                    let now = Instant::now();
                    let keys = summary_batch(
                        metadata
                            .iter()
                            .map(|(key, entry)| (key, entry.attempted_at)),
                        now,
                    );
                    let requests = keys
                        .into_iter()
                        .filter_map(|key| {
                            let entry = metadata.get_mut(&key)?;
                            entry.attempted_at = Some(now);
                            Some((key, entry.route.clone(), entry.generation))
                        })
                        .collect::<Vec<_>>();
                    let delay = metadata
                        .values()
                        .filter_map(|entry| entry.attempted_at)
                        .map(|at| {
                            Duration::from_secs(60)
                                .saturating_sub(now.saturating_duration_since(at))
                        })
                        .min()
                        .unwrap_or(Duration::from_secs(60));
                    (requests, delay)
                }) else {
                    return;
                };
                if requests.is_empty() {
                    let _ = futures::future::select(
                        Box::pin(wake.notified()),
                        Box::pin(cx.background_executor().timer(delay)),
                    )
                    .await;
                    continue;
                }
                let reads = requests.into_iter().map(|(key, route, generation)| {
                    let deadline = cx.background_executor().timer(Duration::from_secs(30));
                    async move {
                        let mut params =
                            serde_json::json!({"url": key, "summary": true, "refresh": true});
                        route.apply(&mut params);
                        let read = route
                            .engine
                            .client()
                            .call(methods::GET_CHANGE_REQUEST, params);
                        let detail =
                            match futures::future::select(Box::pin(read), Box::pin(deadline)).await
                            {
                                futures::future::Either::Left((Ok(value), _)) => {
                                    serde_json::from_value::<zuse_protocol::ChangeRequestDetail>(
                                        value,
                                    )
                                    .ok()
                                }
                                _ => None,
                            };
                        (key, generation, detail)
                    }
                });
                let results = futures::future::join_all(reads).await;
                if this
                    .update(cx, |shell, cx| {
                        for (key, generation, detail) in results {
                            if let Some(entry) = shell.pull_request_links.metadata.get_mut(&key)
                                && entry.generation == generation
                                && let Some(detail) = detail
                            {
                                entry.detail = Some(detail);
                                cx.notify();
                            }
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }
}

impl ChatSurface {
    /// Rows for the pull requests `chat` is linked to, besides `except` (the
    /// branch's own, which has its own row).
    pub(super) fn render_linked_pull_requests(
        &mut self,
        chat: &zuse_protocol::Chat,
        device: Option<String>,
        except: Option<&str>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let key = format!("chat:{}", chat.id);
        self.chrome
            .linked_prs
            .owned
            .iter()
            .filter(|pr| pr.chat_key == key && Some(pr.url.as_str()) != except)
            .enumerate()
            .map(|(ix, pr)| {
                let (glyph, color) = crate::pull_request_detail::state_glyph(
                    &pr.state.to_ascii_uppercase(),
                    pr.draft,
                    theme,
                );
                let url = pr.url.clone();
                let device = device.clone();
                let name = pr.repository.split('/').nth(1).unwrap_or(&pr.repository);
                super::session_info::action_row(
                    theme,
                    format!("session-info-linked-pull-request-{ix}"),
                )
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!(
                    "Linked pull request {name}#{}: {}",
                    pr.number, pr.title
                )))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_session_info_overlay(cx);
                    crate::pull_request_detail::open_on_device(&url, device.clone(), window, cx);
                }))
                .child(popover::picker_icon_slot(
                    icon(glyph)
                        .size(px(16.0))
                        .text_color(color)
                        .into_any_element(),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(pr.title.clone())),
                )
                .child(
                    super::session_info::row_meta(theme)
                        .when(pr.checks.as_deref() == Some("failed"), |meta| {
                            meta.child(div().text_color(theme.danger).child("Checks failing"))
                        })
                        .child(SharedString::from(format!("{name}#{}", pr.number))),
                )
                .into_any_element()
            })
            .collect()
    }

    pub(super) fn linked_pr_rows(&self, row: &str, cx: &App) -> Vec<LinkedPrRow> {
        linked_pr_rows(&self.chrome.linked_prs.owned, self.source().read(cx), row)
    }

    pub(super) fn render_chat_pull_request_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let row = self
            .chat
            .front
            .cloud()
            .map(|view| RowId::cloud_key(&view.read(cx).target.workspace))
            .unwrap_or_else(|| self.chat.active_chat.clone());
        let rows = self.linked_pr_rows(&row, cx);
        let theme = Theme::of(cx).clone();
        let device = self.chat_pull_request_device(None, cx);
        let state = self.conversation_state(cx);
        let queue = self
            .merge_queue
            .get_or_insert_with(|| {
                let queue = cx.new(|_| crate::pull_request_flows::MergeQueue::new(state.clone()));
                cx.observe(&queue, |_, _, cx| cx.notify()).detach();
                queue
            })
            .clone();
        queue.update(cx, |queue, cx| queue.show(&state, device.clone(), cx));
        div()
            .id("chat-pull-request-list")
            .size_full()
            .p(px(12.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .when(rows.is_empty(), |el| {
                el.child(
                    div()
                        .text_color(theme.text_muted)
                        .child("No linked pull requests"),
                )
            })
            .children(rows.into_iter().enumerate().map(|(ix, row)| {
                let (glyph, color) =
                    crate::pull_request_detail::state_glyph(&row.state, row.draft, &theme);
                let device = device.clone();
                let counts = self.chrome.linked_prs.details.get(&row.url).map(|detail| {
                    (
                        detail.additions.min(u32::MAX as u64) as u32,
                        detail.deletions.min(u32::MAX as u64) as u32,
                    )
                });
                div()
                    .id(("linked-pr", ix))
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(format!(
                        "Pull request #{}: {}",
                        row.number, row.title
                    )))
                    .tooltip(crate::settings::widgets::text_tooltip(SharedString::from(
                        row.url.clone(),
                    )))
                    .h(px(36.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|el| el.bg(theme.element_hover))
                    .flex_none()
                    .flex()
                    .flex_nowrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(glyph).size(px(14.0)).flex_none().text_color(color))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(format!("#{}", row.number)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.0))
                            .text_color(theme.text)
                            .child(SharedString::from(row.title)),
                    )
                    .children(queue.read(cx).status(&row.url).map(|(label, tone)| {
                        div()
                            .flex_none()
                            .text_size(px(11.0))
                            .text_color(tone.color(&theme))
                            .child(label)
                    }))
                    .children(counts.map(|(additions, deletions)| {
                        div()
                            .flex_none()
                            .ml(px(8.0))
                            .child(sidebar_diff_stat(additions, deletions, 0.85, &theme))
                    }))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.open_chat_pull_request(row.url.clone(), device.clone(), window, cx)
                    }))
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_summaries_load_all_500_keys_with_four_reads_at_a_time() {
        let now = Instant::now();
        let mut attempts: HashMap<_, _> = (0..500).map(|i| (format!("pr-{i:03}"), None)).collect();
        let mut loaded = std::collections::HashSet::new();
        for _ in 0..125 {
            let batch = summary_batch(attempts.iter().map(|(key, at)| (key, *at)), now);
            assert_eq!(batch.len(), 4);
            for key in batch {
                attempts.insert(key.clone(), Some(now));
                assert!(loaded.insert(key));
            }
        }
        assert_eq!(loaded.len(), 500);
        assert!(summary_batch(attempts.iter().map(|(key, at)| (key, *at)), now).is_empty());
        assert_eq!(
            summary_batch(
                attempts.iter().map(|(key, at)| (key, *at)),
                now + Duration::from_secs(60)
            )
            .len(),
            4
        );
    }

    #[test]
    fn linked_prs_keep_local_chats_and_cloud_workspaces_separate() {
        let mut pr: OwnedPullRequest = serde_json::from_value(serde_json::json!({
            "chatKey": "chat:one", "repository": "org/repo", "number": 1,
            "url": "https://github.com/org/repo/pull/1", "state": "open",
            "claimedBy": "created", "claimedAt": 1
        }))
        .unwrap();
        assert!(linked_pr_matches(&pr, &RowId::Chat("one".into())));
        assert!(!linked_pr_matches(&pr, &RowId::Chat("two".into())));
        assert!(!linked_pr_matches(&pr, &RowId::Cloud("cloud".into())));
        pr.workspace_id = Some("cloud".into());
        assert!(linked_pr_matches(&pr, &RowId::Cloud("cloud".into())));
        assert!(!linked_pr_matches(&pr, &RowId::Chat("one".into())));
        assert!(!linked_pr_matches(&pr, &RowId::Cloud("other".into())));
    }

    #[test]
    fn sidebar_counts_all_prs_and_never_uses_partial_totals() {
        let first = zuse_protocol::ChangeRequestDetail {
            additions: 800,
            deletions: 100,
            ..Default::default()
        };
        let second = zuse_protocol::ChangeRequestDetail {
            additions: 50,
            deletions: 20,
            ..Default::default()
        };
        assert_eq!(
            sum_linked_pr_counts([Some(&first)].into_iter()),
            Some((800, 100))
        );
        assert_eq!(
            sum_linked_pr_counts([Some(&first), Some(&second)].into_iter()),
            Some((850, 120))
        );
        assert_eq!(sum_linked_pr_counts([Some(&first), None].into_iter()), None);
        assert_eq!(sum_linked_pr_counts(std::iter::empty()), None);
    }
}
