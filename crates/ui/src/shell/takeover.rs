//! Full-window takeovers (bedtime lock, Wrapped) that replace the app in a
//! window and suspend every app surface—especially native embedded webviews—so
//! nothing behind the takeover stays visible or holds OS keyboard focus.
use super::*;

impl Shell {
    /// Hide every app surface while a full-window takeover covers the window.
    /// Native browser views sit above GPUI's base layer on macOS and Windows,
    /// so returning early without hiding them leaves live pages floating on
    /// top of the lock screen or Wrapped and holding OS keyboard focus.
    pub(super) fn suspend_surfaces_for_takeover(&mut self, cx: &mut Context<Self>) {
        for browser in self.chat(cx).browsers.values().cloned().collect::<Vec<_>>() {
            browser.update(cx, |browser, cx| {
                browser.set_presentation(crate::browser::model::Presentation::Hidden, cx);
            });
        }
        self.sync_desktop_panel(false, cx);
        for pane in self
            .chat(cx)
            .simulators
            .values()
            .cloned()
            .collect::<Vec<_>>()
        {
            pane.update(cx, |pane, cx| pane.set_active(false, cx));
        }
        for changes in self.chat(cx).diffs.values().cloned().collect::<Vec<_>>() {
            changes.update(cx, |changes, cx| changes.set_active(false, false, cx));
        }
        let chat_prs = self
            .chat(cx)
            .chat_pull_requests
            .values()
            .map(|pr| pr.page.clone())
            .collect::<Vec<_>>();
        for page in chat_prs {
            page.update(cx, |page, cx| page.set_active(false, cx));
        }
        if let Some((_, page)) = self.intern_ui.pull_request_page.clone() {
            page.update(cx, |page, cx| page.set_active(false, cx));
        }
        for tab in &self.pull_request_pane.tabs {
            tab.page.update(cx, |page, cx| page.set_active(false, cx));
        }
        let explorers = self.chat(cx).files.values().cloned().collect::<Vec<_>>();
        for files in explorers {
            files.update(cx, |files, cx| {
                files.set_active(false, cx);
                files.set_web_hidden(true, cx);
                files.suspend_tree_interactions(cx);
                files.suspend_images(cx);
            });
        }
        let file_surfaces = self
            .chat(cx)
            .file_surfaces
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for file in file_surfaces {
            file.update(cx, |file, cx| {
                file.set_active(false, cx);
                file.set_web_hidden(true, cx);
                file.suspend_images(cx);
            });
        }
        self.chat_surface
            .update(cx, |chat, _| chat.chat.right_images_suspended = true);
        if let Some(terminal) = self.chat(cx).own_terminal.clone() {
            terminal.update(cx, |panel, cx| panel.set_active(false, cx));
        }
        if let Some(terminal) = self.chat(cx).own_right_terminal.clone() {
            terminal.update(cx, |panel, cx| panel.set_active(false, cx));
        }
        let remote_terminals = self
            .chat(cx)
            .remote
            .values()
            .flat_map(|remote| {
                [
                    remote.views.terminal.clone(),
                    remote.views.right_terminal.clone(),
                ]
            })
            .flatten()
            .collect::<Vec<_>>();
        for terminal in remote_terminals {
            terminal.update(cx, |panel, cx| panel.set_active(false, cx));
        }
        let mut seen_cloud = std::collections::HashSet::new();
        let cloud_terminals = self
            .chat(cx)
            .cloud_tabs
            .conversations()
            .iter()
            .chain(self.chat(cx).cloud_activity.busy_conversations())
            .chain(self.chat(cx).front.cloud().into_iter())
            .filter_map(|conv| {
                if !seen_cloud.insert(conv.entity_id()) {
                    return None;
                }
                conv.read(cx).terminal.clone()
            })
            .collect::<Vec<_>>();
        for terminal in cloud_terminals {
            terminal.update(cx, |panel, cx| panel.set_active(false, cx));
        }
        self.voice_stage_orb
            .update(cx, |orb, cx| orb.set_visible(false, cx));
        self.voice_composer_orb
            .update(cx, |orb, cx| orb.set_visible(false, cx));
        self.release_all_embedded_pages(cx);
    }

