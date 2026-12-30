//! Settings → Storage: what Zuse keeps on one computer's disk, and removing
//! the large files archived chats left behind.

use crate::localization::{localizer, message as tr};
use crate::tooltip::TooltipExt as _;
use gpui::{AnyElement, App, Context, Entity, Task, Window, div, prelude::*, px};
use std::collections::HashSet;
use zuse_i18n::messages as msg;
use zuse_protocol::storage::{
    ArchiveFiles, ClearArchiveFilesRequest, LeftoverKind, StorageSettings, StorageUsage,
    StoredArchive,
};
use zuse_rpc::methods;
use zuse_viewport::privacy::SensitiveText;

use super::widgets::{self, ActionTone};
use crate::icons;
use crate::popover::{self, Loadable};
use crate::state::AppState;
use crate::theme::Theme;

/// Days after archiving; the first choice is never.
const LIMITS: [Option<u32>; 5] = [None, Some(7), Some(14), Some(30), Some(90)];
const PAGE: usize = 20;

/// What the open dialog removes once confirmed.
#[derive(Clone, Debug, PartialEq)]
enum Pending {
    Files {
        archives: Vec<ArchiveFiles>,
        bytes: u64,
        /// It includes something that may be work saved nowhere else.
        work: bool,
    },
    Limit {
        days: u32,
        bytes: u64,
    },
}

pub struct StoragePage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    usage: Loadable<StorageUsage>,
    error: Option<String>,
    limit: widgets::SelectState,
    /// Archives whose files are listed.
    open: HashSet<String>,
    shown: usize,
    confirm: Option<Pending>,
    /// A change is being made, not only read.
    working: bool,
    task: Option<Task<()>>,
}

/// Decimal units, as the Finder and disk makers count.
pub(crate) fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KB", "MB"] {
        if value < 999.5 {
            return format!("{value:.0} {unit}");
        }
        value /= 1000.0;
    }
    format!("{value:.1} GB")
}

/// Everything of `archive` that goes without a second look.
fn removable(archive: &StoredArchive) -> Option<(ArchiveFiles, u64)> {
    let items: Vec<_> = archive
        .items
        .iter()
        .filter(|item| !item.kind.may_hold_work())
        .collect();
    (!items.is_empty()).then(|| {
        (
            ArchiveFiles {
                id: archive.id.clone(),
                paths: items.iter().map(|item| item.path.clone()).collect(),
            },
            items.iter().map(|item| item.bytes).sum(),
        )
    })
}

/// Removal of what is removable in `archives`; `None` when there is nothing.
fn remove_all<'a>(archives: impl Iterator<Item = &'a StoredArchive>) -> Option<Pending> {
    let (archives, bytes): (Vec<_>, Vec<_>) = archives.filter_map(removable).unzip();
    (!archives.is_empty()).then(|| Pending::Files {
        archives,
        bytes: bytes.iter().sum(),
        work: false,
    })
}

/// What an age limit removes as soon as it is chosen.
fn removed_now(usage: &StorageUsage, days: u32, now: chrono::DateTime<chrono::Utc>) -> u64 {
    usage
        .archives
        .iter()
        .filter(|archive| {
            archive
                .archived_at
                .is_some_and(|at| now - at >= chrono::Duration::days(days.into()))
        })
        .filter_map(removable)
        .map(|(_, bytes)| bytes)
        .sum()
}

fn kind_label(kind: LeftoverKind, cx: &App) -> String {
    match kind {
        LeftoverKind::App => tr(cx, msg::native::storage_app),
        LeftoverKind::Installer => tr(cx, msg::native::storage_installer),
        LeftoverKind::TestResults => tr(cx, msg::native::storage_test_results),
        LeftoverKind::Framework => tr(cx, msg::native::storage_framework),
        LeftoverKind::Compressed => tr(cx, msg::native::storage_compressed),
        LeftoverKind::Repository => tr(cx, msg::native::storage_repository),
        LeftoverKind::Database => tr(cx, msg::native::storage_database),
        LeftoverKind::File => tr(cx, msg::native::storage_file),
    }
}

