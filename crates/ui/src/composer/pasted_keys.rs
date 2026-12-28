//! Keys pasted into the message box. Each becomes a chip that says what it is,
//! and its value never enters the text: drafts, undo steps and copies on other
//! devices hold the chip alone. Sending first stores the values in private
//! files on the computer that runs the chat.
use super::*;
use crate::localization::message as tr;
use crate::state::EngineHandle;
use zeroize::Zeroizing;
use zuse_i18n::messages as msg;
use zuse_protocol::{
    capabilities::PASTED_KEYS_V1,
    pasted_keys::{KeyPlace, StorePastedKey, StoredPastedKey, pasted_key_link, pasted_key_links},
};
use zuse_sensitive::{Part, split};

pub(super) const CARD_HEIGHT: f32 = 34.0;

/// Pasted keys that aren't sent yet, by the id in their chip. Only in memory:
/// after a restart, a draft's chip says that its key has to be pasted again.
#[derive(Default)]
struct Waiting(HashMap<String, WaitingKey>);

impl gpui::Global for Waiting {}

#[derive(Clone)]
struct WaitingKey {
    value: Zeroizing<String>,
    /// What the chip stands for in the paste, such as `NAME=value`.
    text: Zeroizing<String>,
}

fn waiting(id: &str, cx: &App) -> Option<WaitingKey> {
    cx.try_global::<Waiting>()?.0.get(id).cloned()
}

/// `paste` with a chip in place of each key, or `None` when it has no key.
pub(super) fn with_chips(paste: &str, cx: &mut App) -> Option<String> {
    let mut out = String::new();
    let mut found = false;
    let mut at = 0;
    // Chips copied from a draft stay the chips they are.
    let chips = pasted_key_links(paste);
    let ends = chips.iter().map(|chip| chip.range.clone());
    for chip in ends.chain([paste.len()..paste.len()]) {
        for part in split(&paste[at..chip.start]) {
            match part {
                Part::Text(text) => out.push_str(text),
                Part::Key(key) => {
                    found = true;
                    let id = uuid::Uuid::new_v4().to_string();
                    out.push_str(&pasted_key_link(&key.name, &KeyPlace::Client(id.clone())));
                    let key = WaitingKey {
                        value: Zeroizing::new(key.value.to_owned()),
                        text: Zeroizing::new(key.text.to_owned()),
                    };
                    cx.default_global::<Waiting>().0.insert(id, key);
                }
            }
        }
        out.push_str(&paste[chip.clone()]);
        at = chip.end;
    }
    found.then_some(out)
}

/// What a key's chip shows when the pointer rests on it.
pub(super) struct KeyCard {
    says: String,
    /// The chip can still become the text it was pasted as.
    paste_as_text: Option<(gpui::WeakEntity<ComposerInput>, Range<usize>)>,
}

impl KeyCard {
    /// The card for the chip at `range` of the input's text, if it is a key's.
    pub(super) fn of(
        input: &ComposerInput,
        range: &Range<usize>,
        cx: &mut Context<ComposerInput>,
    ) -> Option<Self> {
        let chip = pasted_key_links(input.text())
            .into_iter()
            .find(|chip| &chip.range == range)?;
        Some(match chip.place {
            KeyPlace::File(_) => Self {
                says: tr(cx, msg::pasted_keys::chip_sent),
                paste_as_text: None,
            },
            KeyPlace::Client(id) if waiting(&id, cx).is_none() => Self {
                says: tr(cx, msg::pasted_keys::chip_gone),
                paste_as_text: None,
            },
            KeyPlace::Client(_) => Self {
                says: tr(cx, msg::pasted_keys::chip_waiting),
                paste_as_text: Some((cx.weak_entity(), chip.range)),
            },
        })
    }