    /// Suppress (or restore) native web previews inside every file explorer and
    /// file tab so a mounted surface beneath the voice stage never creates or
    /// shows a `Live` webview while covered.
    pub(super) fn sync_file_web_visibility(&self, hidden: bool, cx: &mut Context<Self>) {
        let files = self
            .chat(cx)
            .files
            .values()
            .chain(self.chat(cx).file_surfaces.values())
            .cloned()
            .collect::<Vec<_>>();
        for surface in files {
            surface.update(cx, |surface, cx| surface.set_web_hidden(hidden, cx));
        }
    }

    fn chat_transcripts(&self, cx: &App) -> Vec<Entity<Transcript>> {
        let mut seen = std::collections::HashSet::new();
        let mut transcripts = Vec::new();
        let mut push = |transcript: Entity<Transcript>| {
            if seen.insert(transcript.entity_id()) {
                transcripts.push(transcript);
            }
        };
        let chat = self.chat(cx);
        push(chat.own_transcript.clone());
        for remote in chat.remote.values() {
            push(remote.views.transcript.clone());
        }
        for conv in chat
            .cloud_tabs
            .conversations()
            .iter()
            .chain(chat.cloud_activity.busy_conversations())
            .chain(chat.front.cloud().into_iter())
        {
            push(conv.read(cx).transcript.clone());
        }
        for tab in chat.subagent_tabs.values() {
            push(tab.transcript.clone());
        }
        for tab in chat.side_chats.values() {
            push(tab.transcript.clone());
        }
        transcripts
    }

    /// Hide or restore inline HTML visuals and MCP apps on chat transcripts
    /// while `ChatSurface` remains mounted under the voice stage.
    pub(super) fn set_chat_embedded_pages_hidden(&self, hidden: bool, cx: &mut Context<Self>) {
        for transcript in self.chat_transcripts(cx) {
            transcript.update(cx, |transcript, cx| {
                transcript.set_embedded_pages_hidden(hidden, cx);
            });
        }
    }

    /// Release embedded HTML visuals and MCP apps from every chat transcript
    /// when the chat route itself is not mounted.
    pub(super) fn release_chat_embedded_pages(&self, cx: &mut Context<Self>) {
        for transcript in self.chat_transcripts(cx) {
            transcript.update(cx, |transcript, cx| transcript.release_embedded_pages(cx));
        }
    }

    /// Keep the active project archive's embedded pages alive on
    /// `Route::Archives` (hiding them only if the voice stage covers it), and
    /// release embedded pages from every off-screen archive.
    pub(super) fn sync_archive_embedded_pages(
        &self,
        gate: &GatePhase,
        voice_stage_covering: bool,
        cx: &mut Context<Self>,
    ) {
        let active_archive = (matches!(gate, GatePhase::Ready)
            && matches!(self.route, Route::Archives))
        .then(|| self.archive_project.clone())
        .flatten();
        let archives = self
            .project_archives
            .iter()
            .map(|(key, archive)| (key.clone(), archive.clone()))
            .collect::<Vec<_>>();
        for (key, archive) in archives {
            if active_archive.as_deref() == Some(key.as_str()) {
                archive.update(cx, |archive, cx| {
                    archive.set_embedded_pages_hidden(voice_stage_covering, cx);
                });
            } else {
                archive.update(cx, |archive, cx| archive.release_embedded_pages(cx));
            }
        }
    }

    /// Release embedded HTML visuals and MCP apps from every transcript in this
    /// window, including project archives, for full-window takeovers.
    pub(super) fn release_all_embedded_pages(&self, cx: &mut Context<Self>) {
        self.release_chat_embedded_pages(cx);
        let archives = self.project_archives.values().cloned().collect::<Vec<_>>();
        for archive in archives {
            archive.update(cx, |archive, cx| archive.release_embedded_pages(cx));
        }
    }

    /// The whole window while the bedtime lock is on: only the lock screen and
    /// the window's own caption controls. Nothing of the app is rendered, so
    /// none of its controls or shortcut handlers can be reached.
    pub(super) fn render_bedtime_lock(
        &mut self,
        locked: crate::bedtime::Locked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lock = match &self.bedtime_lock {
            Some(lock) => lock.clone(),
            None => {
                let lock = cx.new(|cx| crate::bedtime::lock_screen::LockScreen::new(locked, cx));
                cx.subscribe(
                    &lock,
                    |_: &mut Shell, _, event: &crate::bedtime::lock_screen::LockScreenEvent, cx| {
                        match event {
                            crate::bedtime::lock_screen::LockScreenEvent::ExitPreview => {
                                crate::bedtime::set_preview(false, cx)
                            }
                        }
                    },
                )
                .detach();
                self.bedtime_lock = Some(lock.clone());
                lock
            }
        };
        let working = {
            let state = self.state.read(cx);
            let now = Utc::now();
            state
                .chats
                .iter()
                .filter(|chat| {
                    !chat.archived && state.indicator_for(&chat.id, now) == Indicator::Working
                })
                .count()
        };
        lock.update(cx, |lock, cx| lock.set_locked(locked, working, window, cx));
        self.render_time = None;
        self.render_takeover("bedtime-root", gpui::rgb(0x050505).into(), lock, window, cx)
    }

