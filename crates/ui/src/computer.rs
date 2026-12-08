//! A read-only view of the window this chat's agent is using. The shell owns
//! the surrounding player and feeds it the agent's activity.
use crate::{
    icons::{self, icon},
    settings::widgets::{ActionTone, action_button},
    state::EngineHandle,
    theme::Theme,
};
use gpui::{
    Context, ImageSource, KeyDownEvent, ObjectFit, Render, RenderImage, Role, SharedString, Task,
    Window, div, img, prelude::*, px,
};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use zuse_protocol::desktop::{Preview, State};
use zuse_rpc::methods;

/// How long one frame may be called live.
const FRESH: Duration = Duration::from_secs(3);

/// What the picture is, so that nothing empty or old is ever called live.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Picture {
    Connecting,
    Live,
    /// A real but old frame.
    Stale,
    /// No frame, and not trying for one.
    Failed,
}
fn picture(image: bool, age: Option<Duration>, failed: bool) -> Picture {
    match (image, failed) {
        (false, true) => Picture::Failed,
        (false, false) => Picture::Connecting,
        (true, false) if age.is_some_and(|age| age < FRESH) => Picture::Live,
        (true, _) => Picture::Stale,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tone {
    Live,
    Quiet,
    Warning,
    Danger,
}
/// The header's one status: trouble with the agent's action first, then the
/// picture, then what the agent is doing.
fn status(state: &State, picture: Option<Picture>, captured: Option<&str>) -> (Tone, SharedString) {
    match state.phase.as_str() {
        "error" => return (Tone::Danger, "Action failed".into()),
        "uncertain" => return (Tone::Warning, "Check result".into()),
        _ => {}
    }
    let tone = match picture {
        Some(Picture::Connecting) => return (Tone::Quiet, "Connecting…".into()),
        Some(Picture::Failed) => return (Tone::Quiet, "No preview".into()),
        Some(Picture::Stale) => {
            return (
                Tone::Quiet,
                captured.map_or("Last frame".into(), |at| format!("Last frame {at}").into()),
            );
        }
        Some(Picture::Live) => Tone::Live,
        None => Tone::Quiet,
    };
    let label = match (state.phase.as_str(), state.tool.as_deref()) {
        ("observing", _) => "Reading",
        ("acting", Some("desktop_type" | "desktop_paste" | "desktop_key")) => "Typing",
        ("acting", Some("desktop_click" | "desktop_pointer")) => "Clicking",
        ("acting", Some("desktop_scroll")) => "Scrolling",
        ("acting", _) => "Working",
        ("paused", _) => "Input paused",
        _ if tone == Tone::Live => "Live",
        _ => "",
    };
    (tone, label.into())
}

pub(crate) struct ComputerPane {
    engine: EngineHandle,
    chat: String,
    host: String,
    state: State,
    active: bool,
    image: Option<Arc<RenderImage>>,
    received_at: Option<Instant>,
    captured_at: Option<String>,
    aspect: Option<f32>,
    error: Option<String>,
    frames: Option<Task<()>>,
    clock: Option<Task<()>>,
}
impl ComputerPane {
    pub(crate) fn new(engine: EngineHandle, chat: String, host: String) -> Self {
        Self {
            engine,
            chat,
            host,
            state: State::default(),
            active: false,
            image: None,
            received_at: None,
            captured_at: None,
            aspect: None,
            error: None,
            frames: None,
            clock: None,
        }
    }
    /// The chat and turn this shows.
    pub(crate) fn turn(&self) -> (&str, u64) {
        (&self.chat, self.state.turn)
    }
    /// The watched app, and its window's title where that adds something.
    pub(crate) fn title(&self) -> (SharedString, Option<SharedString>) {
        let title = self.state.title.clone();
        match (self.state.app.clone(), title) {
            (Some(app), Some(title)) if !title.eq_ignore_ascii_case(&app) => {
                (app.into(), Some(title.into()))
            }
            (Some(app), _) => (app.into(), None),
            (None, Some(title)) => (title.into(), None),
            (None, None) => ("Window".into(), None),
        }
    }
    pub(crate) fn status(&self) -> (Tone, SharedString) {
        status(
            &self.state,
            self.active.then(|| self.picture()),
            self.captured_at.as_deref(),
        )
    }
    /// What went wrong with the agent's last action on this window.
    pub(crate) fn action_error(&self) -> Option<SharedString> {
        self.state.error.clone().map(Into::into)
    }
    /// Width over height of the watched window, remembered while hidden.
    pub(crate) fn aspect(&self) -> Option<f32> {
        self.aspect
    }
    fn picture(&self) -> Picture {
        picture(
            self.image.is_some(),
            self.received_at.map(|at| at.elapsed()),
            self.error.is_some(),
        )
    }
    fn clear_image(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.image.take() {
            cx.defer(move |cx| ImageSource::Render(image).evict(None, cx));
        }
        self.captured_at = None;
        self.received_at = None;
    }
    pub(crate) fn set_state(&mut self, state: State, cx: &mut Context<Self>) {
        let moved = self.state.target() != state.target();
        // Newer activity on the same window is a reason to try again.
        let recovered = self.error.is_some() && self.state.revision != state.revision;
        self.state = state;
        if moved {
            self.clear_image(cx);
            self.aspect = None;
        }
        if self.active && (moved || recovered) {
            self.start_frames(cx);
        }
        cx.notify();
    }
    #[cfg(test)]
    pub(crate) fn is_active(&self) -> bool {
        self.active
    }
    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.frames = None;
        self.clock = None;
        if !active {
            self.clear_image(cx);
            return;
        }
        self.clock = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
        self.start_frames(cx);
    }
    fn start_frames(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let engine = self.engine.clone();
        let chat = self.chat.clone();
        let host = self.host.clone();
        self.frames = Some(cx.spawn(async move |this, cx| {
            let result: Result<(), String> = async {
                let mut frames = engine
                    .client()
                    .subscribe_checked(
                        methods::WATCH_DESKTOP_FRAMES,
                        json!({"chatId":chat,"targetDeviceId":host,"live":true}),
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
                    let aspect = frame.width as f32 / frame.height.max(1) as f32;
                    let image = cx
                        .background_executor()
                        .spawn(async move { crate::simulator::decode_frame(frame) })
                        .await?;
                    this.update(cx, |this, cx| {
                        if this.state.target() != preview.state.target() {
                            return;
                        }
                        this.clear_image(cx);
                        this.image = Some(image);
                        this.aspect = Some(aspect);
                        this.received_at = Some(Instant::now());
                        this.captured_at = preview.state.captured_at.and_then(|at| {
                            let at = chrono::DateTime::parse_from_rfc3339(&at).ok()?;
                            let at = at.with_timezone(&chrono::Local);
                            Some(at.format("%H:%M").to_string())
                        });
                        cx.notify();
                    })
                    .map_err(|e| e.to_string())?;
                }
                Err("The connection to this computer closed.".into())
            }
            .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(error);
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }
    fn retry_button(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        action_button(theme, ActionTone::Filled)
            .min_h(px(22.))
            .px(px(10.))
            .id("computer-retry")
            .role(Role::Button)
            .aria_label("Retry preview")
            .tab_index(0)
            .focus_visible(|s| s.bg(theme.element_active))
            .child("Retry")
            .on_click(cx.listener(|this, _, _, cx| {
                this.start_frames(cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.start_frames(cx);
                    cx.stop_propagation();
                }
            }))
    }
}
impl Render for ComputerPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let picture = self.picture();
        let detail: SharedString = self.error.clone().unwrap_or_default().into();
        let view = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .rounded(px(8.))
            .overflow_hidden()
            .bg(theme.surface)
            .text_size(crate::typography::text_xs())
            .text_color(theme.text_muted);
        let Some(image) = self.image.clone() else {
            return view
                .child(
                    icon(icons::MONITOR)
                        .size(px(16.))
                        .text_color(theme.text_faint),
                )
                .child(if picture == Picture::Failed {
                    "Can’t show this window right now"
                } else {
                    "Connecting to window…"
                })
                .when(picture == Picture::Failed, |view| {
                    view.child(
                        div()
                            .max_w(px(280.))
                            .px(px(12.))
                            .text_center()
                            .line_clamp(2)
                            .text_color(theme.text_faint)
                            .child(detail),
                    )
                    .child(self.retry_button(&theme, cx))
                });
        };
        view.child(
            img(ImageSource::Render(image))
                .size_full()
                .rounded(px(8.))
                .object_fit(ObjectFit::Contain)
                .when(picture == Picture::Stale, |image| image.opacity(0.6)),
        )
        .when(self.error.is_some(), |view| {
            view.child(
                div()
                    .id("computer-stale")
                    .absolute()
                    .bottom(px(8.))
                    .pl(px(10.))
                    .pr(px(4.))
                    .py(px(4.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(crate::popover::surface_bg(&theme))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child("Preview stopped")
                    .child(self.retry_button(&theme, cx))
                    .tooltip(crate::settings::widgets::text_tooltip(detail)),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_recent_real_frame_is_live_and_only_a_real_frame_is_a_last_frame() {
        let recent = Some(Duration::from_millis(200));
        let old = Some(FRESH);
        assert_eq!(picture(false, None, false), Picture::Connecting);
        assert_eq!(picture(false, None, true), Picture::Failed);
        assert_eq!(picture(true, recent, false), Picture::Live);
        assert_eq!(picture(true, old, false), Picture::Stale);
        assert_eq!(picture(true, recent, true), Picture::Stale);
        for shown in [Picture::Connecting, Picture::Failed, Picture::Live] {
            let (_, label) = status(&State::default(), Some(shown), Some("14:02"));
            assert!(!label.contains("Last frame"), "{shown:?}: {label}");
        }
        let (_, label) = status(&State::default(), Some(Picture::Stale), Some("14:02"));
        assert_eq!(label, "Last frame 14:02");
    }

    #[test]
    fn status_puts_failed_actions_first_and_names_activity_only_over_a_live_picture() {
        let state = |phase: &str, tool: &str| State {
            phase: phase.into(),
            tool: Some(tool.into()),
            ..State::default()
        };
        let live = Some(Picture::Live);
        let failed = status(&state("error", "desktop_click"), live, None);
        assert_eq!(failed, (Tone::Danger, "Action failed".into()));
        let unsure = status(&state("uncertain", "desktop_click"), live, None);
        assert_eq!(unsure, (Tone::Warning, "Check result".into()));
        let typing = status(&state("acting", "desktop_type"), live, None);
        assert_eq!(typing, (Tone::Live, "Typing".into()));
        let typing = state("acting", "desktop_type");
        let connecting = status(&typing, Some(Picture::Connecting), None);
        assert_eq!(connecting, (Tone::Quiet, "Connecting…".into()));
        // Minimized: no picture, so nothing claims to be live.
        let idle = state("idle", "desktop_observe");
        assert_eq!(status(&idle, live, None), (Tone::Live, "Live".into()));
        assert_eq!(status(&idle, None, None), (Tone::Quiet, "".into()));
    }
}