    pub(super) fn render(&self, theme: &Theme, cx: &App) -> gpui::Div {
        let button = self.paste_as_text.clone().map(|(input, range)| {
            div()
                .id("paste-key-as-text")
                .role(gpui::Role::Button)
                .flex_none()
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .text_color(theme.text)
                .bg(theme.text.opacity(0.08))
                .hover(|style| style.bg(theme.text.opacity(0.14)))
                .on_click(move |_, _, cx| {
                    let range = range.clone();
                    input
                        .update(cx, |input, cx| input.paste_key_as_text(range, cx))
                        .ok();
                })
                .child(tr(cx, msg::pasted_keys::paste_as_text))
        });
        crate::popover::popover_card(theme)
            .h(px(CARD_HEIGHT))
            .flex()
            .items_center()
            .gap(px(10.0))
            .p_0()
            .pl(px(10.0))
            .pr(px(if button.is_some() { 5.0 } else { 10.0 }))
            .font_family(theme.font_sans.clone())
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .child(self.says.clone())
            .children(button)
    }
}

impl ComposerInput {
    /// Puts back what the chip at `range` was pasted as: it was no key, or
    /// belongs in the message after all.
    pub(super) fn paste_key_as_text(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let chips = pasted_key_links(self.text());
        let chip = chips.into_iter().find(|chip| chip.range == range);
        if let Some(KeyPlace::Client(id)) = chip.map(|chip| chip.place)
            && let Some(key) = waiting(&id, cx)
        {
            self.replace_completion_text(range, &key.text, 0, cx);
        }
    }
}

