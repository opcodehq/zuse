//! Persistence of per-chat open panels and surface tabs (bottom terminals,
//! right-pane terminals, side chats, browser tabs, and explorer state) across
//! desktop restarts.

use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

const SESSION_PANELS_FILE: &str = "session-panels.json";
const SAVE_DEBOUNCE_MS: u64 = 250;

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct PersistedSessionPanels {
    #[serde(default)]
    pub(super) chats: HashMap<String, PersistedChatPanel>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct PersistedChatPanel {
    #[serde(default)]
    pub(super) terminal_open: bool,
    #[serde(default)]
    pub(super) bottom_terminal_count: usize,
    #[serde(default)]
    pub(super) changes_open: bool,
    #[serde(default)]
    pub(super) files_open: bool,
    #[serde(default)]
    pub(super) right_expanded: bool,
    #[serde(default)]
    pub(super) right_tabs: Vec<PersistedRightTab>,
    #[serde(default)]
    pub(super) right_active_index: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum PersistedRightTab {
    SideChat {
        chat_id: String,
    },
    Terminal {
        #[serde(default)]
        terminal_id: Option<String>,
    },
    Browser {
        #[serde(default)]
        url: Option<String>,
    },
}

impl PersistedSessionPanels {
    pub(super) fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(SESSION_PANELS_FILE)
    }

    pub(super) fn load(data_dir: &Path) -> HashMap<String, PersistedChatPanel> {
        let Ok(raw) = std::fs::read_to_string(Self::path(data_dir)) else {
            return HashMap::new();
        };
        serde_json::from_str::<Self>(&raw)
            .map(|snapshot| snapshot.chats)
            .unwrap_or_default()
    }

    pub(super) fn save(&self, data_dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let path = Self::path(data_dir);
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }
}

fn is_persistable_chat_key(key: &str) -> bool {
    !key.is_empty() && !key.starts_with(crate::state::CANVAS_PANEL_PREFIX)
}

impl ChatSurface {
    pub(super) fn snapshot_session_panels(&self, cx: &App) -> PersistedSessionPanels {
        let mut chats = self.persisted_panels.clone();
        let mut live_keys: HashSet<String> = HashSet::new();
        for key in self.chat.panels.keys() {
            if is_persistable_chat_key(key) {
                live_keys.insert(key.clone());
            }
        }
        for key in self.chat.right_tabs.keys() {
            if is_persistable_chat_key(key) {
                live_keys.insert(key.clone());
            }
        }
        if is_persistable_chat_key(&self.chat.active_chat) {
            live_keys.insert(self.chat.active_chat.clone());
        }
        for key in live_keys {
            // Do not overwrite an unrestored entry before we have restored it.
            if self.persisted_panels.contains_key(&key) {
                continue;
            }
            let panel = self.chat.panels.get(&key);
            let bottom_terminal_count = self
                .chat
                .terminal()
                .map_or(0, |t| t.read(cx).tab_count_for_chat(&key));
            let mut right_tabs = Vec::new();
            let mut right_active_index = None;
            if let Some(tabs) = self.chat.right_tabs.get(&key) {
                for surface in tabs {
                    let persisted = match *surface {
                        RightSurface::SideChat(id) => {
                            self.chat.side_chats.get(&id).and_then(|tab| {
                                let state = tab.state.read(cx);
                                if state.side_chat_unsaved() {
                                    None
                                } else {
                                    state
                                        .selected_chat
                                        .clone()
                                        .map(|chat_id| PersistedRightTab::SideChat { chat_id })
                                }
                            })
                        }
                        RightSurface::Terminal(tab_key) => {
                            let terminal_id = self
                                .chat
                                .right_terminal()
                                .and_then(|t| t.read(cx).terminal_id_for_key(&key, tab_key));
                            Some(PersistedRightTab::Terminal { terminal_id })
                        }
                        RightSurface::Browser(id) => {
                            self.chat
                                .browsers
                                .get(&id)
                                .map(|browser| PersistedRightTab::Browser {
                                    url: browser.read(cx).page.url.clone(),
                                })
                        }
                        RightSurface::Picker
                        | RightSurface::Desktop
                        | RightSurface::File(_)
                        | RightSurface::Simulator(_)
                        | RightSurface::Diff(_)
                        | RightSurface::Subagent(_)
                        | RightSurface::PullRequest(_)
                        | RightSurface::PullRequestList
                        | RightSurface::Files => None,
                    };
                    if let Some(entry) = persisted {
                        if *surface == panel.right_active {
                            right_active_index = Some(right_tabs.len());
                        }
                        right_tabs.push(entry);
                    }
                }
            }
            let entry = PersistedChatPanel {
                terminal_open: panel.terminal_open,
                bottom_terminal_count: if panel.terminal_open {
                    bottom_terminal_count.max(1)
                } else {
                    0
                },
                changes_open: panel.changes_open && !right_tabs.is_empty(),
                files_open: panel.files_open,
                right_expanded: panel.changes_open
                    && panel.right_expanded
                    && !right_tabs.is_empty(),
                right_tabs,
                right_active_index,
            };
            if !entry.terminal_open
                && !entry.changes_open
                && !entry.files_open
                && entry.right_tabs.is_empty()
            {
                chats.remove(&key);
            } else {
                chats.insert(key, entry);
            }
        }
        PersistedSessionPanels { chats }
    }

    pub(super) fn schedule_session_panels_save(&mut self, cx: &mut Context<Self>) {
        if self.restoring_session_panels {
            return;
        }
        let data_dir = self.data_dir.clone();
        self.session_panels_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SAVE_DEBOUNCE_MS))
                .await;
            let snapshot = this
                .update(cx, |chat, cx| chat.snapshot_session_panels(cx))
                .ok();
            if let Some(snapshot) = snapshot {
                cx.background_executor()
                    .spawn(async move {
                        if let Err(err) = snapshot.save(&data_dir) {
                            tracing::warn!(error = %err, "failed to persist session panels");
                        }
                    })
                    .await;
            }
        }));
    }

    pub(super) fn flush_session_panels_now(&mut self, cx: &App) {
        self.session_panels_save_task = None;
        let snapshot = self.snapshot_session_panels(cx);
        if let Err(err) = snapshot.save(&self.data_dir) {
            tracing::warn!(error = %err, "failed to flush session panels");
        }
    }

    /// Restore persisted bottom terminals, side chats, right-pane terminals,
    /// browser tabs, and panel flags for the currently selected chat once the
    /// required engine/chat state is ready.
    pub(super) fn restore_persisted_panels_for_active_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = self.chat.active_chat.clone();
        if !is_persistable_chat_key(&key) {
            return;
        }
        let Some(saved) = self.persisted_panels.get(&key) else {
            return;
        };
        let needs_engine = saved.terminal_open
            || saved
                .right_tabs
                .iter()
                .any(|tab| matches!(tab, PersistedRightTab::Terminal { .. }));
        let needs_chats = saved
            .right_tabs
            .iter()
            .any(|tab| matches!(tab, PersistedRightTab::SideChat { .. }));
        {
            let state = self.source().read(cx);
            if needs_engine && state.engine().is_none() {
                return;
            }
            if needs_chats && state.chats.is_empty() {
                return;
            }
        }
        let Some(saved) = self.persisted_panels.remove(&key) else {
            return;
        };
        self.restoring_session_panels = true;

        let right_terminal_ids: HashSet<String> = saved
            .right_tabs
            .iter()
            .filter_map(|tab| match tab {
                PersistedRightTab::Terminal { terminal_id } => terminal_id.clone(),
                _ => None,
            })
            .collect();

        if saved.terminal_open {
            self.chat
                .panels
                .update(&key, |panel| panel.terminal_open = true);
            let panel = self.terminal_panel(cx);
            let count = saved.bottom_terminal_count.max(1);
            panel.update(cx, |panel, cx| {
                // Start the count/exclusion-aware restore before set_open so
                // set_open's ensure_tab sees the in-flight catalog task.
                panel.restore_tabs_for_chat(key.clone(), count, right_terminal_ids, cx);
                panel.set_open(true, cx);
            });
        }

        let mut restored_surfaces: Vec<Option<RightSurface>> =
            Vec::with_capacity(saved.right_tabs.len());
        for tab in saved.right_tabs {
            let surface = match tab {
                PersistedRightTab::SideChat { chat_id } => {
                    let row = self
                        .source()
                        .read(cx)
                        .chats
                        .iter()
                        .find(|chat| chat.id == chat_id && !chat.archived)
                        .cloned();
                    if let Some(chat) = row {
                        let before = self.chat.side_chat_seq;
                        self.open_side_chat(chat, key.clone(), cx);
                        self.chat
                            .side_chats
                            .iter()
                            .find(|(_, tab)| {
                                tab.state.read(cx).selected_chat.as_deref()
                                    == Some(chat_id.as_str())
                            })
                            .map(|(&id, _)| RightSurface::SideChat(id))
                            .or_else(|| {
                                (self.chat.side_chat_seq != before)
                                    .then_some(RightSurface::SideChat(self.chat.side_chat_seq))
                            })
                    } else {
                        None
                    }
                }
                PersistedRightTab::Terminal { terminal_id } => {
                    let panel = self.right_terminal_panel(cx);
                    let opened = panel.update(cx, |panel, cx| {
                        panel.set_open(true, cx);
                        panel.restore_embedded_tab_for_selected(terminal_id, cx)
                    });
                    opened.map(|tab_key| {
                        let surface = RightSurface::Terminal(tab_key);
                        self.chat
                            .right_tabs
                            .entry(key.clone())
                            .or_default()
                            .push(surface);
                        surface
                    })
                }
                PersistedRightTab::Browser { url } => self.restore_browser_surface(url, window, cx),
            };
            restored_surfaces.push(surface);
        }

        let any_restored_right = restored_surfaces.iter().any(Option::is_some);
        let active_surface = saved
            .right_active_index
            .and_then(|ix| restored_surfaces.get(ix).copied().flatten())
            .or_else(|| restored_surfaces.into_iter().flatten().next());

        if let Some(surface) = active_surface {
            self.chat
                .panels
                .update(&key, |panel| panel.right_active = surface);
        }

        if saved.changes_open && any_restored_right {
            self.chat.panels.update(&key, |panel| {
                panel.changes_open = true;
                panel.right_expanded = saved.right_expanded;
            });
            self.record_panel_open(AuxiliaryPanel::Right, &key, cx);
            self.chat.right_pane_expanded = saved.right_expanded;
        } else {
            self.chat.panels.update(&key, |panel| {
                panel.changes_open = false;
                panel.right_expanded = false;
            });
            self.chat.right_pane_expanded = false;
        }

        if saved.files_open {
            self.chat
                .panels
                .update(&key, |panel| panel.files_open = true);
            self.record_panel_open(AuxiliaryPanel::Files, &key, cx);
        }

        self.restoring_session_panels = false;
        cx.notify();
    }

    fn restore_browser_surface(
        &mut self,
        url: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<RightSurface> {
        if self.chat.active_chat.is_empty() {
            return None;
        }
        self.sync_browser_profile(cx);
        let key = self.panel_key(cx);
        let remote = {
            let state = self.source().read(cx);
            state.selected_chat_row().is_some_and(|chat| {
                Some(chat.device_id.as_str()) != state.local_device_id.as_deref()
            })
        };
        self.chat.browser_seq += 1;
        let id = self.chat.browser_seq;
        let browser = cx.new(|cx| {
            crate::browser::BrowserSurface::new(
                self.chat.browser_context.clone(),
                remote,
                window,
                cx,
            )
        });
        if let Some(handle) = self.source().read(cx).engine().cloned() {
            let chat_id = self.chat.active_chat.clone();
            browser.update(cx, |browser, cx| {
                browser.watch_previews(handle, chat_id, cx)
            });
        }
        let owner = key.clone();
        let sub = cx.subscribe_in(
            &browser,
            window,
            move |this, _, event, window, cx| match event {
                crate::browser::BrowserEvent::Changed => {
                    this.schedule_session_panels_save(cx);
                    cx.notify();
                }
                crate::browser::BrowserEvent::NewTab(url) => {
                    if this.panel_key(cx) == owner
                        && this.resolved_right_active(cx) == RightSurface::Browser(id)
                    {
                        this.add_browser_surface(url.clone(), window, cx);
                    }
                }
                crate::browser::BrowserEvent::ElementSelected(details) => {
                    if this.panel_key(cx) == owner
                        && this.resolved_right_active(cx) == RightSurface::Browser(id)
                    {
                        let composer = this.chat.composer().clone();
                        let details = details.clone();
                        let draft_key = composer.read(cx).current_key.clone();
                        cx.defer(move |cx| {
                            composer.update(cx, |composer, cx| {
                                composer.stage_browser_annotation(draft_key, details, cx);
                            })
                        });
                    }
                }
                crate::browser::BrowserEvent::AnnotationRemoved(id) => {
                    if this.panel_key(cx) == owner {
                        let composer = this.chat.composer().clone();
                        let draft_key = composer.read(cx).current_key.clone();
                        let id = id.clone();
                        cx.defer(move |cx| {
                            composer.update(cx, |composer, cx| {
                                composer.remove_browser_annotation(draft_key, &id, cx)
                            })
                        });
                    }
                }
                crate::browser::BrowserEvent::Close => {
                    this.close_right_surface(RightSurface::Browser(id), window, cx)
                }
            },
        );
        self.chat.browsers.insert(id, browser.clone());
        self.chat.browser_subs.insert(id, sub);
        let surface = RightSurface::Browser(id);
        self.chat.right_tabs.entry(key).or_default().push(surface);
        if let Some(url) = url {
            browser.update(cx, |browser, cx| {
                browser.navigate(&url, window, cx);
            });
        }
        Some(surface)
    }
}