    /// A window that shows only `content`, with its own frame and caption
    /// controls, in place of the app.
    pub(super) fn render_takeover(
        &mut self,
        id: &'static str,
        ground: gpui::Hsla,
        content: impl IntoElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font = Theme::of(cx).font_sans.clone();
        let root = div()
            .id(id)
            .relative()
            .size_full()
            .bg(ground)
            .font(gpui::Font {
                family: font,
                fallbacks: Some(zuse_viewport::language_fonts::fallbacks(
                    crate::localization::localizer(cx).locale(),
                )),
                ..Default::default()
            })
            .text_size(crate::typography::text_base())
            .when(Self::linux_window_floating(window), |el| {
                el.rounded(px(LINUX_WINDOW_CORNER_RADIUS)).overflow_hidden()
            })
            .child(content);
        let root = if cfg!(target_os = "macos") {
            root
        } else {
            root.child(
                self.titlebar_drag_region(
                    "takeover-titlebar-drag",
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(Theme::TITLEBAR_HEIGHT)),
                    cx,
                ),
            )
        };
        root.children(crate::toast::render_toaster(window, cx))
            .children(self.sensitive_text_indicator(cx))
            .children(self.render_windows_caption_controls(Theme::of(cx), window))
            .children(self.render_linux_caption_controls(Theme::of(cx), window, cx))
            .children(Self::render_linux_resize_borders(window))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::model::Presentation;