impl Composer {
    /// Stores the keys whose chips are in the draft `text`, then calls `then`
    /// with the text that names their files. `None` when there are none and the
    /// caller goes on by itself; `Some(false)` when they can't be stored, which
    /// the composer then says.
    pub(crate) fn store_pasted_keys(
        &mut self,
        text: &str,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, String, &mut Context<Self>) + 'static,
    ) -> Option<bool> {
        let mut keys = Vec::new();
        for chip in pasted_key_links(text) {
            let KeyPlace::Client(id) = chip.place else {
                continue;
            };
            let Some(key) = waiting(&id, cx) else {
                let why = tr(cx, |l| msg::pasted_keys::gone(l, chip.name.as_str()));
                self.refuse(Refusal::PastedKey(why), cx);
                return Some(false);
            };
            keys.push((id, key.value));
        }
        if keys.is_empty() {
            return None;
        }
        if self.storing_keys.is_some() {
            return Some(true);
        }
        let (engine, device) = match self.pasted_key_host(cx) {
            Ok(host) => host,
            Err(why) => {
                self.refuse(Refusal::PastedKey(why), cx);
                return Some(false);
            }
        };
        let (text, draft) = (text.to_owned(), self.current_key.clone());
        self.storing_keys = Some(cx.spawn(async move |this, cx| {
            let stored = store_all(&engine, &device, keys).await;
            this.update(cx, |this, cx| {
                this.storing_keys = None;
                let unchanged = this.current_key == draft && this.input.read(cx).text() == text;
                match stored {
                    // Someone who went on writing sends again themselves.
                    Ok(_) if !unchanged => {}
                    Ok(stored) => {
                        let text = with_files(&text, &stored);
                        this.input
                            .update(cx, |input, cx| input.set_text(text.clone(), cx));
                        for id in stored.keys() {
                            cx.default_global::<Waiting>().0.remove(id);
                        }
                        then(this, text, cx);
                    }
                    Err(reason) => {
                        let why = tr(cx, |l| msg::pasted_keys::failed(l, reason.as_str()));
                        this.refuse(Refusal::PastedKey(why), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        Some(true)
    }

    /// The computer that runs the chat, or why it can't take a key now. A key
    /// is never left on another one.
    fn pasted_key_host(&self, cx: &App) -> Result<(EngineHandle, String), String> {
        let state = self.state.read(cx);
        let starts_in_cloud = state.selected_chat.is_none() && state.cloud_project.is_some();
        let host = state.engine().cloned().and_then(|engine| {
            let device = if self.native_cloud_task() {
                self.cloud_runs_on(&engine)
                    .then(|| engine.engine_info().device_id.clone())
            } else if self.cached_cloud() || starts_in_cloud {
                None
            } else if state.selected_chat.is_some() {
                state.selected_chat_row().map(|chat| chat.device_id.clone())
            } else {
                state.effective_device_id()
            };
            Some((engine, device?))
        });
        let (engine, device) = host.ok_or_else(|| tr(cx, msg::pasted_keys::needs_computer))?;
        if !state.device_supports(&device, PASTED_KEYS_V1) {
            return Err(tr(cx, msg::pasted_keys::needs_update));
        }
        Ok((engine, device))
    }
}

/// Stores each key on `device`; the reply has the file for each id.
async fn store_all(
    engine: &EngineHandle,
    device: &str,
    keys: Vec<(String, Zeroizing<String>)>,
) -> Result<HashMap<String, String>, String> {
    let mut files = HashMap::new();
    for (id, value) in keys {
        let mut params = serde_json::json!(StorePastedKey {
            value: value.to_string(),
        });
        params["targetDeviceId"] = device.into();
        let stored: StoredPastedKey = engine
            .client()
            .call_as(methods::STORE_PASTED_KEY, params)
            .await
            .map_err(|error| error.to_string())?;
        files.insert(id, stored.path);
    }
    Ok(files)
}

/// `text` with the file of each stored key in its chip.
fn with_files(text: &str, files: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut at = 0;
    for chip in pasted_key_links(text) {
        let KeyPlace::Client(id) = &chip.place else {
            continue;
        };
        let Some(path) = files.get(id) else {
            continue;
        };
        out.push_str(&text[at..chip.range.start]);
        out.push_str(&pasted_key_link(&chip.name, &KeyPlace::File(path.clone())));
        at = chip.range.end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use std::sync::{Arc, Mutex};
    use zuse_rpc::{RpcError, RpcReply, RpcService};

    /// Looks like a key and is none. Whole, it would read as a leaked one.
    fn value() -> String {
        ["sk-ant-", "api03-MadeUpValue0123456789abcdefghijk"].concat()
    }

    fn input(cx: &mut TestAppContext) -> (Entity<ComposerInput>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(crate::theme::Theme::dark());
        });
        cx.add_window_view(|_, cx| {
            let mut input = ComposerInput::new("Message", cx);
            input.mentions_enabled = true;
            input.keys_as_chips = true;
            input
        })
    }

    fn paste(input: &Entity<ComposerInput>, text: &str, cx: &mut VisualTestContext) -> String {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        input.update_in(cx, |input, window, cx| input.paste(&Paste, window, cx));
        input.read_with(cx, |input, _| input.text().to_owned())
    }

    #[gpui::test]
    fn a_pasted_key_is_a_chip_that_can_become_text_again(cx: &mut TestAppContext) {
        let (input, cx) = input(cx);
        let pasted = format!("run with ANTHROPIC_API_KEY={} please", value());
        let text = paste(&input, &pasted, cx);
        assert!(text.starts_with("run with [ANTHROPIC_API_KEY](zuse-secret:"));
        assert!(text.ends_with(") please"));
        assert!(!text.contains(&value()));

        input.update_in(cx, |input, window, cx| {
            input.undo(&Undo, window, cx);
            assert_eq!(input.text(), "");
            input.redo(&Redo, window, cx);
            assert_eq!(input.text(), text, "redo brings back the chip alone");
            let chip = pasted_key_links(&text).remove(0).range;
            input.paste_key_as_text(chip, cx);
            assert_eq!(input.text(), pasted);
        });
    }

    #[gpui::test]
    fn a_paste_as_text_and_ordinary_text_stay_as_they_are(cx: &mut TestAppContext) {
        let (input, cx) = input(cx);
        assert_eq!(paste(&input, "just words", cx), "just words");
        input.update_in(cx, |input, window, cx| {
            input.set_text("", cx);
            cx.write_to_clipboard(ClipboardItem::new_string(value()));
            input.paste_as_text(&PasteAsText, window, cx);
            assert_eq!(input.text(), value());
        });
    }

    #[gpui::test]
    fn copying_a_chip_copies_its_name(cx: &mut TestAppContext) {
        let (input, cx) = input(cx);
        paste(&input, &value(), cx);
        input.update_in(cx, |input, window, cx| {
            input.select_all(&SelectAll, window, cx);
            input.copy(&Copy, window, cx);
        });
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("ANTHROPIC_API_KEY"));
    }

    /// The computer that runs the chat.
    #[derive(Default)]
    struct Host(Mutex<Vec<serde_json::Value>>);

    #[async_trait::async_trait]
    impl RpcService for Host {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            if method != methods::STORE_PASTED_KEY {
                return Err(RpcError::Failed("not in this test".into()));
            }
            self.0.lock().unwrap().push(params);
            RpcReply::value(&StoredPastedKey {
                path: "/home/dev/.zuse/pasted-keys/0f9d3c1e5b7a48269c0d1e2f3a4b5c6d".into(),
            })
        }
    }

    fn composer(
        host: &Arc<Host>,
        capabilities: &[&str],
        cx: &mut TestAppContext,
    ) -> Entity<Composer> {
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, _| {
            state.devices = serde_json::from_value(serde_json::json!([
                { "id": "studio", "name": "Studio", "platform": "linux", "capabilities": capabilities },
            ]))
            .unwrap();
            state.chats = serde_json::from_value(serde_json::json!([{
                "id": "chat", "deviceId": "studio", "cwd": "/tmp", "archived": false,
                "createdAt": "2026-10-29T00:00:00Z",
                "config": { "harness": "codex", "sandbox": "workspace-write" },
            }]))
            .unwrap();
            state.selected_chat = Some("chat".into());
            state.set_test_engine(EngineHandle::from_test_client(zuse_rpc::memory_client(
                host.clone(),
            )));
        });
        cx.new(|cx| Composer::new(state, cx))
    }

    /// Puts a pasted key in the draft and stores it. Returns what comes after.
    fn store(
        composer: &Entity<Composer>,
        runtime: &tokio::runtime::Runtime,
        cx: &mut TestAppContext,
    ) -> Option<String> {
        let sent = Arc::new(Mutex::new(None));
        composer.update(cx, |composer, cx| {
            let text = with_chips(&format!("use {}", value()), cx).unwrap();
            composer
                .input
                .update(cx, |input, cx| input.set_text(text.clone(), cx));
            let then = sent.clone();
            composer.store_pasted_keys(&text, cx, move |_, text, _| {
                *then.lock().unwrap() = Some(text);
            });
        });
        for _ in 0..50 {
            cx.run_until_parked();
            runtime.block_on(tokio::task::yield_now());
        }
        let sent = sent.lock().unwrap().take();
        sent
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[gpui::test]
    fn sending_stores_the_key_on_the_computer_that_runs_the_chat(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let host = Arc::new(Host::default());
        let composer = composer(&host, &[PASTED_KEYS_V1], cx);
        let sent = store(&composer, &runtime, cx).expect("the message goes on");
        let chip = "[ANTHROPIC_API_KEY](zuse-secret:/home/dev/.zuse/pasted-keys/0f9d3c1e5b7a48269c0d1e2f3a4b5c6d)";
        assert_eq!(sent, format!("use {chip}"));
        let stored = host.0.lock().unwrap().clone();
        assert_eq!(
            stored,
            [serde_json::json!({ "value": value(), "targetDeviceId": "studio" })]
        );
        composer.update(cx, |composer, cx| {
            assert_eq!(composer.failure, None);
            // The file is there: nothing is left to store.
            let more = composer.store_pasted_keys(&sent, cx, |_, _, _| unreachable!());
            assert_eq!(more, None);
        });
    }

    #[gpui::test]
    fn an_older_computer_is_never_sent_the_key(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let host = Arc::new(Host::default());
        let composer = composer(&host, &[], cx);
        assert_eq!(store(&composer, &runtime, cx), None);
        assert!(host.0.lock().unwrap().is_empty());
        composer.update(cx, |composer, cx| {
            let failure = composer.failure.clone().unwrap_or_default();
            assert!(failure.contains("Update Zuse"), "{failure}");
            assert!(composer.input.read(cx).text().contains("zuse-secret:"));
        });
    }

    #[gpui::test]
    fn a_key_lost_in_a_restart_is_asked_for_again(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _guard = runtime.enter();
        let host = Arc::new(Host::default());
        let composer = composer(&host, &[PASTED_KEYS_V1], cx);
        composer.update(cx, |composer, cx| {
            let chip = pasted_key_link("NPM_TOKEN", &KeyPlace::Client("a1".into()));
            let storing = composer.store_pasted_keys(&chip, cx, |_, _, _| unreachable!());
            assert_eq!(storing, Some(false));
            let failure = composer.failure.clone().unwrap_or_default();
            assert!(failure.contains("NPM_TOKEN"), "{failure}");
        });
    }
}
