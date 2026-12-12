//! Bounded, in-memory views of the desktop state an agent actually observed.
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::watch;
use zuse_harness::{Error, ToolContext, ToolOutput, native_tools::Extensions};
use zuse_protocol::{desktop::State, simulators::Frame};

struct Entry {
    state: watch::Sender<State>,
    frame: Option<Arc<Frame>>,
}
#[derive(Clone, Default)]
pub(crate) struct Desktops(
    Arc<Mutex<HashMap<String, Entry>>>,
    Arc<AtomicU64>,
    Arc<Mutex<HashMap<String, ChatAccess>>>,
    Arc<std::sync::OnceLock<PathBuf>>,
);
#[derive(Clone, Default)]
struct ChatAccess {
    mode: zuse_protocol::desktop::AccessMode,
    run: Option<String>,
    pending: bool,
    cancel: tokio_util::sync::CancellationToken,
}
impl Desktops {
    pub(crate) fn access(&self, chat: &str) -> zuse_protocol::desktop::Access {
        let access = self.2.lock().unwrap_or_else(|e| e.into_inner());
        let entry = access.get(chat);
        zuse_protocol::desktop::Access {
            mode: entry.map(|e| e.mode).unwrap_or_default(),
            active: entry.is_some_and(|e| {
                e.mode == zuse_protocol::desktop::AccessMode::Chat || e.run.is_some()
            }),
        }
    }
    pub(crate) fn load(profile: &Path) -> Self {
        let desktop = Self::default();
        let path = profile.join("harness/desktop-access.json");
        let _ = desktop.3.set(path.clone());
        let mut options = std::fs::OpenOptions::new();
        use std::os::unix::fs::OpenOptionsExt;
        options.read(true).custom_flags(libc::O_NOFOLLOW);
        if let Ok(file) = options.open(&path) {
            let mut bytes = Vec::new();
            if file.take(128 * 1024 + 1).read_to_end(&mut bytes).is_ok()
                && bytes.len() <= 128 * 1024
            {
                if let Ok(chats) = serde_json::from_slice::<Vec<String>>(&bytes) {
                    let mut access = desktop.2.lock().unwrap_or_else(|e| e.into_inner());
                    for chat in chats.into_iter().take(4096) {
                        access.insert(
                            chat,
                            ChatAccess {
                                mode: zuse_protocol::desktop::AccessMode::Chat,
                                ..Default::default()
                            },
                        );
                    }
                }
            }
        }
        desktop
    }
    fn save_access(&self, access: &HashMap<String, ChatAccess>) -> std::io::Result<()> {
        let Some(path) = self.3.get() else {
            return Ok(());
        };
        let directory = path.parent().unwrap();
        std::fs::create_dir_all(directory)?;
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(std::io::Error::other(
                "Computer access file must not be a symlink",
            ));
        }
        let mut chats: Vec<_> = access
            .iter()
            .filter(|(_, entry)| entry.mode == zuse_protocol::desktop::AccessMode::Chat)
            .map(|(chat, _)| chat)
            .collect();
        chats.sort();
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(&serde_json::to_vec(&chats)?)?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|e| e.error)?;
        Ok(())
    }
    pub(crate) fn set_access(
        &self,
        chat: &str,
        mode: zuse_protocol::desktop::AccessMode,
    ) -> std::io::Result<()> {
        let mut access = self.2.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = access.clone();
        next.insert(
            chat.into(),
            ChatAccess {
                mode,
                run: None,
                pending: mode == zuse_protocol::desktop::AccessMode::Once,
                cancel: tokio_util::sync::CancellationToken::new(),
            },
        );
        self.save_access(&next)?;
        if let Some(previous) = access.get(chat) {
            previous.cancel.cancel();
        }
        *access = next;
        Ok(())
    }
    pub(crate) fn begin_turn(&self, chat: &str, run: &str) {
        if let Some(entry) = self
            .2
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(chat)
        {
            if entry.mode == zuse_protocol::desktop::AccessMode::Once {
                if entry.pending {
                    entry.run = Some(run.into());
                    entry.pending = false;
                } else {
                    entry.cancel.cancel();
                    *entry = ChatAccess::default();
                }
            }
        }
    }
    pub(crate) fn end_turn(&self, chat: &str, run: &str) {
        if let Some(entry) = self
            .2
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(chat)
        {
            if entry.run.as_deref() == Some(run) {
                entry.cancel.cancel();
                *entry = ChatAccess::default();
            }
        }
    }
    pub(crate) fn clear_access(&self) -> std::io::Result<()> {
        let mut access = self.2.lock().unwrap_or_else(|e| e.into_inner());
        for entry in access.values() {
            entry.cancel.cancel();
        }
        access.clear();
        self.save_access(&access)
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
    fn begin(&self, chat: &str, tool: &str, input: &Value) -> u64 {
        self.with(chat, |entry| {
            let mut state = entry.state.borrow().clone();
            state.revision = self.1.fetch_add(1, Ordering::Relaxed) + 1;
            state.phase = if matches!(
                tool,
                "desktop_status"
                    | "desktop_apps"
                    | "desktop_windows"
                    | "desktop_observe"
                    | "desktop_capture"
                    | "desktop_wait"
            ) {
                "observing"
            } else {
                "acting"
            }
            .into();
            state.tool = Some(tool.into());
            state.updated_at = Some(chrono::Utc::now().to_rfc3339());
            state.error = None;
            if let Some(app) = input["app"].as_str() {
                let different = state.app.as_deref() != Some(app)
                    || input["windowId"]
                        .as_u64()
                        .is_some_and(|w| Some(w) != state.window_id);
                if different {
                    state.app = Some(app.into());
                    state.window_id = input["windowId"].as_u64();
                    state.title = None;
                    state.captured_at = None;
                    entry.frame = None;
                }
            }
            let revision = state.revision;
            entry.state.send_replace(state);
            revision
        })
    }
    fn finish(
        &self,
        chat: &str,
        revision: u64,
        tool: &str,
        result: Option<&Result<ToolOutput, Error>>,
    ) {
        self.with(chat, |entry| {
            let mut state = entry.state.borrow().clone();
            if state.revision != revision {
                return;
            }
            state.updated_at = Some(chrono::Utc::now().to_rfc3339());
            match result {
                Some(Ok(output)) => {
                    state.phase = if tool == "desktop_pause" {
                        "paused"
                    } else {
                        "idle"
                    }
                    .into();
                    let (snapshot, frame) = observation(output);
                    if let Some(snapshot) = snapshot {
                        if let Some(window) = snapshot["windowId"].as_u64() {
                            if state.window_id != Some(window) {
                                entry.frame = None;
                                state.captured_at = None;
                                state.title = None;
                            }
                            state.window_id = Some(window);
                        }
                        if let Some(title) = snapshot["title"].as_str() {
                            state.title = Some(title.into());
                        }
                    }
                    if let Some(frame) = frame {
                        entry.frame = Some(Arc::new(frame));
                        state.captured_at = state.updated_at.clone();
                    }
                }
                Some(Err(error)) => {
                    state.phase = if matches!(error, Error::Paused(_)) {
                        "uncertain"
                    } else {
                        "error"
                    }
                    .into();
                    state.error = Some(error.to_string().chars().take(2000).collect());
                }
                None => {
                    state.phase = "uncertain".into();
                    state.error = Some(
                        "Desktop call interrupted. Inspect the target before retrying input."
                            .into(),
                    );
                }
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
        self.desktop.access(&self.chat).active && self.inner.computer_use()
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
        if server == zuse_harness::native_tools::COMPUTER_USE_SERVER
            && !self.desktop.access(&self.chat).active
        {
            return Err(Error::Tool("Computer access is off for this chat. Enable it in the composer before sending a new task.".into()));
        }
        if server != zuse_harness::native_tools::COMPUTER_USE_SERVER {
            return self.inner.call(server, tool, arguments, context).await;
        }
        if !self.desktop.access(&self.chat).active {
            return Err(Error::Tool("Computer access is off for this chat. Enable it in the composer before sending a new task.".into()));
        }
        struct Pending<'a> {
            owner: &'a Observed,
            tool: &'a str,
            revision: u64,
            done: bool,
        }
        impl Drop for Pending<'_> {
            fn drop(&mut self) {
                if !self.done {
                    self.owner
                        .desktop
                        .finish(&self.owner.chat, self.revision, self.tool, None);
                }
            }
        }
        let mut pending = Pending {
            owner: self,
            tool,
            revision: self.desktop.begin(&self.chat, tool, &arguments),
            done: false,
        };
        let access_cancel = self
            .desktop
            .2
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&self.chat)
            .filter(|entry| {
                entry.mode == zuse_protocol::desktop::AccessMode::Chat || entry.run.is_some()
            })
            .map(|entry| entry.cancel.clone())
            .ok_or_else(|| Error::Tool("Computer access is off for this chat".into()))?;
        let result = tokio::select! { biased;
            _ = access_cancel.cancelled() => Err(Error::Paused("Computer access was turned off during a desktop call. Inspect the target before retrying input.".into())),
            result = self.inner.call(server, tool, arguments, context) => result,
        };
        self.desktop
            .finish(&self.chat, pending.revision, tool, Some(&result));
        pending.done = true;
        result
    }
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
    #[tokio::test]
    async fn turning_access_off_interrupts_an_inflight_generic_opcode_call() {
        struct PendingCall(Arc<tokio::sync::Notify>);
        #[async_trait]
        impl Extensions for PendingCall {
            fn servers(&self) -> Value {
                json!({})
            }
            fn computer_use(&self) -> bool {
                true
            }
            fn read_only(&self, _: &str, _: &str) -> bool {
                false
            }
            async fn tools(
                &self,
                _: &str,
                _: Option<String>,
                _: ToolContext,
            ) -> Result<Value, Error> {
                Ok(json!({}))
            }
            async fn call(
                &self,
                _: &str,
                _: &str,
                _: Value,
                _: ToolContext,
            ) -> Result<ToolOutput, Error> {
                self.0.notify_one();
                std::future::pending().await
            }
        }
        let desktop = Desktops::default();
        desktop
            .set_access("a", zuse_protocol::desktop::AccessMode::Chat)
            .unwrap();
        let entered = Arc::new(tokio::sync::Notify::new());
        let scope = desktop.wrap("a".into(), Arc::new(PendingCall(entered.clone())));
        let task = tokio::spawn(async move {
            scope
                .call(
                    zuse_harness::native_tools::COMPUTER_USE_SERVER,
                    "execute",
                    json!({}),
                    ToolContext {
                        agent_id: "test".into(),
                        call_id: "test".into(),
                        cancel: tokio_util::sync::CancellationToken::new(),
                        permission_mode: zuse_harness::PermissionMode::Default,
                        read_only: false,
                    },
                )
                .await
        });
        entered.notified().await;
        desktop
            .set_access("a", zuse_protocol::desktop::AccessMode::Off)
            .unwrap();
        let result = tokio::time::timeout(std::time::Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(result, Err(Error::Paused(_))));
    }
    #[test]
    fn access_is_explicit_and_once_is_bound_to_one_turn() {
        use zuse_protocol::desktop::AccessMode;
        let desktop = Desktops::default();
        assert!(!desktop.access("a").active);
        desktop.set_access("a", AccessMode::Once).unwrap();
        assert!(!desktop.access("a").active);
        desktop.begin_turn("a", "first");
        assert!(desktop.access("a").active);
        assert!(!desktop.access("b").active);
        desktop.end_turn("a", "stale");
        assert!(desktop.access("a").active);
        desktop.end_turn("a", "first");
        assert_eq!(desktop.access("a").mode, AccessMode::Off);
        desktop.begin_turn("a", "second");
        assert!(!desktop.access("a").active);
        desktop.set_access("a", AccessMode::Chat).unwrap();
        desktop.begin_turn("a", "third");
        desktop.end_turn("a", "third");
        assert!(desktop.access("a").active);
        desktop.set_access("a", AccessMode::Off).unwrap();
        assert!(!desktop.access("a").active);
    }
    #[test]
    fn only_keep_enabled_survives_restart_and_disable_clears_it() {
        use zuse_protocol::desktop::AccessMode;
        let root = tempfile::tempdir().unwrap();
        let desktop = Desktops::load(root.path());
        desktop.set_access("keep", AccessMode::Chat).unwrap();
        desktop.set_access("once", AccessMode::Once).unwrap();
        let reopened = Desktops::load(root.path());
        assert!(reopened.access("keep").active);
        assert!(!reopened.access("once").active);
        reopened.clear_access().unwrap();
        assert!(!Desktops::load(root.path()).access("keep").active);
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
    fn target_changes_discard_old_frames_and_stale_calls_cannot_relabel_the_target() {
        let desktop = Desktops::default();
        let old = desktop.begin(
            "chat",
            "desktop_capture",
            &json!({"app":"Editor","windowId":1}),
        );
        let new = desktop.begin(
            "chat",
            "desktop_observe",
            &json!({"app":"Firefox","windowId":2}),
        );
        desktop.finish("chat", old, "desktop_capture", None);
        assert_eq!(desktop.current("chat").0.phase, "observing");
        let output=ToolOutput::Text(json!({"content":[{"type":"text","text":json!({"windowId":2,"title":"Firefox"}).to_string()}]}).to_string());
        desktop.finish("chat", new, "desktop_observe", Some(&Ok(output)));
        let (state, frame) = desktop.current("chat");
        assert_eq!(state.app.as_deref(), Some("Firefox"));
        assert_eq!(state.title.as_deref(), Some("Firefox"));
        assert_eq!(state.phase, "idle");
        assert!(frame.is_none());
        let revision = desktop.begin("chat", "desktop_input", &json!({"app":"Firefox"}));
        desktop.finish("chat", revision, "desktop_input", None);
        assert_eq!(desktop.current("chat").0.phase, "uncertain");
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
    #[test]
    fn switching_windows_without_requesting_an_id_drops_the_previous_window_image() {
        let desktop = Desktops::default();
        desktop.begin(
            "chat",
            "desktop_capture",
            &json!({"app":"Editor","windowId":1}),
        );
        desktop.with("chat", |entry| {
            entry.frame = Some(Arc::new(Frame {
                data: "previous pixels".into(),
                mime_type: "image/png".into(),
                width: 1,
                height: 1,
            }));
            let mut state = entry.state.borrow().clone();
            state.captured_at = Some("earlier".into());
            entry.state.send_replace(state);
        });
        let revision = desktop.begin("chat", "desktop_observe", &json!({"app":"Editor"}));
        let output=ToolOutput::Text(json!({"content":[{"type":"text","text":json!({"windowId":2,"title":"New document"}).to_string()}]}).to_string());
        desktop.finish("chat", revision, "desktop_observe", Some(&Ok(output)));
        let (state, frame) = desktop.current("chat");
        assert_eq!(state.window_id, Some(2));
        assert!(state.captured_at.is_none());
        assert!(frame.is_none());
    }
}
