//! Bounded, in-memory views of the desktop state an agent actually observed.
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::watch;
use zuse_harness::{Error, ToolContext, ToolOutput, native_tools::Extensions};
use zuse_protocol::{desktop::State, simulators::Frame};

/// Every refusal names the one switch, so agents never hunt for another.
pub(crate) const OFF: &str = "Computer use is off on this computer, or was changed during this turn. It is controlled only by the user in Settings → Computer use.";

/// Calls about no particular window. They never select, replace or fault what
/// the preview shows; their errors belong to the transcript.
const UNTARGETED: &[&str] = &[
    "desktop_apps",
    "desktop_browser",
    "desktop_installed_apps",
    "desktop_launch",
    "desktop_status",
    "desktop_windows",
];
/// Interrupting these leaves nothing uncertain.
const READS: &[&str] = &["desktop_capture", "desktop_observe", "desktop_wait"];

struct Entry {
    state: watch::Sender<State>,
    frame: Option<Arc<Frame>>,
    /// How the agent names the observed app.
    alias: Option<String>,
    /// The call the target came from; a slower earlier call cannot replace it.
    observed: u64,
    /// The last turn its preview was prepared for.
    prepared: u64,
}
impl Entry {
    /// Forget the target and pixels. The newer revision keeps calls still
    /// unwinding from restoring them.
    fn reset(&mut self, revision: u64) {
        self.frame = None;
        self.alias = None;
        self.observed = revision;
        self.state.send_replace(State {
            revision,
            phase: "idle".into(),
            ..State::default()
        });
    }
}
#[derive(Clone, Copy)]
struct Call {
    revision: u64,
    turn: u64,
    /// Addresses the watched window, so its failure is worth showing there.
    watched: bool,
}
#[derive(Clone, Default)]
pub(crate) struct Desktops(
    Arc<Mutex<HashMap<String, Entry>>>,
    Arc<AtomicU64>,
    /// Each chat's turn in progress. Locked after the entries.
    Arc<Mutex<HashMap<String, u64>>>,
    Prepare,
);
/// Gets a chat's preview ready to be shown.
type Prepare = Arc<OnceLock<Box<dyn Fn(String) + Send + Sync>>>;
impl Desktops {
    /// Forget every chat's target and pixels once computer use changes.
    pub(crate) fn clear(&self) {
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for entry in entries.values_mut() {
            entry.reset(self.next());
        }
    }
    fn next(&self) -> u64 {
        self.1.fetch_add(1, Ordering::Relaxed) + 1
    }
    fn turn(&self, chat: &str) -> Option<u64> {
        let turns = self.2.lock().unwrap_or_else(|e| e.into_inner());
        turns.get(chat).copied()
    }
    pub(crate) fn on_prepare(&self, prepare: impl Fn(String) + Send + Sync + 'static) {
        let _ = self.3.set(Box::new(prepare));
    }
    /// The agent has started using the computer. Once a turn, and only while
    /// somebody has the chat open, get ready to show the window it will choose.
    fn prepare(&self, chat: &str) {
        {
            let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let Some(turn) = self.turn(chat) else { return };
            let Some(entry) = entries
                .get_mut(chat)
                .filter(|entry| entry.prepared != turn && entry.state.receiver_count() > 0)
            else {
                return;
            };
            entry.prepared = turn;
        }
        if let Some(prepare) = self.3.get() {
            prepare(chat.into());
        }
    }
    /// Whether the chat's agent is in a turn. What it watches ends with the
    /// turn, and calls outliving it are no longer shown.
    pub(crate) fn set_turn(&self, chat: &str, active: bool) {
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut turns = self.2.lock().unwrap_or_else(|e| e.into_inner());
        if active {
            turns.entry(chat.into()).or_insert_with(|| self.next());
        } else if turns.remove(chat).is_some()
            && let Some(entry) = entries.get_mut(chat)
        {
            entry.reset(self.next());
        }
    }
    fn with<T>(&self, chat: &str, f: impl FnOnce(&mut Entry) -> T) -> T {
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !entries.contains_key(chat) && entries.len() >= 32 {
            if let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, entry)| {
                    (
                        entry.state.receiver_count() > 0,
                        entry.state.borrow().updated_at.clone(),
                    )
                })
                .map(|(id, _)| id.clone())
            {
                entries.remove(&oldest);
            }
        }
        f(entries.entry(chat.into()).or_insert_with(|| Entry {
            state: watch::channel(State {
                phase: "idle".into(),
                ..State::default()
            })
            .0,
            frame: None,
            alias: None,
            observed: 0,
            prepared: 0,
        }))
    }
    pub(crate) fn watch(&self, chat: &str) -> watch::Receiver<State> {
        self.with(chat, |entry| entry.state.subscribe())
    }
    pub(crate) fn current(&self, chat: &str) -> (State, Option<Arc<Frame>>) {
        self.with(chat, |entry| {
            (entry.state.borrow().clone(), entry.frame.clone())
        })
    }
    pub(crate) fn wrap(&self, chat: String, inner: Arc<dyn Extensions>) -> Arc<dyn Extensions> {
        Arc::new(Observed {
            desktop: self.clone(),
            chat,
            inner,
        })
    }
    /// `None` outside a turn: there is nobody to show the call to.
    fn begin(&self, chat: &str, tool: &str, input: &Value) -> Option<Call> {
        self.with(chat, |entry| {
            let turn = self.turn(chat)?;
            let mut state = entry.state.borrow().clone();
            state.turn = turn;
            state.revision = self.next();
            state.phase = if READS.contains(&tool) {
                "observing"
            } else {
                "acting"
            }
            .into();
            state.tool = Some(tool.into());
            state.updated_at = Some(chrono::Utc::now().to_rfc3339());
            state.error = None;
            let watched = state.target().is_some_and(|(pid, window)| {
                input["windowId"].as_u64().is_none_or(|id| id == window)
                    && input["app"].as_str().is_none_or(|app| {
                        app == pid.to_string()
                            || [&state.app, &entry.alias]
                                .into_iter()
                                .flatten()
                                .any(|name| name.eq_ignore_ascii_case(app))
                    })
            });
            let revision = state.revision;
            entry.state.send_replace(state);
            Some(Call {
                revision,
                turn,
                watched,
            })
        })
    }
    fn finish(
        &self,
        chat: &str,
        call: Call,
        tool: &str,
        app: Option<&str>,
        result: Option<&Result<ToolOutput, Error>>,
    ) {
        self.with(chat, |entry| {
            if self.turn(chat) != Some(call.turn) {
                return;
            }
            let mut state = entry.state.borrow().clone();
            let now = chrono::Utc::now().to_rfc3339();
            // Only a successful observation says which window is in use.
            if let Some(Ok(output)) = result
                && call.revision > entry.observed
            {
                let (snapshot, frame) = observation(output);
                if let Some((snapshot, target)) = snapshot.and_then(|snapshot| {
                    let target = snapshot["pid"].as_u64()?;
                    Some((target, snapshot["windowId"].as_u64()?)).map(|t| (snapshot, t))
                }) {
                    entry.observed = call.revision;
                    entry.alias = app.map(Into::into);
                    if state.target() != Some(target) {
                        entry.frame = None;
                        state.captured_at = None;
                        state.error = None;
                    }
                    let text = |key: &str| {
                        snapshot[key]
                            .as_str()
                            .filter(|text| !text.trim().is_empty())
                            .map(str::to_owned)
                    };
                    (state.pid, state.window_id) = (Some(target.0), Some(target.1));
                    state.app = text("app").or_else(|| {
                        app.filter(|app| app.parse::<u64>().is_err())
                            .map(Into::into)
                    });
                    state.title = text("title");
                    if let Some(frame) = frame {
                        entry.frame = Some(Arc::new(frame));
                        state.captured_at = Some(now.clone());
                    }
                }
            }
            // A newer call owns the activity line.
            if state.revision == call.revision {
                let read = READS.contains(&tool);
                let (phase, error) = match result {
                    Some(Ok(_)) if tool == "desktop_pause" => ("paused", None),
                    Some(Ok(_)) => ("idle", None),
                    _ if !call.watched => ("idle", None),
                    None | Some(Err(Error::Interrupted)) if read => ("idle", None),
                    Some(Err(error)) => (
                        if matches!(error, Error::Paused(_)) && !read {
                            "uncertain"
                        } else {
                            "error"
                        },
                        Some(readable(error)),
                    ),
                    None => (
                        "uncertain",
                        Some(
                            "Desktop call interrupted. Inspect the target before retrying input."
                                .into(),
                        ),
                    ),
                };
                state.phase = phase.into();
                state.error = error;
                state.updated_at = Some(now);
            }
            entry.state.send_replace(state);
        });
    }
}