    fn test_shell<'a>(
        cx: &'a mut gpui::TestAppContext,
    ) -> (
        tempfile::TempDir,
        Entity<Shell>,
        &'a mut gpui::VisualTestContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_tokio::init(cx);
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::bedtime::init(dir.path().to_path_buf(), cx);
            settings::init(Default::default(), dir.path(), cx);
        });
        let boot = EngineBootConfig {
            target: None,
            data_dir: dir.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        };
        let (shell, visual_cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.local_device_id = Some("local-device".into());
                state.chats.push(
                    serde_json::from_value(serde_json::json!({
                        "id": "chat-1",
                        "title": "Chat",
                        "deviceId": "local-device",
                        "archived": false,
                        "createdAt": "2026-11-24T00:00:00Z",
                    }))
                    .unwrap(),
                );
                state.selected_chat = Some("chat-1".into());
                state.chats_synced = true;
                state
            });
            let mut shell = Shell::new(state, boot, cx);
            shell.debug_gate = Some(GatePhase::Ready);
            shell
        });
        let handle = visual_cx.window_handle();
        visual_cx.simulate_window_resize(handle, gpui::size(px(1400.), px(900.)));
        (dir, shell, visual_cx)
    }

    #[gpui::test]
    fn bedtime_lock_wrapped_and_voice_stage_hide_browser_surfaces(cx: &mut gpui::TestAppContext) {
        let (_dir, shell, cx) = test_shell(cx);

        let browser = shell.update_in(cx, |shell, window, cx| {
            shell.with_chat(cx, |chat, cx| {
                chat.chat.active_chat = "chat-1".into();
                chat.set_surfaces_open(true, cx);
                chat.add_browser_surface(None, window, cx);
            });
            cx.notify();
            shell
                .chat(cx)
                .browsers
                .values()
                .next()
                .cloned()
                .expect("browser tab")
        });
        cx.run_until_parked();
        assert_eq!(
            browser.read_with(cx, |b, _| b.presentation()),
            Presentation::Live,
            "browser should be live before takeover"
        );

        // Bedtime lock covers the window: the native browser must hide so it
        // does not float above the lock screen or keep native keyboard focus.
        cx.update(|_, cx| crate::bedtime::set_preview(true, cx));
        cx.run_until_parked();
        assert_eq!(
            browser.read_with(cx, |b, _| b.presentation()),
            Presentation::Hidden,
            "bedtime lock must hide open browser surfaces"
        );

        // Exiting bedtime lock restores the live browser tab.
        cx.update(|_, cx| crate::bedtime::set_preview(false, cx));
        cx.run_until_parked();
        assert_eq!(
            browser.read_with(cx, |b, _| b.presentation()),
            Presentation::Live,
            "browser should return after bedtime lock ends"
        );

        // Wrapped also takes over the whole window and must hide the browser.
        shell.update_in(cx, |shell, window, cx| {
            shell.open_wrapped(window, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            browser.read_with(cx, |b, _| b.presentation()),
            Presentation::Hidden,
            "Wrapped takeover must hide open browser surfaces"
        );

        shell.update_in(cx, |shell, _, cx| {
            shell.wrapped = None;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(
            browser.read_with(cx, |b, _| b.presentation()),
            Presentation::Live,
            "browser should return after Wrapped closes"
        );

        // Voice stage covers the workspace on the base plane and must also hide
        // the browser so a native webview does not paint over it.
        shell.update_in(cx, |shell, _, cx| {
            shell.voice.update(cx, |voice, cx| {
                voice.stage_open = true;
                cx.notify();
            });
        });
        cx.run_until_parked();
        assert_eq!(
            browser.read_with(cx, |b, _| b.presentation()),
            Presentation::Hidden,
            "voice stage must hide open browser surfaces"
        );

        shell.update_in(cx, |shell, _, cx| {
            shell.voice.update(cx, |voice, cx| {
                voice.stage_open = false;
                cx.notify();
            });
            // Skip the 220ms exit fade so the next frame sees reveal == 0.
            shell.voice_stage_was_open = false;
            shell.voice_stage_changed_at = None;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(
            browser.read_with(cx, |b, _| b.presentation()),
            Presentation::Live,
            "browser should return after voice stage closes"
        );
    }

    #[gpui::test]
    fn voice_stage_hides_mounted_main_file_web_preview_without_recreating(
        cx: &mut gpui::TestAppContext,
    ) {
        let (dir, shell, cx) = test_shell(cx);
        let html_path = dir.path().join("demo.html");
        std::fs::write(&html_path, "<!doctype html><h1>Hello</h1>").unwrap();

        let file = shell.update_in(cx, |shell, window, cx| {
            shell.state.update(cx, |state, _| {
                state.chats[0].cwd = Some(dir.path().to_string_lossy().into_owned());
            });
            shell.with_chat(cx, |chat, cx| {
                chat.chat.active_chat = "chat-1".into();
                chat.add_file_surface("demo.html".into(), window, cx);
            });
            let id = shell
                .chat_surface
                .read(cx)
                .active_main_file(cx)
                .expect("main file tab");
            let file = shell.chat(cx).file_surfaces[&id].clone();
            file.update(cx, |file, cx| {
                file.seed_local_web_preview_for_test("demo.html", dir.path(), cx);
            });
            cx.notify();
            file
        });
        cx.run_until_parked();

        let before = file
            .read_with(cx, |file, _| file.web_preview_browser("demo.html"))
            .expect("web preview browser should be created when visible");
        assert_eq!(
            before.read_with(cx, |b, _| b.presentation()),
            Presentation::Live
        );

        // Opening the voice stage keeps ChatSurface mounted beneath it. The
        // web preview must hide without being torn down and rebuilt as Live.
        shell.update_in(cx, |shell, _, cx| {
            shell.voice.update(cx, |voice, cx| {
                voice.stage_open = true;
                cx.notify();
            });
        });
        cx.run_until_parked();
        // Force a second full render while covered to verify no recreate loop.
        shell.update_in(cx, |_, _, cx| cx.notify());
        cx.run_until_parked();

        let during = file
            .read_with(cx, |file, _| file.web_preview_browser("demo.html"))
            .expect("web preview stays mounted as Hidden while stage covers it");
        assert_eq!(during.entity_id(), before.entity_id());
        assert_eq!(
            during.read_with(cx, |b, _| b.presentation()),
            Presentation::Hidden,
            "covered main-file web preview must stay Hidden across re-renders"
        );

        // Closing the voice stage restores the same browser to Live.
        shell.update_in(cx, |shell, _, cx| {
            shell.voice.update(cx, |voice, cx| {
                voice.stage_open = false;
                cx.notify();
            });
            shell.voice_stage_was_open = false;
            shell.voice_stage_changed_at = None;
            cx.notify();
        });
        cx.run_until_parked();
        let after = file
            .read_with(cx, |file, _| file.web_preview_browser("demo.html"))
            .expect("web preview restored after stage closes");
        assert_eq!(after.entity_id(), before.entity_id());
        assert_eq!(
            after.read_with(cx, |b, _| b.presentation()),
            Presentation::Live
        );
    }

    #[gpui::test]
    fn voice_stage_hides_transcript_inline_pages_and_archives_route_preserves_active_archive(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_dir, shell, cx) = test_shell(cx);

        let transcript = shell.update_in(cx, |shell, _, cx| {
            shell.state.update(cx, |state, cx| {
                state.apply_transcript(vec![zuse_model::SessionMessageEntry {
                    id: "msg-1".into(),
                    role: zuse_model::MessageRole::Assistant,
                    parts: vec![zuse_model::MessagePart::McpApp {
                        id: "app-1".into(),
                        tool_id: "tool-1".into(),
                        title: "Chart".into(),
                        server: "demo".into(),
                    }],
                    created_at: 1,
                    device_id: "local-device".into(),
                    status: Some(zuse_model::MessageStatus::Complete),
                    continuation_of: None,
                    duration_ms: None,
                }]);
                cx.notify();
            });
            shell.with_chat(cx, |chat, _| {
                chat.chat.active_chat = "chat-1".into();
            });
            cx.notify();
            shell.chat(cx).own_transcript.clone()
        });
        cx.run_until_parked();
        assert_eq!(
            transcript.read_with(cx, |t, _| t.embedded_pages_count()),
            (0, 1),
            "MCP app row should mount while chat is visible"
        );

        // Opening the voice stage hides embedded pages without draining and
        // rebuilding them on every mounted ChatSurface render.
        shell.update_in(cx, |shell, _, cx| {
            shell.voice.update(cx, |voice, cx| {
                voice.stage_open = true;
                cx.notify();
            });
        });
        cx.run_until_parked();
        shell.update_in(cx, |_, _, cx| cx.notify());
        cx.run_until_parked();
        assert!(
            transcript.read_with(cx, |t, _| t.embedded_pages_hidden()),
            "transcript must mark embedded pages hidden while voice stage covers chat"
        );
        assert_eq!(
            transcript.read_with(cx, |t, _| t.embedded_pages_count()),
            (0, 1),
            "existing MCP app stays retained as Hidden while voice stage covers chat"
        );

        // Close voice stage, then open Route::Archives and verify the active
        // archive's transcript is NOT drained while on screen, whereas bedtime
        // lock DOES release it.
        let archive_transcript = shell.update_in(cx, |shell, window, cx| {
            shell.voice.update(cx, |voice, cx| {
                voice.stage_open = false;
                cx.notify();
            });
            shell.voice_stage_was_open = false;
            shell.voice_stage_changed_at = None;
            let archive = cx.new(|cx| {
                crate::project_archive::ProjectArchive::new(
                    shell.state.clone(),
                    "proj-1".into(),
                    window,
                    cx,
                )
            });
            let archive_transcript = archive.read(cx).transcript_for_test();
            archive_transcript.update(cx, |t, cx| {
                t.seed_html_visual_for_test("row-1", "chart.html", cx);
            });
            shell.project_archives.insert("proj-1".into(), archive);
            shell.archive_project = Some("proj-1".into());
            shell.route = Route::Archives;
            cx.notify();
            archive_transcript
        });
        cx.run_until_parked();
        assert_eq!(
            transcript.read_with(cx, |t, _| t.embedded_pages_count()),
            (0, 0),
            "off-screen chat transcript should release embedded pages on Route::Archives"
        );
        assert_eq!(
            archive_transcript.read_with(cx, |t, _| t.embedded_pages_count()),
            (1, 0),
            "active archive transcript must NOT be drained while Route::Archives is on screen"
        );

        // Bedtime lock over Route::Archives releases the archive's embedded pages too.
        cx.update(|_, cx| crate::bedtime::set_preview(true, cx));
        cx.run_until_parked();
        assert_eq!(
            archive_transcript.read_with(cx, |t, _| t.embedded_pages_count()),
            (0, 0),
            "bedtime lock must release active archive's embedded pages"
        );
    }
}
