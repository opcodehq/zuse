//! The interactive view an MCP server's tool brought, under its tool call.
//!
//! The page is untrusted and runs in the shell's sandbox (`zuse_mcp_apps`),
//! inside an embedded browser surface fed by [`host`]. What the shell asks for
//! here, the person has already agreed to. `internal-docs/mcp-apps.md` has the
//! whole picture.
mod context;
mod host;

use crate::{
    browser::{BrowserSurface, model::Presentation},
    icons,
    localization::message as tr,
    state::{AppState, EngineHandle},
    theme::Theme,
    tooltip::TooltipExt as _,
};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Render, SharedString,
    Subscription, Task, Window, div, prelude::*, px,
};
use host::{Host, Shell};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use zuse_i18n::messages as msg;
use zuse_mcp_apps::Snapshot;
use zuse_protocol::mcp_app::{Action, Consent, Frame, Open, Reply, Request};
use zuse_rpc::methods;
use zuse_viewport::privacy::SensitiveText;

pub(crate) const DEFAULT_HEIGHT: f32 = 200.0;
/// Longer than the shell gives the page, for a surface that never starts.
const LOAD_TIMEOUT: Duration = Duration::from_secs(45);
/// How long a page may take to finish when its row is far away.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// A message part, as the transcript shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub id: String,
    pub title: SharedString,
    pub server: SharedString,
    /// The lines of the tool's plain result, for a view that can't be shown.
    pub output: Vec<SharedString>,
    /// How many more lines the result has.
    pub truncated_by: usize,
    /// Where the whole result is kept when the chat doesn't hold it.
    pub output_ref: Option<SharedString>,
}

pub(crate) enum McpAppEvent {
    /// The row has another height.
    Layout,
    /// The view fills the window, or no longer does.
    FullScreen,
    /// Send this as the person's next message, then call
    /// [`McpApp::message_sent`].
    Send(String),
    /// The page had no use for a turn of the wheel.
    Wheel(f32),
}
impl EventEmitter<McpAppEvent> for McpApp {}

/// What the shell says (`crates/mcp-apps/src/shell.html`).
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum FromShell {
    Ready,
    Started,
    Failed,
    Closed,
    Size {
        height: f32,
    },
    Modes {
        fullscreen: bool,
    },
    Display {
        mode: String,
    },
    Wheel {
        delta: f32,
    },
    Link {
        url: String,
    },
    Call {
        id: u64,
        tool: String,
        arguments: Value,
        #[serde(default)]
        consent: Consent,
    },
    Read {
        id: u64,
        uri: String,
        #[serde(default)]
        consent: Consent,
    },
    Message {
        id: u64,
        text: String,
    },
    File {
        id: u64,
        name: String,
        encoded: bool,
        data: String,
    },
}

struct Page {
    host: Host,
    browser: Entity<BrowserSurface>,
    /// The context the shell was last told.
    context: Value,
    _messages: Task<()>,
    _timeout: Task<()>,
}

pub(crate) struct McpApp {
    part: Part,
    chat_id: String,
    state: Entity<AppState>,
    /// The connection the view was read through.
    engine: Option<EngineHandle>,
    feed: Option<Task<()>>,
    view: Option<Snapshot>,
    page: Option<Page>,
    hidden: bool,
    started: bool,
    failed: bool,
    live: Option<bool>,
    height: f32,
    can_expand: bool,
    full_screen: bool,
    focus: FocusHandle,
    /// What had the keyboard before the view filled the window.
    focused_before: Option<FocusHandle>,
    /// The shell's request for the message now with the composer.
    sending: Option<(Shell, u64)>,
    _watch: Subscription,
}

impl McpApp {
    /// `height` is what the view had when it was last shown.
    pub fn new(
        part: Part,
        chat_id: String,
        height: Option<f32>,
        state: Entity<AppState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let watch = cx.observe(&state, |this, _, cx| this.connect(cx));
        let mut view = Self {
            part,
            chat_id,
            state,
            engine: None,
            feed: None,
            view: None,
            page: None,
            hidden: false,
            started: false,
            failed: false,
            live: None,
            height: height.unwrap_or(DEFAULT_HEIGHT),
            can_expand: true,
            full_screen: false,
            focus: cx.focus_handle(),
            focused_before: None,
            sending: None,
            _watch: watch,
        };
        view.connect(cx);
        view
    }