struct Observed {
    desktop: Desktops,
    chat: String,
    inner: Arc<dyn Extensions>,
}
#[async_trait]
impl Extensions for Observed {
    fn servers(&self) -> Value {
        self.inner.servers()
    }
    fn computer_use(&self) -> bool {
        self.inner.computer_use()
    }
    fn read_only(&self, server: &str, tool: &str) -> bool {
        self.inner.read_only(server, tool)
    }
    async fn tools(
        &self,
        server: &str,
        cursor: Option<String>,
        context: ToolContext,
    ) -> Result<Value, Error> {
        self.inner.tools(server, cursor, context).await
    }
    async fn call(
        &self,
        server: &str,
        tool: &str,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, Error> {
        if server != zuse_harness::native_tools::COMPUTER_USE_SERVER {
            return self.inner.call(server, tool, arguments, context).await;
        }
        if !self.inner.computer_use() {
            return Err(Error::Tool(OFF.into()));
        }
        self.desktop.prepare(&self.chat);
        if UNTARGETED.contains(&tool) {
            return self.inner.call(server, tool, arguments, context).await;
        }
        let Some(call) = self.desktop.begin(&self.chat, tool, &arguments) else {
            return self.inner.call(server, tool, arguments, context).await;
        };
        struct Pending<'a> {
            owner: &'a Observed,
            tool: &'a str,
            call: Call,
            done: bool,
        }
        impl Drop for Pending<'_> {
            fn drop(&mut self) {
                if !self.done {
                    self.owner
                        .desktop
                        .finish(&self.owner.chat, self.call, self.tool, None, None);
                }
            }
        }
        let mut pending = Pending {
            owner: self,
            tool,
            call,
            done: false,
        };
        let app = arguments["app"].as_str().map(str::to_owned);
        let result = self.inner.call(server, tool, arguments, context).await;
        self.desktop.finish(
            &self.chat,
            pending.call,
            tool,
            app.as_deref(),
            Some(&result),
        );
        pending.done = true;
        result
    }
}

