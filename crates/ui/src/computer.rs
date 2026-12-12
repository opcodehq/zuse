//! A read-only view of this chat's exact desktop target and agent activity.
use crate::{state::EngineHandle, theme::Theme};
use gpui::{
    Context, ImageSource, KeyDownEvent, ObjectFit, Render, RenderImage, Role, Task, Window, div,
    img, prelude::*, px,
};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use zuse_protocol::desktop::{Preview, State};
use zuse_rpc::methods;

pub(crate) struct ComputerPane {
    engine: EngineHandle,
    chat: String,
    host: String,
    host_name: String,
    state: State,
    active: bool,
    live: bool,
    image: Option<Arc<RenderImage>>,
    frame_live: bool,
    received_at: Option<Instant>,
    captured_at: Option<String>,
    agent_frame_at: Option<String>,
    error: Option<String>,
    watch: Option<Task<()>>,
    frames: Option<Task<()>>,
    clock: Option<Task<()>>,
}
impl ComputerPane {
    pub(crate) fn new(engine: EngineHandle, chat: String, host: String, host_name: String) -> Self {
        Self {
            engine,
            chat,
            host,
            host_name,
            state: State::default(),
            active: false,
            live: true,
            image: None,
            frame_live: false,
            received_at: None,
            captured_at: None,
            agent_frame_at: None,
            error: None,
            watch: None,
            frames: None,
            clock: None,
        }
    }
    fn clear_image(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.image.take() {
            cx.defer(move |cx| ImageSource::Render(image).evict(None, cx));
        }
        self.captured_at = None;
        self.frame_live = false;
        self.received_at = None;
        self.agent_frame_at = None;
    }
    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.watch = None;
        self.frames = None;
        self.clock = None;
        if !active {
            self.clear_image(cx);
            return;
        }
        self.error = None;
        self.clock = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
        let engine = self.engine.clone();
        let chat = self.chat.clone();
        let host = self.host.clone();
        self.watch = Some(cx.spawn(async move |this, cx| {
            let result: Result<(), String> = async {
                let mut stream = engine
                    .client()
                    .subscribe_checked(
                        methods::WATCH_DESKTOP,
                        json!({"chatId":chat,"targetDeviceId":host}),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                while let Some(value) = stream.recv().await {
                    let state: State = serde_json::from_value(value).map_err(|e| e.to_string())?;
                    this.update(cx, |this, cx| {
                        let changed =
                            this.state.app != state.app || this.state.window_id != state.window_id;
                        if changed {
                            this.clear_image(cx);
                            this.error = None;
                            this.frames = None;
                        }
                        this.state = state;
                        if changed && this.active {
                            this.start_frames(cx);
                        }
                        cx.notify();
                    })
                    .map_err(|e| e.to_string())?;
                }
                Err("Desktop connection closed. Reconnect to resume watching.".into())
            }
            .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(error);
                    this.frames = None;
                    this.clear_image(cx);
                    cx.notify();
                });
            }
        }));
        self.start_frames(cx);
    }
    fn start_frames(&mut self, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let chat = self.chat.clone();
        let host = self.host.clone();
        let live = self.live;
        self.frames = Some(cx.spawn(async move |this, cx| {
            let result: Result<(), String> = async {
                let mut frames = engine
                    .client()
                    .subscribe_checked(
                        methods::WATCH_DESKTOP_FRAMES,
                        json!({"chatId":chat,"targetDeviceId":host,"live":live}),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                while let Some(value) = frames.recv().await {
                    if let Some(error) = value["error"].as_str() {
                        return Err(error.into());
                    }
                    let preview: Preview =
                        serde_json::from_value(value).map_err(|e| e.to_string())?;
                    let Some(frame) = preview.frame else {
                        continue;
                    };
                    let image = cx
                        .background_executor()
                        .spawn(async move { crate::simulator::decode_frame(frame) })
                        .await?;
                    this.update(cx, |this, cx| {
                        if this.live != live
                            || this.state.app != preview.state.app
                            || this.state.window_id != preview.state.window_id
                        {
                            return;
                        }
                        this.clear_image(cx);
                        this.image = Some(image);
                        this.frame_live = preview.live;
                        this.received_at = Some(Instant::now());
                        this.captured_at = preview.state.captured_at;
                        this.error = None;
                        cx.notify();
                    })
                    .map_err(|e| e.to_string())?;
                }
                Err("Desktop preview disconnected. Reconnect to watch again.".into())
            }
            .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(error);
                    this.clear_image(cx);
                    cx.notify();
                });
            }
        }));
    }
    fn toggle_live(&mut self, cx: &mut Context<Self>) {
        if self.error.is_some() {
            self.set_active(false, cx);
            self.set_active(true, cx);
            cx.notify();
            return;
        }
        self.live = !self.live;
        self.frame_live = false;
        if !self.live {
            self.agent_frame_at = self.state.captured_at.clone();
        }
        self.error = None;
        self.frames = None;
        self.start_frames(cx);
        cx.notify();
    }
}