    pub fn set_part(&mut self, part: &Part, cx: &mut Context<Self>) {
        if self.part != *part {
            self.part = part.clone();
            if self.failed {
                cx.emit(McpAppEvent::Layout);
            }
            cx.notify();
        }
    }

    /// The tool's plain result shows instead.
    pub fn has_failed(&self) -> bool {
        self.failed
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    pub fn is_full_screen(&self) -> bool {
        self.full_screen
    }

    /// Read the view, and follow whether its server can be reached, through
    /// the chat's current connection. A view already shown stays as it is.
    fn connect(&mut self, cx: &mut Context<Self>) {
        let engine = self.state.read(cx).engine().cloned();
        let same = match (&engine, &self.engine) {
            (Some(engine), Some(last)) => last.same_connection(engine),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.engine = engine.clone();
        let Some(engine) = engine else {
            self.feed = None;
            self.live = Some(false);
            cx.notify();
            return;
        };
        // One that couldn't be read gets another try over a new connection.
        if std::mem::take(&mut self.failed) {
            cx.emit(McpAppEvent::Layout);
        }
        let open = Open {
            chat_id: self.chat_id.clone(),
            part_id: self.part.id.clone(),
            target_device_id: self.target(cx),
        };
        self.feed = Some(cx.spawn(async move |this, cx| {
            let params = serde_json::to_value(&open).unwrap_or_default();
            let mut text = String::new();
            if let Ok(mut frames) = engine
                .client()
                .subscribe_scoped(methods::OPEN_MCP_APP, params)
                .await
            {
                while let Some(frame) = frames.recv().await {
                    match serde_json::from_value(frame) {
                        Ok(Frame::Piece { text: piece, last }) => {
                            text.push_str(&piece);
                            if !last {
                                continue;
                            }
                            let whole = std::mem::take(&mut text);
                            let read = cx
                                .background_executor()
                                .spawn(async move { Snapshot::decode(&whole) })
                                .await;
                            let Ok(view) = read else { break };
                            let shown = this.update(cx, |this, cx| {
                                this.view.get_or_insert(view);
                                cx.notify();
                            });
                            if shown.is_err() {
                                return;
                            }
                        }
                        Ok(Frame::Live { live }) => {
                            let told = this.update(cx, |this, cx| {
                                this.live = Some(live);
                                cx.notify();
                            });
                            if told.is_err() {
                                return;
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.live = Some(false);
                if this.view.is_none() {
                    this.fail(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The computer that has the chat.
    fn target(&self, cx: &App) -> String {
        let state = self.state.read(cx);
        let chat = state.chats.iter().find(|chat| chat.id == self.chat_id);
        chat.map(|chat| chat.device_id.clone())
            .or_else(|| state.local_device_id.clone())
            .unwrap_or_default()
    }

    /// Show the plain result instead.
    fn fail(&mut self, cx: &mut Context<Self>) {
        self.failed = true;
        self.page = None;
        self.view = None;
        self.started = false;
        self.show(false, cx);
        cx.emit(McpAppEvent::Layout);
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        self.engine = None;
        self.live = None;
        self.connect(cx);
    }

    fn show(&mut self, full_screen: bool, cx: &mut Context<Self>) {
        if self.full_screen != full_screen {
            self.full_screen = full_screen;
            cx.emit(McpAppEvent::FullScreen);
            cx.notify();
        }
    }

    /// The row is far away: let the page finish what it is doing, then let go
    /// of it. It starts again from its last result.
    pub fn set_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
        if let Some(page) = &self.page {
            let presentation = if hidden {
                Presentation::Hidden
            } else {
                Presentation::Live
            };
            page.browser
                .update(cx, |browser, cx| browser.set_presentation(presentation, cx));
        }
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.page.as_ref() {
            page.browser.update(cx, |browser, cx| {
                browser.set_presentation(Presentation::Hidden, cx);
            });
        }
        if let Some(page) = self.page.as_ref().filter(|_| self.started) {
            page.host.shell.send(&json!({ "type": "close" }));
            // Nothing else holds the view now, and its page may still call.
            let view = cx.entity();
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(CLOSE_TIMEOUT).await;
                drop(view);
            })
            .detach();
        }
    }

    /// Whether the message of [`McpAppEvent::Send`] went out.
    pub fn message_sent(&mut self, sent: bool) {
        if let Some((shell, id)) = self.sending.take() {
            let reply = if sent {
                Ok(json!({}))
            } else {
                Err("The message wasn't sent.".to_owned())
            };
            shell.reply(id, reply);
        }
    }

    fn heard(&mut self, message: FromShell, cx: &mut Context<Self>) {
        // An answer goes to the page that asked, not to one that replaced it.
        let Some(shell) = self.page.as_ref().map(|page| page.host.shell.clone()) else {
            return;
        };
        match message {
            FromShell::Ready => self.open(cx),
            FromShell::Started => {
                self.started = true;
                cx.notify();
            }
            FromShell::Failed => self.fail(cx),
            FromShell::Closed => self.page = None,
            FromShell::Size { height } => {
                let height = height.clamp(1.0, 4000.0);
                if (self.height - height).abs() >= 1.0 {
                    self.height = height;
                    cx.emit(McpAppEvent::Layout);
                    cx.notify();
                }
            }
            FromShell::Modes { fullscreen } => {
                self.can_expand = fullscreen;
                cx.notify();
            }
            FromShell::Display { mode } => self.show(mode == "fullscreen", cx),
            FromShell::Wheel { delta } => cx.emit(McpAppEvent::Wheel(delta)),
            FromShell::Link { url } => {
                if url.starts_with("https://") || url.starts_with("http://") {
                    cx.open_url(&url);
                }
            }
            FromShell::Call {
                id,
                tool,
                arguments,
                consent,
            } => self.act(shell, id, Action::Call { tool, arguments }, consent, cx),
            FromShell::Read { id, uri, consent } => {
                self.act(shell, id, Action::Read { uri }, consent, cx)
            }
            FromShell::Message { id, text } => {
                self.message_sent(false);
                self.sending = Some((shell, id));
                cx.emit(McpAppEvent::Send(text));
            }
            FromShell::File {
                id,
                name,
                encoded,
                data,
            } => self.save(shell, id, name, encoded, data, cx),
        }
    }

    /// Hand the shell the view it asked for.
    fn open(&self, cx: &App) {
        let (Some(page), Some(view)) = (&self.page, &self.view) else {
            return;
        };
        let Ok(Value::Object(mut open)) = serde_json::to_value(view) else {
            return;
        };
        let rest = json!({
            "type": "open",
            "context": page.context,
            "version": env!("CARGO_PKG_VERSION"),
            "height": self.height,
            "relayWheel": true,
            "labels": {
                "allow": tr(cx, msg::native::mcp_app_allow),
                "always": tr(cx, msg::native::mcp_app_always),
                "deny": tr(cx, msg::native::mcp_app_deny),
                "runTool": tr(cx, |l| msg::native::mcp_app_run_tool(l, "{server}", "{tool}")),
                "openLink": tr(cx, msg::native::mcp_app_open_link),
                "sendMessage": tr(cx, |l| msg::native::mcp_app_send_message(l, "{server}")),
                "saveFile": tr(cx, msg::native::mcp_app_save_file),
            },
        });
        if let Value::Object(rest) = rest {
            open.extend(rest);
        }
        page.host.shell.send(&Value::Object(open));
    }

    /// Run what the page asked of its server.
    fn act(&self, shell: Shell, id: u64, action: Action, consent: Consent, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return shell.reply(id, Err("Not connected.".into()));
        };
        let request = Request {
            chat_id: self.chat_id.clone(),
            part_id: self.part.id.clone(),
            target_device_id: self.target(cx),
            action,
            consent,
        };
        cx.spawn(async move |_, _| {
            let params = serde_json::to_value(&request).unwrap_or_default();
            let called = engine
                .client()
                .call_as::<Reply>(methods::CALL_MCP_APP, params);
            let reply = match called.await {
                Ok(reply) => serde_json::to_value(reply).map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            shell.reply(id, reply);
        })
        .detach();
    }

    /// Ask where the file goes and write it there.
    fn save(
        &self,
        shell: Shell,
        id: u64,
        name: String,
        encoded: bool,
        data: String,
        cx: &mut Context<Self>,
    ) {
        let place =
            cx.prompt_for_new_path(&crate::files::download::downloads_directory(), Some(&name));
        cx.spawn(async move |_, cx| {
            let saved = async {
                let Ok(Ok(Some(path))) = place.await else {
                    return Err("The file wasn't saved.".to_owned());
                };
                let write = async move {
                    use base64::Engine as _;
                    let bytes = if encoded {
                        base64::engine::general_purpose::STANDARD
                            .decode(data)
                            .map_err(|error| error.to_string())?
                    } else {
                        data.into_bytes()
                    };
                    std::fs::write(path, bytes).map_err(|error| error.to_string())
                };
                cx.background_executor().spawn(write).await
            };
            shell.reply(id, saved.await.map(|()| json!({})));
        })
        .detach();
    }

    /// Start the page once there is a view, and keep it told of the look.
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hidden {
            return;
        }
        let Some(view) = &self.view else {
            return;
        };
        let locale = crate::localization::localizer(cx).locale().code();
        let context = context::host_context(Theme::of(cx), self.full_screen, locale);
        if let Some(page) = &mut self.page {
            if page.context != context {
                page.host
                    .shell
                    .send(&json!({ "type": "context", "context": context }));
                page.context = context;
            }
            return;
        }
        let (from_shell, mut messages) = tokio::sync::mpsc::unbounded_channel();
        let runtime = gpui_tokio::Tokio::handle(cx);
        let host = match Host::start(&runtime, &view.page.domains, from_shell) {
            Ok(host) => host,
            Err(error) => {
                tracing::warn!(%error, "a view's page can't be served");
                return self.fail(cx);
            }
        };
        // A surface takes the keyboard when it loads. A view starts by itself,
        // so someone may be typing.
        let focused = window.focused(cx);
        let browser = cx.new(|cx| BrowserSurface::new(Default::default(), false, window, cx));
        browser.update(cx, |browser, cx| {
            browser.hide_toolbar();
            browser.set_presentation(Presentation::Live, cx);
            browser.navigate(&host.url, window, cx);
        });
        match focused {
            Some(focused) => window.focus(&focused, cx),
            None => window.blur(),
        }
        self.page = Some(Page {
            host,
            browser,
            context,
            _messages: cx.spawn(async move |this, cx| {
                while let Some(message) = messages.recv().await {
                    let Ok(message) = serde_json::from_value(message) else {
                        continue;
                    };
                    if this.update(cx, |this, cx| this.heard(message, cx)).is_err() {
                        return;
                    }
                }
            }),
            _timeout: cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LOAD_TIMEOUT).await;
                let _ = this.update(cx, |this, cx| {
                    if !this.started {
                        this.fail(cx);
                    }
                });
            }),
        });
    }

    fn header(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ended = !self.failed && self.live == Some(false);
        let ended_detail = if self.engine.is_some() {
            tr(cx, msg::native::mcp_app_ended_detail)
        } else {
            tr(cx, msg::native::mcp_app_waiting)
        };
        let full_screen = self.full_screen;
        let (glyph, label) = if full_screen {
            (
                icons::COLLAPSE_ARROWS,
                msg::native::mcp_app_exit_full_screen as fn(&zuse_i18n::Localizer) -> String,
            )
        } else {
            (
                icons::EXPAND_ARROWS,
                msg::native::mcp_app_full_screen as fn(&zuse_i18n::Localizer) -> String,
            )
        };
        let label = tr(cx, label);
        let hover = theme.element_hover;
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_h(px(24.0))
            .text_size(crate::typography::text_sm())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(SensitiveText::new(self.part.title.clone())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(40.0))
                    .truncate()
                    .text_color(theme.text_faint)
                    .child(self.part.server.clone()),
            )
            .when(ended, |row| {
                row.child(
                    div()
                        .id("mcp-app-ended")
                        .flex_none()
                        .px(px(7.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(theme.pill_bg())
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .tip(ended_detail)
                        .child(tr(cx, msg::native::mcp_app_ended)),
                )
            })
            .when(!self.failed && self.can_expand && self.started, |row| {
                row.child(
                    div()
                        .id("mcp-app-expand")
                        .role(gpui::Role::Button)
                        .aria_label(label.clone())
                        .tab_index(0)
                        .flex_none()
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover))
                        .tip(label)
                        .child(
                            icons::icon(glyph)
                                .size(px(13.0))
                                .text_color(theme.text_muted),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.show(!full_screen, cx))),
                )
            })
            .into_any_element()
    }

    fn surface(&self, theme: &Theme, cx: &App) -> AnyElement {
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme.bg)
            .children(self.page.as_ref().map(|page| {
                div()
                    .size_full()
                    // A page that hasn't started paints blank.
                    .opacity(if self.started { 1.0 } else { 0.0 })
                    .child(page.browser.clone())
            }))
            .when(!self.started, |stage| {
                stage.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text_faint)
                        .child(if self.engine.is_some() {
                            tr(cx, msg::native::mcp_app_loading)
                        } else {
                            tr(cx, msg::native::mcp_app_waiting)
                        }),
                )
            })
            .into_any_element()
    }

    /// The view over the whole window. The same surface moves there and back,
    /// so the page keeps running.
    pub fn render_full_screen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.prepare(window, cx);
        if self.focused_before.is_none() {
            self.focused_before = window.focused(cx);
            window.focus(&self.focus, cx);
        }
        let theme = Theme::of(cx).clone();
        let size = window.viewport_size();
        // Room for the window's own buttons.
        let inset = if cfg!(target_os = "macos") {
            84.0
        } else {
            16.0
        };
        gpui::deferred(
            gpui::anchored()
                .position(gpui::point(px(0.0), px(0.0)))
                .child(
                    div()
                        .id("mcp-app-full-screen")
                        .role(gpui::Role::Dialog)
                        .aria_label(self.part.title.clone())
                        .occlude()
                        .track_focus(&self.focus)
                        .w(size.width)
                        .h(size.height)
                        .bg(theme.bg)
                        .flex()
                        .flex_col()
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                cx.stop_propagation();
                                this.show(false, cx);
                            }
                        }))
                        .child(
                            div()
                                .flex_none()
                                .h(px(44.0))
                                .pl(px(inset))
                                .pr(px(12.0))
                                .border_b_1()
                                .border_color(theme.border)
                                .flex()
                                .flex_col()
                                .justify_center()
                                .child(self.header(&theme, cx)),
                        )
                        .child(div().flex_1().min_h_0().child(self.surface(&theme, cx))),
                ),
        )
        .priority(3)
        .into_any_element()
    }

    fn plain_result(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hover = theme.element_hover;
        let note = if self.part.output.is_empty() {
            tr(cx, msg::native::mcp_app_failed)
        } else {
            tr(cx, msg::native::mcp_app_failed_result)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text_muted)
                    .child(
                        icons::icon(icons::DANGER_TRIANGLE)
                            .flex_none()
                            .size(px(13.0))
                            .text_color(theme.warning),
                    )
                    .child(div().flex_1().min_w_0().child(note))
                    .child(
                        div()
                            .id("mcp-app-retry")
                            .role(gpui::Role::Button)
                            .tab_index(0)
                            .flex_none()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(move |style| style.bg(hover))
                            .text_color(theme.text)
                            .child(tr(cx, msg::native::mcp_app_retry))
                            .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                    ),
            )
            .when(!self.part.output.is_empty(), |result| {
                result.child(
                    div()
                        .id("mcp-app-output")
                        .max_h(px(240.0))
                        .overflow_y_scroll()
                        .rounded(px(8.0))
                        .bg(theme.pill_bg())
                        .px(px(10.0))
                        .py(px(8.0))
                        .font_family(crate::typography::code_effective_family_name(cx))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .children(
                            self.part
                                .output
                                .iter()
                                .cloned()
                                .map(|line| div().child(SensitiveText::new(line))),
                        )
                        .when(self.part.truncated_by > 0, |lines| {
                            lines.child(crate::transcript::more_lines_row(
                                self.part.truncated_by,
                                theme,
                            ))
                        }),
                )
            })
            .into_any_element()
    }
}

impl Render for McpApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.full_screen {
            if let Some(before) = self.focused_before.take() {
                window.focus(&before, cx);
            }
            if !self.failed {
                self.prepare(window, cx);
            }
        }
        let theme = Theme::of(cx).clone();
        let body = if self.failed {
            self.plain_result(&theme, cx)
        } else {
            let border = self.view.as_ref().and_then(|view| view.page.border) != Some(false);
            div()
                .w_full()
                .h(px(self.height + if border { 2.0 } else { 0.0 }))
                .when(border, |stage| {
                    stage
                        .border_1()
                        .border_color(theme.border)
                        .rounded(px(12.0))
                        .overflow_hidden()
                })
                // While it fills the window, its place here stays.
                .when(!self.full_screen, |stage| {
                    stage.child(self.surface(&theme, cx))
                })
                .into_any_element()
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(self.header(&theme, cx))
            .child(body)
    }
}