/// A runtime error's own sentence, out of its MCP and JSON wrapping.
pub(crate) fn readable(error: &Error) -> String {
    let text = error.to_string();
    let message = text.find('{').and_then(|start| {
        let reply: Value = serde_json::from_str(&text[start..]).ok()?;
        let inner = reply["content"][0]["text"].as_str()?;
        Some(match serde_json::from_str::<Value>(inner) {
            Ok(value) => value["error"]["message"].as_str()?.to_owned(),
            Err(_) => inner.to_owned(),
        })
    });
    message.unwrap_or(text).chars().take(2000).collect()
}

/// CU uses JSON text observations and native image parts. Keep the last real pixels.
pub(crate) fn observation(output: &ToolOutput) -> (Option<Value>, Option<Frame>) {
    let parts = match output {
        ToolOutput::Mixed { parts, .. } => parts.clone(),
        ToolOutput::Text(text) => serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|v| v["content"].as_array().cloned())
            .unwrap_or_default(),
        _ => vec![],
    };
    let mut snapshot = None;
    let mut frame = None;
    for part in parts {
        if part["type"] == "text" {
            if let Some(value) = part["text"]
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
            {
                if let Some(pixels) = preview_pixels(&value["frame"]) {
                    frame = Some(pixels);
                }
                let value = value.get("snapshot").unwrap_or(&value);
                if value["windowId"].is_u64() {
                    snapshot = Some(value.clone());
                }
            }
        } else if part["type"] == "file" && part["mediaType"] == "image/png" {
            if let Some(data) = part["data"]["data"]
                .as_str()
                .filter(|s| s.len() <= 6 * 1024 * 1024)
            {
                if let Ok(bytes) = STANDARD.decode(data) {
                    if bytes.len() >= 24 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
                        let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
                        let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
                        if width > 0
                            && height > 0
                            && width <= 8192
                            && height <= 8192
                            && u64::from(width) * u64::from(height) <= 32_000_000
                        {
                            frame = Some(Frame {
                                data: data.into(),
                                mime_type: "image/png".into(),
                                width,
                                height,
                            });
                        }
                    }
                }
            }
        }
    }
    (snapshot, frame)
}