impl StoragePage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            usage: Loadable::Idle,
            error: None,
            limit: widgets::SelectState::default(),
            open: HashSet::new(),
            shown: PAGE,
            confirm: None,
            working: false,
            task: None,
        };
        page.refresh(cx);
        page
    }

    /// Whether this page reads from `state`'s computer.
    pub(crate) fn shows(&self, state: &Entity<AppState>) -> bool {
        self.state == *state
    }

    /// Shown again: sizes changed meanwhile, and a dialog left open is over.
    pub(crate) fn on_visit(&mut self, cx: &mut Context<Self>) {
        self.confirm = None;
        self.refresh(cx);
    }

    /// Measure again, keeping the sizes on screen until the new ones arrive.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.working {
            self.request(methods::GET_STORAGE_USAGE, serde_json::json!({}), false, cx);
        }
    }

    fn request(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        change: bool,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.failed("Engine not connected".into());
            cx.notify();
            return;
        };
        self.working = change;
        if self.usage.ready().is_none() {
            self.usage = Loadable::Loading;
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            this.update(cx, |page, cx| {
                page.working = false;
                page.task = None;
                let usage = result
                    .map_err(|error| match error {
                        zuse_rpc::RpcError::UnknownMethod(_) => {
                            tr(cx, msg::native::storage_outdated)
                        }
                        error => error.to_string(),
                    })
                    .and_then(|value| {
                        serde_json::from_value::<StorageUsage>(value)
                            .map_err(|error| error.to_string())
                    });
                match usage {
                    Ok(usage) => page.usage = Loadable::Ready(usage),
                    Err(error) => {
                        page.failed(error);
                        // Part of it may have been removed all the same.
                        if change {
                            let error = page.error.take();
                            page.refresh(cx);
                            page.error = error;
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn failed(&mut self, error: String) {
        if self.usage.ready().is_some() {
            self.error = Some(error);
        } else {
            self.usage = Loadable::Error(error);
        }
    }

    fn ask(&mut self, pending: Option<Pending>, cx: &mut Context<Self>) {
        if !self.working && pending.is_some() {
            self.confirm = pending;
            cx.notify();
        }
    }

    fn choose_limit(&mut self, days: Option<u32>, cx: &mut Context<Self>) {
        let Some(usage) = self.usage.ready() else {
            return;
        };
        if self.working || usage.settings.clear_archives_after_days == days {
            return;
        }
        match days {
            Some(days) => {
                let bytes = removed_now(usage, days, chrono::Utc::now());
                self.ask(Some(Pending::Limit { days, bytes }), cx);
            }
            None => self.save_limit(None, cx),
        }
    }

    fn save_limit(&mut self, days: Option<u32>, cx: &mut Context<Self>) {
        let settings = StorageSettings {
            clear_archives_after_days: days,
        };
        self.request(
            methods::SET_STORAGE_SETTINGS,
            serde_json::to_value(settings).unwrap_or_default(),
            true,
            cx,
        );
    }

    fn confirmed(&mut self, cx: &mut Context<Self>) {
        match self.confirm.take() {
            Some(Pending::Files { archives, .. }) => self.request(
                methods::CLEAR_ARCHIVE_FILES,
                serde_json::to_value(ClearArchiveFilesRequest { archives }).unwrap_or_default(),
                true,
                cx,
            ),
            Some(Pending::Limit { days, .. }) => self.save_limit(Some(days), cx),
            None => {}
        }
        cx.notify();
    }

    /// Escape closes the dialog before it closes Settings.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.confirm.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    fn render_dialog(
        &self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pending = self.confirm.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let (title, mut body, work) = match pending {
            Pending::Files { bytes, work, .. } => (
                tr(cx, |l| msg::native::storage_confirm(l, size(*bytes))),
                tr(cx, msg::native::storage_confirm_body),
                *work,
            ),
            Pending::Limit { bytes, .. } => (
                tr(cx, msg::native::storage_confirm_limit),
                tr(cx, |l| {
                    msg::native::storage_confirm_limit_now(l, size(*bytes))
                }),
                false,
            ),
        };
        if work {
            body = format!("{} {body}", tr(cx, msg::native::storage_confirm_work));
        }
        let card = popover::dialog_card(&theme)
            .id("storage-confirm-card")
            .role(gpui::Role::Dialog)
            .aria_label(title.clone())
            .child(popover::dialog_title(&theme, &title))
            .child(div().mt(px(6.0)).child(popover::dialog_body(&theme, body)))
            .child(
                popover::dialog_footer(&theme)
                    .child(
                        popover::btn_ghost(
                            &theme,
                            &tr(cx, msg::settings::organizations_cancel),
                            "storage-cancel",
                        )
                        .id("storage-cancel")
                        .role(gpui::Role::Button)
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.dismiss_on_escape(cx);
                        })),
                    )
                    .child(
                        popover::btn_danger(&theme, &tr(cx, msg::native::storage_remove))
                            .id("storage-confirm")
                            .role(gpui::Role::Button)
                            .on_click(cx.listener(|page, _, _, cx| page.confirmed(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("storage-dialog", viewport, card))
    }

    fn render_usage(&self, theme: &Theme, usage: &StorageUsage, cx: &App) -> gpui::Div {
        let mut rows = [
            (
                tr(cx, msg::settings::settings_repository_worktrees),
                tr(cx, msg::native::storage_worktrees_detail),
                usage.worktrees_bytes,
            ),
            (
                tr(cx, msg::native::storage_archives),
                tr(cx, msg::native::storage_archives_detail),
                usage.archives_bytes,
            ),
            (
                tr(cx, msg::native::storage_turns),
                tr(cx, msg::native::storage_turns_detail),
                usage.turns_bytes,
            ),
            (
                tr(cx, msg::native::storage_chats),
                tr(cx, msg::native::storage_chats_detail),
                usage.chats_bytes,
            ),
        ];
        let total = rows.iter().map(|(_, _, bytes)| bytes).sum();
        rows.sort_by_key(|(_, _, bytes)| std::cmp::Reverse(*bytes));
        let mut card = widgets::section_card(theme).mt_0();
        for (index, (title, detail, bytes)) in rows.into_iter().enumerate() {
            card = card.child(
                widgets::card_row(theme, index == 0)
                    .child(widgets::row_copy(theme, &title, &detail))
                    .child(amount(theme, bytes)),
            );
        }
        let free = usage
            .disk_free_bytes
            .map(|free| tr(cx, |l| msg::native::storage_free(l, size(free))))
            .unwrap_or_default();
        widgets::group(
            theme,
            tr(cx, |l| msg::native::storage_used(l, size(total))),
            free,
        )
        .child(card)
    }

    fn render_limit(
        &self,
        theme: &Theme,
        usage: &StorageUsage,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let current = usage.settings.clear_archives_after_days;
        let mut limits = LIMITS.to_vec();
        // Set by something else: shown as it is.
        if !limits.contains(&current) {
            limits.push(current);
        }
        let label = tr(cx, msg::native::storage_limit);
        let options: Vec<_> = limits
            .iter()
            .map(|days| {
                widgets::SelectOption::new(match days {
                    None => tr(cx, msg::native::storage_never),
                    Some(days) => tr(cx, |l| {
                        msg::native::storage_days_plural(l, i64::from(*days))
                    }),
                })
            })
            .collect();
        let selected = limits
            .iter()
            .position(|days| *days == current)
            .unwrap_or_default();
        let select = widgets::select(
            "storage-age-limit",
            label.clone(),
            theme,
            |page: &mut Self| &mut page.limit,
        )
        .options(options, selected)
        .width(150.0)
        .on_select(move |page, index, _, cx| {
            if let Some(days) = limits.get(index) {
                page.choose_limit(*days, cx);
            }
        })
        .render(&self.limit, cx);
        widgets::group(theme, tr(cx, msg::native::storage_cleanup), "").child(
            widgets::section_card(theme).mt_0().child(
                widgets::card_row(theme, true)
                    .child(widgets::row_copy(
                        theme,
                        &label,
                        &tr(cx, msg::native::storage_limit_detail),
                    ))
                    .child(select),
            ),
        )
    }

    fn remove_button(
        &self,
        id: gpui::ElementId,
        tone: ActionTone,
        label: String,
        name: String,
        pending: Pending,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &Theme::of(cx).for_settings_surface();
        widgets::text_action(theme, tone, label)
            .id(id)
            .flex_none()
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label(name)
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .when(self.working, |el| el.opacity(0.5))
            .on_click(cx.listener(move |page, _, _, cx| {
                cx.stop_propagation();
                page.ask(Some(pending.clone()), cx);
            }))
            .into_any_element()
    }

    fn render_archive(
        &self,
        theme: &Theme,
        index: usize,
        archive: &StoredArchive,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let title = archive
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| match archive.chat_id {
                Some(_) => archive.folder.clone(),
                None => tr(cx, msg::native::storage_unknown),
            });
        let open = self.open.contains(&archive.id);
        let mut meta = vec![archive.project.clone(), archive.folder.clone()];
        meta.dedup();
        if let Some(date) = archive.archived_at.and_then(|at| {
            use chrono::Datelike;
            let day = at.with_timezone(&chrono::Local);
            localizer(cx).date(day.year(), day.month() as u8, day.day() as u8)
        }) {
            meta.push(date);
        }
        let large = archive.items.iter().map(|item| item.bytes).sum();
        let id = archive.id.clone();
        let remove = tr(cx, msg::native::storage_remove);
        let mut row = div().child(
            widgets::card_row(theme, index == 0)
                .id(("storage-archive", index))
                .cursor_pointer()
                .tab_index(0)
                .role(gpui::Role::Button)
                .aria_label(title.clone())
                .aria_expanded(open)
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .on_click(cx.listener(move |page, _, _, cx| {
                    if !page.open.remove(&id) {
                        page.open.insert(id.clone());
                    }
                    cx.notify();
                }))
                .child(
                    icons::icon(if open {
                        icons::ALT_ARROW_DOWN
                    } else {
                        icons::ALT_ARROW_RIGHT
                    })
                    .size(px(12.0))
                    .flex_none()
                    .text_color(theme.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .child(widgets::row_title(theme, title.clone())),
                        )
                        .child(widgets::meta_line(
                            theme,
                            meta.into_iter()
                                .map(|text| {
                                    div()
                                        .truncate()
                                        .child(SensitiveText::new(text))
                                        .into_any_element()
                                })
                                .collect(),
                        )),
                )
                .child(amount(theme, large))
                .children(remove_all(std::iter::once(archive)).map(|pending| {
                    self.remove_button(
                        ("storage-archive-remove", index).into(),
                        ActionTone::Filled,
                        remove.clone(),
                        format!("{remove}: {title}"),
                        pending,
                        cx,
                    )
                })),
        );
        if !open {
            return row;
        }
        for (item_index, item) in archive.items.iter().enumerate() {
            let (folder, name) = item
                .path
                .rsplit_once(['/', '\\'])
                .unwrap_or(("", item.path.as_str()));
            let mut meta = vec![kind_label(item.kind, cx)];
            if !folder.is_empty() {
                meta.push(folder.to_owned());
            }
            row = row.child(
                widgets::card_row(theme, false)
                    .pl(px(36.0))
                    .child(
                        div()
                            .id(gpui::ElementId::Name(
                                format!("storage-item-{index}-{item_index}").into(),
                            ))
                            .flex_1()
                            .min_w_0()
                            .tip(item.path.clone())
                            .child(
                                div()
                                    .truncate()
                                    .child(widgets::row_title(theme, name.to_owned())),
                            )
                            .child(widgets::meta_line(
                                theme,
                                meta.into_iter()
                                    .map(|text| {
                                        div()
                                            .truncate()
                                            .child(SensitiveText::new(text))
                                            .into_any_element()
                                    })
                                    .collect(),
                            )),
                    )
                    .child(amount(theme, item.bytes))
                    .child(self.remove_button(
                        gpui::ElementId::Name(
                            format!("storage-item-remove-{index}-{item_index}").into(),
                        ),
                        ActionTone::Quiet,
                        remove.clone(),
                        format!("{remove}: {name}"),
                        Pending::Files {
                            archives: vec![ArchiveFiles {
                                id: archive.id.clone(),
                                paths: vec![item.path.clone()],
                            }],
                            bytes: item.bytes,
                            work: item.kind.may_hold_work(),
                        },
                        cx,
                    )),
            );
        }
        row
    }

    fn render_archives(
        &self,
        theme: &Theme,
        usage: &StorageUsage,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut archives: Vec<_> = usage
            .archives
            .iter()
            .filter(|archive| !archive.items.is_empty())
            .collect();
        // By what can be removed here, which is what the rows show.
        archives.sort_by_key(|archive| {
            std::cmp::Reverse(archive.items.iter().map(|item| item.bytes).sum::<u64>())
        });
        let all = tr(cx, msg::native::storage_remove_all);
        let action = remove_all(archives.iter().copied()).map(|pending| {
            self.remove_button(
                "storage-remove-all".into(),
                ActionTone::Filled,
                all.clone(),
                all,
                pending,
                cx,
            )
        });
        let mut card = widgets::section_card(theme).mt_0();
        if archives.is_empty() {
            card = card.child(widgets::card_row(theme, true).child(widgets::row_copy(
                theme,
                &tr(cx, msg::native::storage_empty),
                "",
            )));
        }
        for (index, archive) in archives.iter().take(self.shown).enumerate() {
            card = card.child(self.render_archive(theme, index, archive, cx));
        }
        if archives.len() > self.shown {
            card = card.child(
                widgets::card_row(theme, false).child(
                    widgets::text_action(
                        theme,
                        ActionTone::Quiet,
                        tr(cx, msg::native::storage_show_more),
                    )
                    .id("storage-show-more")
                    .tab_index(0)
                    .role(gpui::Role::Button)
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.shown += PAGE;
                        cx.notify();
                    })),
                ),
            );
        }
        widgets::group_with_action(
            theme,
            tr(cx, msg::native::storage_large),
            tr(cx, msg::native::storage_large_detail),
            action,
        )
        .child(card)
    }
}

fn amount(theme: &Theme, bytes: u64) -> gpui::Div {
    div()
        .flex_none()
        .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
        .text_color(theme.text_muted)
        .child(size(bytes))
}

impl popover::ScrollRailHost for StoragePage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for StoragePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let mut stack = widgets::section_stack();
        if let Some(error) = &self.error {
            stack = stack.child(widgets::inline_error(&theme, error.clone()));
        }
        // Moved out while it draws, so nothing is copied on every frame.
        let usage = std::mem::take(&mut self.usage);
        stack = match &usage {
            Loadable::Ready(usage) => stack
                .child(self.render_usage(&theme, usage, cx))
                .child(self.render_limit(&theme, usage, cx))
                .child(self.render_archives(&theme, usage, cx)),
            Loadable::Error(error) => stack
                .child(widgets::inline_error(&theme, error.clone()))
                .child(
                    div().flex().child(
                        widgets::text_action(
                            &theme,
                            ActionTone::Filled,
                            tr(cx, msg::settings::sharing_retry),
                        )
                        .id("storage-retry")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .on_click(cx.listener(|page, _, _, cx| page.refresh(cx))),
                    ),
                ),
            Loadable::Idle | Loadable::Loading => stack.child(
                div()
                    .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
                    .text_color(theme.text_muted)
                    .child(tr(cx, msg::native::storage_measuring)),
            ),
        };
        self.usage = usage;
        let dialog = self.render_dialog(window.viewport_size(), cx);
        let scrollbar = popover::rail(self, "storage-page-scrollbar", &theme, cx);
        div()
            .id("storage-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("storage-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::settings_page_column(window)
                                .child(widgets::section_title(
                                    &theme,
                                    "Storage",
                                    &tr(cx, msg::native::storage_description),
                                ))
                                .child(stack),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .children(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage() -> StorageUsage {
        let item = |path: &str, bytes: u64, kind: &str| serde_json::json!({"path": path, "bytes": bytes, "kind": kind});
        serde_json::from_value(serde_json::json!({
            "settings": {}, "diskFreeBytes": 1, "worktreesBytes": 1, "archivesBytes": 1,
            "turnsBytes": 1, "chatsBytes": 1,
            "archives": [
                {
                    "id": "a/1", "chatId": "one", "title": "One", "folder": "oak",
                    "project": "app", "archivedAt": "2026-01-01T00:00:00Z", "bytes": 60,
                    "items": [
                        item("Demo.app", 30, "app"),
                        item("clone", 20, "repository"),
                        item("later", 10, "aKindFromLater"),
                    ],
                },
                {
                    "id": "b/1", "chatId": null, "title": null, "folder": "elm",
                    "project": "app", "archivedAt": null, "bytes": 5,
                    "items": [item("notes.sqlite", 5, "database")],
                },
            ],
        }))
        .unwrap()
    }

    #[test]
    fn remove_all_leaves_what_may_be_work() {
        let usage = usage();
        assert_eq!(
            remove_all(usage.archives.iter()),
            Some(Pending::Files {
                archives: vec![ArchiveFiles {
                    id: "a/1".into(),
                    paths: vec!["Demo.app".into(), "later".into()],
                }],
                bytes: 40,
                work: false,
            })
        );
        assert_eq!(remove_all(usage.archives[1..].iter()), None);
        let day = |day| format!("2026-01-{day}T00:00:00Z").parse().unwrap();
        assert_eq!(removed_now(&usage, 7, day("07")), 0);
        assert_eq!(removed_now(&usage, 7, day("08")), 40);
    }

    #[test]
    fn sizes_read_like_the_finder() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(5_000_000), "5 MB");
        assert_eq!(size(999_700_000), "1.0 GB");
        assert_eq!(size(18_830_000_000), "18.8 GB");
    }

    #[gpui::test]
    fn an_age_limit_and_a_removal_wait_for_the_dialog(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (out, mut requests) = tokio::sync::mpsc::channel(16);
        let (_replies, inbound) = tokio::sync::mpsc::channel(16);
        let engine =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(out, inbound));
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            gpui_base::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.set_test_engine(engine);
                state
            });
            StoragePage::new(state, cx)
        });
        let mut next = |cx: &mut gpui::TestAppContext| {
            cx.run_until_parked();
            requests.try_recv().ok().map(|request| {
                let request: serde_json::Value = serde_json::from_str(&request).unwrap();
                (request["method"].clone(), request["params"].clone())
            })
        };
        assert_eq!(next(cx).unwrap().0, methods::GET_STORAGE_USAGE);
        window
            .update(cx, |page, _, cx| {
                page.usage = Loadable::Ready(usage());
                page.open.insert("a/1".into());
                page.choose_limit(Some(30), cx);
            })
            .unwrap();
        assert!(next(cx).is_none(), "nothing is removed before the dialog");
        window
            .update(cx, |page, _, cx| {
                assert!(page.dismiss_on_escape(cx));
                assert!(!page.dismiss_on_escape(cx));
                page.choose_limit(Some(30), cx);
                page.confirmed(cx);
                assert!(page.working);
                // One change at a time.
                page.ask(remove_all(usage().archives.iter()), cx);
                assert!(page.confirm.is_none());
            })
            .unwrap();
        let (method, params) = next(cx).unwrap();
        assert_eq!(method, methods::SET_STORAGE_SETTINGS);
        assert_eq!(params["clearArchivesAfterDays"], 30);
        window
            .update(cx, |page, _, cx| {
                page.working = false;
                page.ask(remove_all(usage().archives.iter()), cx);
                page.confirmed(cx);
            })
            .unwrap();
        let (method, params) = next(cx).unwrap();
        assert_eq!(method, methods::CLEAR_ARCHIVE_FILES);
        assert_eq!(params["archives"][0]["paths"][0], "Demo.app");
    }
}