fn activity(state: &State) -> &'static str {
    match state.phase.as_str() {
        "observing" => "Agent observing",
        "acting" => match state.tool.as_deref() {
            Some("desktop_type") => "Agent typing",
            Some("desktop_click") => "Agent clicking",
            Some("desktop_key") => "Agent pressing a key",
            _ => "Agent acting",
        },
        "paused" => "Input pause requested",
        "error" => "Desktop action failed",
        "uncertain" => "Action needs review",
        _ => "Waiting for next desktop action",
    }
}
impl Render for ComputerPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let label = if self.error.is_some() {
            "Reconnect preview"
        } else if self.live {
            "Stop preview"
        } else {
            "Watch live"
        };
        let target = self
            .state
            .title
            .as_deref()
            .or(self.state.app.as_deref())
            .unwrap_or("No window selected");
        let time = self
            .captured_at
            .as_ref()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%H:%M:%S")
                    .to_string()
            });
        let live = self.live
            && self.frame_live
            && self.image.is_some()
            && self.error.is_none()
            && self
                .received_at
                .is_some_and(|at| at.elapsed() < Duration::from_secs(3));
        let detail = format!(
            "{} · {}{} · Read-only preview",
            self.host_name,
            target,
            time.map(|t| format!(" · Captured {t}")).unwrap_or_default()
        );
        let mut viewport = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden();
        if let Some(image) = self.image.clone() {
            viewport = viewport.child(
                img(ImageSource::Render(image))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        } else {
            viewport = viewport.child(
                div()
                    .px(px(16.))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(if self.error.is_some() {
                        "Preview unavailable"
                    } else if self.state.window_id.is_none() {
                        "Waiting for the agent to select a window…"
                    } else if self.live {
                        "Connecting…"
                    } else {
                        "Start preview to watch this window"
                    }),
            );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .child(viewport)
            .child(
                div()
                    .id("computer-player-status")
                    .w_full()
                    .h(px(28.))
                    .flex_none()
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .bg(theme.surface_card)
                    .tooltip(crate::settings::widgets::text_tooltip(detail))
                    .child(div().size(px(5.)).rounded_full().bg(if live {
                        theme.accent
                    } else {
                        theme.text_muted
                    }))
                    .child(
                        div()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(if live { "Live" } else { "Last frame" }),
                    )
                    .child(
                        div()
                            .id("computer-player-activity")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::text_xs())
                            .text_color(if self.error.is_some() {
                                theme.danger
                            } else {
                                theme.text_muted
                            })
                            .child(if self.error.is_some() {
                                "Preview unavailable"
                            } else {
                                activity(&self.state)
                            })
                            .when_some(
                                self.error.clone().or_else(|| self.state.error.clone()),
                                |view, error| {
                                    view.tooltip(crate::settings::widgets::text_tooltip(error))
                                },
                            ),
                    )
                    .child(
                        div()
                            .id("computer-live")
                            .role(Role::Button)
                            .aria_label(label)
                            .tab_index(0)
                            .size(px(24.))
                            .flex_none()
                            .mr(px(6.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(theme.text_muted)
                            .hover(|s| s.bg(theme.surface).text_color(theme.text_strong))
                            .focus_visible(|s| s.border_1().border_color(theme.accent))
                            .tooltip(crate::settings::widgets::text_tooltip(label))
                            .child(
                                crate::icons::icon(if self.error.is_some() {
                                    crate::icons::REFRESH
                                } else if self.live {
                                    crate::icons::STOP
                                } else {
                                    crate::icons::ACTION_PLAY
                                })
                                .size(px(11.))
                                .text_color(theme.text_muted),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_live(cx);
                                cx.stop_propagation();
                            }))
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    this.toggle_live(cx);
                                    cx.stop_propagation();
                                }
                            })),
                    ),
            )
    }
}