/// Validate encoded dimensions before any viewer allocates decoded pixels.
fn preview_pixels(value: &Value) -> Option<Frame> {
    let mime = value["mimeType"].as_str()?;
    let format = match mime {
        "image/png" => image::ImageFormat::Png,
        "image/jpeg" => image::ImageFormat::Jpeg,
        _ => return None,
    };
    let data = value["data"]
        .as_str()
        .filter(|s| s.len() <= 6 * 1024 * 1024)?;
    let bytes = STANDARD.decode(data).ok()?;
    let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
        .into_dimensions()
        .ok()?;
    if width == 0
        || height == 0
        || width > 8192
        || height > 8192
        || u64::from(width) * u64::from(height) > 32_000_000
        || value["width"].as_u64() != Some(u64::from(width))
        || value["height"].as_u64() != Some(u64::from(height))
    {
        return None;
    }
    Some(Frame {
        data: data.into(),
        mime_type: mime.into(),
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Answers each call with the next recorded runtime reply.
    struct Replies(Mutex<std::collections::VecDeque<Result<ToolOutput, Error>>>);
    #[async_trait]
    impl Extensions for Replies {
        fn servers(&self) -> Value {
            Value::Null
        }
        fn computer_use(&self) -> bool {
            true
        }
        fn read_only(&self, _: &str, _: &str) -> bool {
            false
        }
        async fn tools(&self, _: &str, _: Option<String>, _: ToolContext) -> Result<Value, Error> {
            Ok(Value::Null)
        }
        async fn call(
            &self,
            _: &str,
            _: &str,
            _: Value,
            _: ToolContext,
        ) -> Result<ToolOutput, Error> {
            self.0.lock().unwrap().pop_front().unwrap()
        }
    }
    async fn play(desktop: &Desktops, calls: Vec<(&str, Value, Result<ToolOutput, Error>)>) {
        desktop.set_turn("chat", true);
        let (inputs, replies): (Vec<_>, Vec<_>) = calls
            .into_iter()
            .map(|(tool, input, reply)| ((tool, input), reply))
            .unzip();
        let scope = desktop.wrap(
            "chat".into(),
            Arc::new(Replies(Mutex::new(replies.into_iter().collect()))),
        );
        for (tool, input) in inputs {
            let context = ToolContext {
                agent_id: "chat".into(),
                call_id: tool.into(),
                cancel: Default::default(),
                permission_mode: zuse_harness::PermissionMode::Default,
                read_only: false,
            };
            let _ = scope
                .call(
                    zuse_harness::native_tools::COMPUTER_USE_SERVER,
                    tool,
                    input,
                    context,
                )
                .await;
        }
    }
    fn reply(value: Value) -> Result<ToolOutput, Error> {
        Ok(ToolOutput::Text(
            json!({"content":[{"type":"text","text":value.to_string()}]}).to_string(),
        ))
    }
    fn refusal(message: &str) -> Result<ToolOutput, Error> {
        Err(Error::Tool(message.into()))
    }
    /// The reported chat: a listing, the separate browser closed, an ambiguous name.
    fn failed_discovery() -> Vec<(&'static str, Value, Result<ToolOutput, Error>)> {
        vec![
            (
                "desktop_apps",
                json!({}),
                reply(json!([{"pid":10,"name":"Wander"},{"pid":20,"name":"Zuse"}])),
            ),
            (
                "desktop_browser",
                json!({"operation":"tabs"}),
                refusal("Open the session browser first."),
            ),
            (
                "desktop_windows",
                json!({"app":"Zuse"}),
                refusal("App must match exactly one running application name or PID."),
            ),
        ]
    }
    #[tokio::test]
    async fn failed_discovery_never_selects_a_preview_target() {
        let desktop = Desktops::default();
        play(&desktop, failed_discovery()).await;
        let (state, frame) = desktop.current("chat");
        assert_eq!(
            (state.app, state.window_id, state.title),
            (None, None, None)
        );
        assert_eq!((state.phase.as_str(), state.error), ("idle", None));
        assert!(frame.is_none());
    }
    fn observed(pid: u64, window: u64, title: &str) -> Result<ToolOutput, Error> {
        reply(json!({"id":"s","app":"Wander","pid":pid,"windowId":window,"title":title}))
    }
    /// What `desktop_capture` returns: the observation and a one-pixel PNG.
    fn captured(pid: u64, window: u64) -> Result<ToolOutput, Error> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(1, 1)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        Ok(ToolOutput::Mixed {
            r#type: "mixed".into(),
            parts: vec![
                json!({"type":"text","text":json!({"pid":pid,"windowId":window,"title":"Page"}).to_string()}),
                json!({"type":"file","mediaType":"image/png","data":{"type":"data","data":STANDARD.encode(bytes.into_inner())}}),
            ],
        })
    }
    fn show(app: &str, window: u64) -> Value {
        json!({"app":app,"windowId":window})
    }
    #[tokio::test]
    async fn an_observed_window_becomes_the_target_and_survives_unrelated_failures() {
        let desktop = Desktops::default();
        play(
            &desktop,
            vec![("desktop_capture", show("10", 7), captured(10, 7))],
        )
        .await;
        let mut others = failed_discovery();
        // Failing to read some other app or window says nothing about this one.
        others.push((
            "desktop_observe",
            json!({"app":"Zuse"}),
            refusal("ambiguous"),
        ));
        others.push(("desktop_observe", show("10", 8), refusal("StaleTarget")));
        // Pixels of the separate browser are not pixels of this window.
        others.push((
            "desktop_browser",
            json!({"operation":"capture"}),
            captured(99, 99),
        ));
        play(&desktop, others).await;
        let (state, frame) = desktop.current("chat");
        assert_eq!(state.target(), Some((10, 7)));
        assert_eq!(state.title.as_deref(), Some("Page"));
        assert_eq!((state.phase.as_str(), state.error), ("idle", None));
        assert!(frame.is_some() && state.captured_at.is_some());
        // Failing on the watched window itself is shown, and keeps the last image.
        play(
            &desktop,
            vec![("desktop_click", json!({"app":"10"}), refusal("refused"))],
        )
        .await;
        let (state, frame) = desktop.current("chat");
        assert_eq!(state.phase, "error");
        assert_eq!(state.error.as_deref(), Some("refused"));
        assert!(state.target() == Some((10, 7)) && frame.is_some());
    }
    #[test]
    fn runtime_errors_read_as_sentences() {
        let body = |text: &str| {
            let reply = json!({"content":[{"type":"text","text":text}],"isError":true});
            Error::Tool(format!("External server reported an error: {reply}"))
        };
        let wrapped = json!({"status":"error","error":{"code":"StaleTarget","message":"The window is gone."}});
        assert_eq!(readable(&body(&wrapped.to_string())), "The window is gone.");
        assert_eq!(readable(&body("Plain refusal")), "Plain refusal");
        assert_eq!(readable(&Error::Tool("Off {".into())), "Off {");
    }
    #[tokio::test]
    async fn targets_need_a_process_and_window_and_name_the_real_app() {
        let desktop = Desktops::default();
        for reply in [
            reply(json!({"windowId":7,"title":"No process"})),
            reply(json!({"pid":10,"title":"No window"})),
        ] {
            play(&desktop, vec![("desktop_observe", show("10", 7), reply)]).await;
            assert_eq!(desktop.current("chat").0.target(), None);
        }
        play(
            &desktop,
            vec![("desktop_observe", show("10", 7), observed(10, 7, ""))],
        )
        .await;
        let state = desktop.current("chat").0;
        assert_eq!(state.app.as_deref(), Some("Wander"));
        assert_eq!(state.title, None, "a blank title is no title");
    }
    #[test]
    fn a_slow_observation_still_counts_but_never_overrides_a_newer_one() {
        let desktop = Desktops::default();
        desktop.set_turn("chat", true);
        let begin = |input| desktop.begin("chat", "desktop_observe", &input).unwrap();
        let old = begin(show("10", 7));
        let new = begin(show("20", 8));
        let finish = |call, reply| {
            desktop.finish("chat", call, "desktop_observe", Some("x"), Some(&reply));
            desktop.current("chat").0
        };
        let state = finish(old, observed(10, 7, "Old"));
        assert_eq!(state.target(), Some((10, 7)));
        assert_eq!(state.phase, "observing", "the newer call is still running");
        assert_eq!(finish(new, observed(20, 8, "New")).target(), Some((20, 8)));
        assert_eq!(finish(old, observed(10, 7, "Old")).target(), Some((20, 8)));
    }
    #[tokio::test]
    async fn settings_changes_drop_every_chats_target_and_outrun_unwinding_calls() {
        let desktop = Desktops::default();
        play(
            &desktop,
            vec![("desktop_capture", show("10", 7), captured(10, 7))],
        )
        .await;
        let call = desktop
            .begin("chat", "desktop_capture", &show("10", 7))
            .unwrap();
        let mut watch = desktop.watch("chat");
        desktop.clear();
        assert!(watch.has_changed().unwrap());
        assert_eq!(watch.borrow_and_update().target(), None);
        for result in [None, Some(&captured(10, 7))] {
            desktop.finish("chat", call, "desktop_capture", Some("10"), result);
            let (state, frame) = desktop.current("chat");
            assert!(state.target().is_none() && state.app.is_none() && frame.is_none());
            assert_eq!(state.phase, "idle");
        }
    }
    #[tokio::test]
    async fn calls_outliving_their_turn_never_bring_the_preview_back() {
        let desktop = Desktops::default();
        let capture = || vec![("desktop_capture", show("10", 7), captured(10, 7))];
        play(&desktop, capture()).await;
        let begin = || desktop.begin("chat", "desktop_capture", &show("10", 7));
        let late = begin().unwrap();
        // However many terminal events arrive, and into whichever later turn.
        for active in [false, false, true] {
            desktop.set_turn("chat", active);
            for result in [None, Some(&captured(10, 7)), Some(&refusal("gone"))] {
                desktop.finish("chat", late, "desktop_capture", Some("10"), result);
                let (state, frame) = desktop.current("chat");
                assert!(state.target().is_none() && state.app.is_none() && frame.is_none());
                assert_eq!((state.phase.as_str(), state.error), ("idle", None));
            }
            assert_eq!(begin().is_some(), active, "a call made too late");
        }
        play(&desktop, capture()).await;
        let (state, frame) = desktop.current("chat");
        assert!(state.target() == Some((10, 7)) && frame.is_some());
        assert!(state.turn > late.turn, "viewers can tell the turns apart");
        // Steers keep the turn, and so the preview.
        desktop.set_turn("chat", true);
        assert_eq!(desktop.current("chat").0.turn, state.turn);
        assert!(desktop.current("chat").0.target().is_some());
    }
    #[test]
    fn preview_accepts_jpeg_and_png_and_rejects_forged_dimensions() {
        for (mime, format) in [
            ("image/jpeg", image::ImageFormat::Jpeg),
            ("image/png", image::ImageFormat::Png),
        ] {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(2, 3)
                .write_to(&mut bytes, format)
                .unwrap();
            let mut frame = json!({"mimeType":mime,"data":STANDARD.encode(bytes.into_inner()),"width":2,"height":3});
            let decoded = preview_pixels(&frame).unwrap();
            assert_eq!((decoded.width, decoded.height), (2, 3));
            frame["width"] = json!(8192);
            assert!(preview_pixels(&frame).is_none());
            frame["mimeType"] = json!("image/svg+xml");
            assert!(preview_pixels(&frame).is_none());
        }
    }
    #[test]
    fn observation_requires_supported_bounded_pixels() {
        let invalid = ToolOutput::Mixed {
            r#type: "mixed".into(),
            parts: vec![
                json!({"type":"file","mediaType":"image/png","data":{"type":"data","data":"AQID"}}),
            ],
        };
        assert!(observation(&invalid).1.is_none());
        let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        header.extend(u32::MAX.to_be_bytes());
        header.extend(u32::MAX.to_be_bytes());
        let oversized = ToolOutput::Mixed {
            r#type: "mixed".into(),
            parts: vec![
                json!({"type":"file","mediaType":"image/png","data":{"type":"data","data":STANDARD.encode(header)}}),
            ],
        };
        assert!(observation(&oversized).1.is_none());
    }
    #[tokio::test]
    async fn switching_windows_drops_the_previous_image_even_without_a_requested_id() {
        let desktop = Desktops::default();
        play(
            &desktop,
            vec![
                ("desktop_capture", show("10", 7), captured(10, 7)),
                (
                    "desktop_observe",
                    json!({"app":"10"}),
                    observed(10, 8, "New"),
                ),
            ],
        )
        .await;
        let (state, frame) = desktop.current("chat");
        assert_eq!(state.target(), Some((10, 8)));
        assert!(state.captured_at.is_none() && frame.is_none());
    }
    #[tokio::test]
    async fn only_interrupted_input_needs_review() {
        let desktop = Desktops::default();
        play(
            &desktop,
            vec![(
                "desktop_observe",
                show("Wander", 7),
                observed(10, 7, "Page"),
            )],
        )
        .await;
        for (tool, phase) in [("desktop_observe", "idle"), ("desktop_click", "uncertain")] {
            let call = desktop
                .begin("chat", tool, &json!({"app":"wander"}))
                .unwrap();
            desktop.finish("chat", call, tool, Some("wander"), None);
            assert_eq!(desktop.current("chat").0.phase, phase);
        }
    }
}
