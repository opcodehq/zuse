//! One owner for native configuration watches, coalesced writes and uncertainty.
//!
//! A pick is never refused because the chat's computer is asleep, waking,
//! reconnecting or not yet confirmed. It becomes the chat's desired
//! configuration at once (shown in the picker and carried by the next send)
//! and waits in [`Pending`] until the computer's saved choices are confirmed;
//! then it is written like any other pick. Only a write that was sent and
//! whose outcome is unknown is never replayed.
use crate::state::AppState;
use gpui::{Context, Task};
use std::{collections::HashMap, time::Duration};
use zuse_protocol::{Chat, ChatConfig, ChatConfigPatch};
use zuse_rpc::{ChatConfigTarget, RpcClient, RpcError, methods};

/// The user's choices for one chat that the host has not saved yet. While a
/// write is on its way (`tasks` holds its key) newer picks wait in `queued`;
/// with no write on its way the whole of `queued` waits for the host's
/// saved choices to be confirmed, then goes as one write.
struct Pending {
    id: uuid::Uuid,
    target: ChatConfigTarget,
    queued: ChatConfigPatch,
    fallback: ChatConfig,
    projection: ChatConfig,
}

#[derive(Default)]
pub(crate) struct ChatConfiguration {
    target: Option<ChatConfigTarget>,
    confirmed: Option<Option<ChatConfig>>,
    clear_notice_on_confirm: bool,
    generation: uuid::Uuid,
    watch: Option<Task<()>>,
    pending: HashMap<String, Pending>,
    tasks: HashMap<String, Task<()>>,
    uncertain: HashMap<String, String>,
    notice: Option<(String, String)>,
    // A failed read is not a failed Send or an uncertain configuration write.
    // A later authoritative snapshot can clear it without replaying a mutation.
    watch_notice: Option<(String, String)>,
}

fn configuration_watch_notice(error: Option<&RpcError>) -> Option<String> {
    match error {
        // The stable client reopens reads when its transport returns. Keep
        // choices gated meanwhile; the conversation owns reconnect progress.
        None | Some(RpcError::Closed | RpcError::Transport(_)) => None,
        Some(error) => Some(format!(
            "Could not read saved chat choices: {error}. Refresh access before sending."
        )),
    }
}

struct Outcome {
    snapshot: Option<Option<ChatConfig>>,
    error: Option<String>,
    /// A write may have reached the host. False when the first read failed,
    /// so the choices can wait and go again without replaying anything.
    attempted: bool,
}

async fn save(
    client: &RpcClient,
    target: &ChatConfigTarget,
    patch: ChatConfigPatch,
    fallback: ChatConfig,
) -> Outcome {
    let before = match client.read_chat_config(target).await {
        Ok(config) => config,
        Err(error) => {
            return Outcome {
                snapshot: None,
                error: Some(error.to_string()),
                attempted: false,
            };
        }
    };
    if patch.is_empty() {
        return Outcome {
            snapshot: Some(before),
            error: None,
            attempted: false,
        };
    }
    // The user's explicit pick is the last writer: it lands on top of
    // whatever the host saved meanwhile, field by field.
    let desired = patch.apply_to(before.as_ref().unwrap_or(&fallback));
    if before.as_ref() == Some(&desired) {
        return Outcome {
            snapshot: Some(before),
            error: None,
            attempted: false,
        };
    }
    let error = client
        .compare_set_chat_config(target, &before, &desired)
        .await
        .err()
        .map(|error| error.to_string());
    // Even a lost acknowledgement may follow a committed write. Read once,
    // never replay the write or the choices waiting behind it on an error.
    match client.read_chat_config(target).await {
        Ok(config) => Outcome {
            snapshot: Some(config),
            error,
            attempted: true,
        },
        Err(read) => Outcome {
            snapshot: None,
            error: Some(match error {
                Some(write) => format!("{write}. Could not read saved choices: {read}"),
                None => format!("Could not confirm saved choices: {read}"),
            }),
            attempted: true,
        },
    }
}

impl AppState {
    fn configuration_target(&self) -> Option<ChatConfigTarget> {
        if self.sidebar_only || self.side_chat_unsaved() {
            return None;
        }
        let chat = self.selected_chat_row()?;
        Some(ChatConfigTarget {
            chat_id: chat.id.clone(),
            device_id: chat.device_id.clone(),
        })
    }

    /// A configuration write for the selected chat is on its way to its
    /// host. A pick waiting for the host to be confirmed is not saving: it
    /// is already the chat's choice, and nothing dims or waits for it.
    pub(crate) fn configuration_saving(&self) -> bool {
        self.selected_chat
            .as_ref()
            .is_some_and(|id| self.chat_configuration.tasks.contains_key(id))
    }

    /// The host's saved choices for `target` are confirmed over a live
    /// engine, so a waiting pick can be written now.
    fn configuration_ready(&self, target: &ChatConfigTarget) -> bool {
        self.engine().is_some()
            && self.chat_configuration.target.as_ref() == Some(target)
            && self.chat_configuration.confirmed.is_some()
    }

    /// Write the chat's waiting picks once its host is confirmed. Nothing
    /// happens while a write is already on its way; its completion sends
    /// what queued behind it.
    fn flush_waiting_configuration(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.chat_configuration.tasks.contains_key(chat_id) {
            return;
        }
        let current = self
            .chat_configuration
            .target
            .clone()
            .filter(|target| target.chat_id == chat_id);
        let Some(pending) = self.chat_configuration.pending.get_mut(chat_id) else {
            return;
        };
        // Nothing was sent yet: picks made before the chat moved follow it
        // to its current host.
        if let Some(current) = current {
            pending.target = current;
        }
        let target = pending.target.clone();
        if self.configuration_ready(&target) {
            self.pump_configuration(chat_id.to_owned(), cx);
        }
    }

    /// A configuration change for the selected chat is saving or its result
    /// is uncertain.
    pub(crate) fn configuration_write_unsettled(&self) -> bool {
        self.selected_chat.as_ref().is_some_and(|id| {
            self.chat_configuration.pending.contains_key(id)
                || self.chat_configuration.uncertain.contains_key(id)
        })
    }

    pub(crate) fn configuration_blocked(&self) -> bool {
        if self.selected_chat.is_none() || self.side_chat_unsaved() {
            return false;
        }
        let Some(target) = self.configuration_target() else {
            return true;
        };
        self.chat_configuration.target.as_ref() != Some(&target)
            || self.chat_configuration.confirmed.is_none()
            || self
                .chat_configuration
                .pending
                .contains_key(&target.chat_id)
            || self.chat_configuration.uncertain.get(&target.chat_id) == Some(&target.device_id)
    }

    pub(crate) fn configuration_notice(&self) -> Option<(String, String)> {
        self.chat_configuration
            .notice
            .as_ref()
            .filter(|(id, _)| self.selected_chat.as_ref() == Some(id))
            .or_else(|| {
                self.chat_configuration
                    .watch_notice
                    .as_ref()
                    .filter(|(id, _)| self.selected_chat.as_ref() == Some(id))
            })
            .cloned()
    }

    /// Replicated lists cannot replace a selected host's confirmed snapshot or
    /// a user's pending projection. Other conversations keep normal replication.
    pub(crate) fn overlay_chat_configuration(&self, chats: &mut [Chat]) {
        for chat in chats {
            if let Some(pending) = self.chat_configuration.pending.get(&chat.id)
                && pending.target.device_id == chat.device_id
            {
                chat.config = Some(pending.projection.clone());
            } else if self
                .chat_configuration
                .target
                .as_ref()
                .is_some_and(|target| {
                    target.chat_id == chat.id && target.device_id == chat.device_id
                })
                && let Some(config) = &self.chat_configuration.confirmed
            {
                chat.config = config.clone();
            }
        }
    }

    pub(crate) fn reconcile_configuration_watch(&mut self, cx: &mut Context<Self>) {
        let target = self.configuration_target();
        if target == self.chat_configuration.target && self.chat_configuration.watch.is_some() {
            return;
        }
        self.chat_configuration.watch = None;
        self.chat_configuration.confirmed = None;
        self.chat_configuration.watch_notice = None;
        self.chat_configuration.target = target.clone();
        self.chat_configuration.generation = uuid::Uuid::new_v4();
        let generation = self.chat_configuration.generation;
        let open = target.zip(self.engine().cloned());
        self.follow_compact_offer(open.clone(), cx);
        let Some((target, engine)) = open else {
            return;
        };
        // A new cloud conversation is on its computer only from its first
        // message, and carries the cloud's name for it until then: nothing is
        // saved there to read. Its row then names the computer itself, which
        // opens the watch; picks made meanwhile wait as for one that is away.
        if target.device_id.starts_with(crate::computers::CLOUD_PREFIX)
            && self.local_device_id.as_ref() != Some(&target.device_id)
        {
            return;
        }
        self.chat_configuration.watch = Some(cx.spawn(async move |this, cx| {
            loop {
                let mut watch = engine
                    .client()
                    .subscribe_checked(methods::WATCH_CHAT_CONFIG, target.params())
                    .await;
                let mut error = None;
                if let Ok(watch) = &mut watch {
                    while let Some(value) = watch.recv().await {
                        match target.decode(value) {
                            Ok(config) => {
                                let alive = this.update(cx, |state, cx| {
                                    if state.chat_configuration.generation != generation
                                        || state.chat_configuration.target.as_ref() != Some(&target)
                                    {
                                        return false;
                                    }
                                    let mut changed = false;
                                    let next_confirmed = Some(config.clone());
                                    if state.chat_configuration.confirmed != next_confirmed {
                                        state.chat_configuration.confirmed = next_confirmed;
                                        changed = true;
                                    }
                                    if state.chat_configuration.watch_notice.take().is_some() {
                                        changed = true;
                                    }
                                    if state
                                        .chat_configuration
                                        .uncertain
                                        .remove(&target.chat_id)
                                        .is_some()
                                    {
                                        changed = true;
                                    }
                                    if state.chat_configuration.clear_notice_on_confirm {
                                        if state
                                            .chat_configuration
                                            .notice
                                            .as_ref()
                                            .is_some_and(|(id, _)| id == &target.chat_id)
                                        {
                                            state.chat_configuration.notice = None;
                                            changed = true;
                                        }
                                        state.chat_configuration.clear_notice_on_confirm = false;
                                    }
                                    let projection = state
                                        .chat_configuration
                                        .pending
                                        .get(&target.chat_id)
                                        .map(|pending| pending.projection.clone());
                                    if state.stamp_configuration(
                                        &target,
                                        projection.map(Some).unwrap_or(config),
                                    ) {
                                        changed = true;
                                    }
                                    // A pick made while the host was asleep,
                                    // waking or unconfirmed goes now.
                                    if !state.chat_configuration.tasks.contains_key(&target.chat_id)
                                        && state
                                            .chat_configuration
                                            .pending
                                            .contains_key(&target.chat_id)
                                    {
                                        state.flush_waiting_configuration(&target.chat_id, cx);
                                        changed = true;
                                    }
                                    if changed {
                                        cx.notify();
                                    }
                                    true
                                });
                                if !matches!(alive, Ok(true)) {
                                    return;
                                }
                            }
                            Err(err) => {
                                error = Some(err);
                                break;
                            }
                        }
                    }
                } else if let Err(err) = watch {
                    error = Some(err);
                }
                let alive = this.update(cx, |state, cx| {
                    if state.chat_configuration.generation != generation
                        || state.chat_configuration.target.as_ref() != Some(&target)
                    {
                        return false;
                    }
                    let mut changed = state.chat_configuration.confirmed.take().is_some();
                    if let Some(notice) = configuration_watch_notice(error.as_ref()) {
                        let next = Some((target.chat_id.clone(), notice));
                        if state.chat_configuration.watch_notice != next {
                            state.chat_configuration.watch_notice = next;
                            changed = true;
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        }));
    }

    fn stamp_configuration(
        &mut self,
        target: &ChatConfigTarget,
        config: Option<ChatConfig>,
    ) -> bool {
        if let Some(chat) = self
            .chats
            .iter_mut()
            .find(|chat| chat.id == target.chat_id && chat.device_id == target.device_id)
        {
            if chat.config != config {
                chat.config = config;
                return true;
            }
        }
        false
    }

    pub(crate) fn stage_chat_configuration(
        &mut self,
        patch: ChatConfigPatch,
        fallback: ChatConfig,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(chat_id) = self.selected_chat.clone() else {
            return false;
        };
        if self.side_chat_unsaved() {
            let config = patch.apply_to(
                self.selected_chat_row()
                    .and_then(|chat| chat.config.as_ref())
                    .unwrap_or(&fallback),
            );
            self.apply_chat_config(&chat_id, config);
            cx.notify();
            return true;
        }
        let Some(target) = self.configuration_target() else {
            return false;
        };
        let in_flight = self.chat_configuration.tasks.contains_key(&chat_id);
        if let Some(pending) = self.chat_configuration.pending.get_mut(&chat_id) {
            if pending.target != target {
                if in_flight {
                    self.chat_configuration.notice = Some((chat_id, "Wait for the previous host’s configuration request to finish before choosing again.".into()));
                    cx.notify();
                    return false;
                }
                // Nothing was sent to the old host: the picks follow the
                // chat to its new one.
                pending.target = target;
            }
            pending.projection = patch.apply_to(&pending.projection);
            pending.queued.merge(patch);
            let config = pending.projection.clone();
            self.apply_chat_config(&chat_id, config);
            self.flush_waiting_configuration(&chat_id, cx);
            cx.notify();
            return true;
        }
        // Asleep, waking, reconnecting or not yet confirmed: the pick is the
        // chat's choice now and is written once the host is confirmed.
        let projection = patch.apply_to(
            self.selected_chat_row()
                .and_then(|chat| chat.config.as_ref())
                .unwrap_or(&fallback),
        );
        if self
            .chat_configuration
            .notice
            .as_ref()
            .is_some_and(|(id, _)| id == &chat_id)
        {
            self.chat_configuration.notice = None;
        }
        self.chat_configuration.pending.insert(
            chat_id.clone(),
            Pending {
                id: uuid::Uuid::new_v4(),
                target,
                queued: patch,
                fallback,
                projection: projection.clone(),
            },
        );
        self.apply_chat_config(&chat_id, projection);
        self.flush_waiting_configuration(&chat_id, cx);
        cx.notify();
        true
    }

    fn pump_configuration(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let Some(engine) = self.engine().cloned() else {
            return;
        };
        let pending = self.chat_configuration.pending.get_mut(&chat_id).unwrap();
        let id = pending.id;
        let target = pending.target.clone();
        let patch = std::mem::take(&mut pending.queued);
        let sent = patch.clone();
        let fallback = pending.fallback.clone();
        let key = chat_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let operation = save(engine.client(), &target, patch, fallback);
            let timeout = cx.background_executor().timer(Duration::from_secs(15));
            let result = match futures::future::select(Box::pin(operation), Box::pin(timeout)).await {
                futures::future::Either::Left((outcome, _)) => outcome,
                futures::future::Either::Right(_) => Outcome { snapshot: None, error: Some("Timed out confirming the configuration. Refresh saved choices; no write will be replayed.".into()), attempted: true },
            };
            let _ = this.update(cx, |state, cx| {
                if !state.chat_configuration.pending.get(&chat_id).is_some_and(|pending| pending.id == id) { return; }
                state.chat_configuration.tasks.remove(&chat_id);
                if result.snapshot.is_none() && !result.attempted {
                    // The host went away before anything was written. The
                    // picks wait again, still shown and carried by the next
                    // send, and go once the host is confirmed again.
                    tracing::info!(chat = %chat_id, device = %target.device_id, error = ?result.error, "chat configuration waits for its host");
                    let pending = state.chat_configuration.pending.get_mut(&chat_id).unwrap();
                    let mut queued = sent;
                    queued.merge(std::mem::take(&mut pending.queued));
                    pending.queued = queued;
                    if state.chat_configuration.target.as_ref() == Some(&target) {
                        state.chat_configuration.confirmed = None;
                    }
                    state.retry_waiting_configuration(chat_id, id, cx);
                    cx.notify();
                    return;
                }
                let mut pending = state.chat_configuration.pending.remove(&chat_id).unwrap();
                let same_host = state.chats.iter().any(|chat| chat.id == chat_id && chat.device_id == target.device_id);
                if let Some(config) = &result.snapshot {
                    if state.chat_configuration.target.as_ref() == Some(&target) {
                        state.chat_configuration.confirmed = Some(config.clone());
                    }
                    state.chat_configuration.uncertain.remove(&chat_id);
                    state.stamp_configuration(&target, config.clone());
                } else {
                    state.chat_configuration.uncertain.insert(chat_id.clone(), target.device_id.clone());
                }
                if let Some(error) = result.error {
                    tracing::warn!(chat = %chat_id, device = %target.device_id, %error, "chat configuration save not confirmed");
                    state.chat_configuration.notice = Some((chat_id, format!("The chat choices were not confirmed: {error}. Review the saved settings before choosing again.")));
                } else if !same_host {
                    state.chat_configuration.notice = Some((chat_id, "The conversation moved or was removed. Review its current host before changing choices.".into()));
                } else if !pending.queued.is_empty() {
                    let canonical = result.snapshot.as_ref().and_then(|config| config.as_ref()).unwrap_or(&pending.fallback);
                    pending.projection = pending.queued.apply_to(canonical);
                    pending.fallback = canonical.clone();
                    state.apply_chat_config(&chat_id, pending.projection.clone());
                    state.chat_configuration.pending.insert(chat_id.clone(), pending);
                    state.pump_configuration(chat_id, cx);
                } else if state.chat_configuration.notice.as_ref().is_some_and(|(id, _)| id == &chat_id) {
                    state.chat_configuration.notice = None;
                }
                cx.notify();
            });
        });
        self.chat_configuration.tasks.insert(key, task);
    }

    /// Picks whose write never reached the host try again shortly, so a
    /// healthy watch that has nothing new to say does not leave them waiting.
    /// A watch that reconnects writes them sooner.
    fn retry_waiting_configuration(
        &mut self,
        chat_id: String,
        id: uuid::Uuid,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |state, cx| {
                if !state
                    .chat_configuration
                    .pending
                    .get(&chat_id)
                    .is_some_and(|pending| pending.id == id)
                {
                    return;
                }
                if state.chat_configuration.tasks.contains_key(&chat_id) {
                    return;
                }
                if state
                    .chat_configuration
                    .target
                    .as_ref()
                    .is_some_and(|target| {
                        target.chat_id == chat_id
                            && state.chat_configuration.watch.is_some()
                            && state.chat_configuration.confirmed.is_none()
                    })
                {
                    // Reopen the read: its first snapshot writes the picks.
                    state.chat_configuration.watch = None;
                    state.reconcile_configuration_watch(cx);
                }
            });
        })
        .detach();
    }

    /// The selected chat's configuration, as if its computer had just
    /// confirmed it.
    #[cfg(test)]
    pub(crate) fn confirm_configuration_for_test(&mut self) {
        self.chat_configuration.target = self.configuration_target();
        self.chat_configuration.confirmed = Some(None);
    }

    pub(crate) fn reset_configuration_transport(&mut self) {
        self.chat_configuration.watch = None;
        self.chat_configuration.confirmed = None;
        self.chat_configuration.target = None;
        self.chat_configuration.generation = uuid::Uuid::new_v4();
        self.chat_configuration.clear_notice_on_confirm = false;
        self.chat_configuration.watch_notice = None;
        let in_flight = std::mem::take(&mut self.chat_configuration.tasks);
        // Picks that never left this app wait for the next connection. Only a
        // write that was on its way (its outcome unknown) is never replayed.
        let (sent, waiting): (HashMap<_, _>, HashMap<_, _>) =
            std::mem::take(&mut self.chat_configuration.pending)
                .into_iter()
                .partition(|(chat_id, _)| in_flight.contains_key(chat_id));
        self.chat_configuration.pending = waiting;
        for (_, pending) in sent {
            let id = pending.target.chat_id;
            self.chat_configuration
                .uncertain
                .insert(id.clone(), pending.target.device_id);
            if self.chat_configuration.notice.is_none() || self.selected_chat.as_ref() == Some(&id)
            {
                self.chat_configuration.notice = Some((id, "The connection changed while chat choices were saving. Review the host's saved settings; pending choices will not be replayed.".into()));
            }
        }
    }

    pub(crate) fn refresh_selected_configuration(&mut self, cx: &mut Context<Self>) {
        // Reopening the read stream is safe even when a previous write's
        // acknowledgement was lost. The mutation itself is never retried.
        self.chat_configuration.watch = None;
        self.chat_configuration.clear_notice_on_confirm = true;
        self.reconcile_configuration_watch(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use gpui::AppContext;
    use serde_json::{Value, json};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use zuse_protocol::{HarnessId, SandboxLevel};
    use zuse_rpc::{RpcError, RpcReply, RpcService};

    struct Host {
        config: Mutex<ChatConfig>,
        snapshots: tokio::sync::watch::Sender<Value>,
        writes: AtomicUsize,
        gate: tokio::sync::Notify,
        bad_receipt: bool,
    }
    fn config(model: &str, sandbox: SandboxLevel) -> ChatConfig {
        ChatConfig {
            plan: false,
            harness: HarnessId::Codex,
            model: Some(model.into()),
            reasoning: None,
            model_options: Default::default(),
            sandbox,
        }
    }
    fn snapshot(config: &ChatConfig) -> Value {
        json!({"chatId":"chat","deviceId":"host","config":config})
    }
    fn row(config: &ChatConfig) -> Chat {
        serde_json::from_value(json!({"id":"chat","deviceId":"host","createdAt":"2026-01-01T00:00:00Z","archived":false,"config":config})).unwrap()
    }
    impl Host {
        fn new(bad_receipt: bool) -> Self {
            let config = config("original", SandboxLevel::WorkspaceWrite);
            let (snapshots, _) = tokio::sync::watch::channel(snapshot(&config));
            Self {
                config: Mutex::new(config),
                snapshots,
                writes: 0.into(),
                gate: Default::default(),
                bad_receipt,
            }
        }
    }
    #[async_trait::async_trait]
    impl RpcService for Host {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            if method == methods::WATCH_CHAT_CONFIG {
                assert_eq!(params["chatId"], "chat");
                assert_eq!(params["targetDeviceId"], "host");
                let rx = self.snapshots.subscribe();
                return Ok(RpcReply::Stream(
                    futures::stream::unfold((rx, false), |(mut rx, emitted)| async move {
                        if emitted {
                            rx.changed().await.ok()?;
                        }
                        let value = rx.borrow_and_update().clone();
                        Some((value, (rx, true)))
                    })
                    .boxed(),
                ));
            }
            if method != methods::MUTATE {
                return Err(RpcError::UnknownMethod(method.into()));
            }
            if params["op"] != "setChatConfig" {
                return Ok(RpcReply::Value(json!({"ok":true})));
            }
            assert_eq!(params["targetDeviceId"], "host");
            assert_eq!(params["expectedConfig"]["deviceId"], "host");
            let index = self.writes.fetch_add(1, Ordering::SeqCst);
            if index == 0 {
                self.gate.notified().await;
            }
            let mut current = self.config.lock().unwrap();
            assert_eq!(
                params["expectedConfig"]["config"],
                serde_json::to_value(&*current).unwrap()
            );
            *current = serde_json::from_value(params["config"].clone()).unwrap();
            self.snapshots.send_replace(snapshot(&current));
            Ok(RpcReply::Value(if self.bad_receipt {
                json!({})
            } else {
                json!({"ok":true})
            }))
        }
    }
    fn settle(
        cx: &gpui::TestAppContext,
        runtime: &tokio::runtime::Runtime,
        predicate: impl Fn() -> bool,
    ) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            cx.run_until_parked();
            // The deterministic GPUI scheduler must be woken on its test
            // thread. Drive the real RPC tasks cooperatively on that thread.
            runtime.block_on(tokio::task::yield_now());
            if predicate() {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "configuration did not settle"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn state(cx: &gpui::TestAppContext, host: Arc<Host>) -> gpui::Entity<AppState> {
        cx.update(|cx| {
            let state = cx.new(|_| AppState::new());
            state.update(cx, |state, cx| {
                state.chats = vec![row(&host.config.lock().unwrap())];
                state.selected_chat = Some("chat".into());
                state.set_test_engine(crate::state::EngineHandle::from_test_client(
                    zuse_rpc::memory_client(host),
                ));
                state.reconcile_configuration_watch(cx);
            });
            state
        })
    }
    #[gpui::test]
    fn native_config_bad_receipt_refreshes_without_replaying_queued_permission(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _runtime = runtime.enter();
        let host = Arc::new(Host::new(true));
        let state = state(cx, host.clone());
        settle(cx, &runtime, || {
            cx.read(|cx| !state.read(cx).configuration_blocked())
        });
        let desired = config("committed", SandboxLevel::WorkspaceWrite);
        cx.update(|cx| {
            state.update(cx, |state, cx| {
                assert!(state.stage_chat_configuration(
                    ChatConfigPatch::model(desired.clone()),
                    desired.clone(),
                    cx
                ))
            })
        });
        settle(cx, &runtime, || host.writes.load(Ordering::SeqCst) == 1);
        cx.update(|cx| {
            state.update(cx, |state, cx| {
                assert!(state.stage_chat_configuration(
                    ChatConfigPatch::sandbox(SandboxLevel::DangerFullAccess),
                    desired.clone(),
                    cx
                ))
            })
        });
        host.gate.notify_one();
        settle(cx, &runtime, || {
            cx.read(|cx| !state.read(cx).configuration_blocked())
        });
        assert_eq!(host.writes.load(Ordering::SeqCst), 1);
        assert_eq!(*host.config.lock().unwrap(), desired);
        cx.read(|cx| {
            let state = state.read(cx);
            assert!(state.configuration_notice().is_some());
            assert_eq!(
                state.selected_chat_row().unwrap().config.as_ref().unwrap(),
                &desired
            );
        });
        cx.update(|cx| state.update(cx, |state, cx| state.refresh_selected_configuration(cx)));
        settle(cx, &runtime, || {
            cx.read(|cx| {
                !state.read(cx).configuration_blocked()
                    && state.read(cx).configuration_notice().is_none()
            })
        });
        assert_eq!(host.writes.load(Ordering::SeqCst), 1);
    }
    /// A new conversation on a cloud computer ("+") is there only from its
    /// first message. Until then nobody asks for its saved choices, so nothing
    /// can fail: the tab's own choices stand, a pick is kept and shown, and it
    /// is saved once the computer lists the conversation.
    #[gpui::test]
    fn native_config_of_a_chat_not_on_its_computer_yet_is_not_asked_for(
        cx: &mut gpui::TestAppContext,
    ) {
        struct Computer(Arc<Host>, AtomicUsize);
        #[async_trait::async_trait]
        impl RpcService for Computer {
            async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
                if params["targetDeviceId"] == "cloud:task" {
                    self.1.fetch_add(1, Ordering::SeqCst);
                    return Err(RpcError::Failed("cannot reach device cloud:task".into()));
                }
                self.0.handle(method, params).await
            }
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _runtime = runtime.enter();
        let host = Arc::new(Host::new(false));
        host.gate.notify_one();
        let computer = Arc::new(Computer(host.clone(), 0.into()));
        let mut new = row(&config("original", SandboxLevel::WorkspaceWrite));
        new.device_id = "cloud:task".into();
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.local_device_id = Some("host".into());
            state.chats = vec![new];
            state.selected_chat = Some("chat".into());
            state.set_test_engine(crate::state::EngineHandle::from_test_client(
                zuse_rpc::memory_client(computer.clone()),
            ));
            state.reconcile_configuration_watch(cx);
        });
        for _ in 0..20 {
            cx.run_until_parked();
            runtime.block_on(tokio::task::yield_now());
        }
        let picked = config("picked", SandboxLevel::WorkspaceWrite);
        state.update(cx, |state, cx| {
            assert_eq!(state.configuration_notice(), None, "nothing is red");
            assert!(state.stage_chat_configuration(
                ChatConfigPatch::model(picked.clone()),
                picked.clone(),
                cx
            ));
            assert_eq!(
                state.selected_chat_row().unwrap().config.as_ref(),
                Some(&picked)
            );
        });
        assert_eq!(computer.1.load(Ordering::SeqCst), 0, "nobody asks");
        // The first message put the conversation on the computer.
        state.update(cx, |state, cx| {
            state.chats = vec![row(&host.config.lock().unwrap())];
            state.reconcile_configuration_watch(cx);
        });
        settle(cx, &runtime, || {
            cx.read(|cx| !state.read(cx).configuration_blocked())
        });
        assert_eq!(*host.config.lock().unwrap(), picked);
        cx.read(|cx| assert_eq!(state.read(cx).configuration_notice(), None));
    }
    /// A pick while the chat's computer is away (asleep, waking, reconnecting
    /// or not yet confirmed) is never refused: it is the chat's choice at
    /// once, survives a connection change, and is saved once the computer's
    /// choices are confirmed, on top of what another device saved meanwhile.
    #[gpui::test]
    fn native_config_pick_while_unconfirmed_is_kept_shown_and_saved_once_confirmed(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _runtime = runtime.enter();
        let host = Arc::new(Host::new(false));
        // The first write is not held back in this test.
        host.gate.notify_one();
        let state = cx.update(|cx| {
            let state = cx.new(|_| AppState::new());
            state.update(cx, |state, cx| {
                state.chats = vec![row(&host.config.lock().unwrap())];
                state.selected_chat = Some("chat".into());
                // No engine: the computer is asleep or reconnecting.
                state.reconcile_configuration_watch(cx);
            });
            state
        });
        let picked = config("picked", SandboxLevel::WorkspaceWrite);
        cx.update(|cx| {
            state.update(cx, |state, cx| {
                assert!(state.configuration_blocked());
                assert!(state.stage_chat_configuration(
                    ChatConfigPatch::model(picked.clone()),
                    picked.clone(),
                    cx
                ));
                // The connection changes before the computer answers.
                state.reset_configuration_transport();
            })
        });
        cx.read(|cx| {
            let state = state.read(cx);
            assert_eq!(state.configuration_notice(), None, "no banner");
            assert!(!state.configuration_saving(), "nothing dims or spins");
            assert_eq!(
                state.selected_chat_row().unwrap().config.as_ref(),
                Some(&picked),
                "the picker shows the pick at once"
            );
        });
        // A replicated list cannot take the pick away while it waits.
        cx.update(|cx| {
            state.update(cx, |state, _| {
                let mut chats = vec![row(&config("original", SandboxLevel::WorkspaceWrite))];
                state.overlay_chat_configuration(&mut chats);
                assert_eq!(chats[0].config.as_ref(), Some(&picked));
            })
        });
        assert_eq!(host.writes.load(Ordering::SeqCst), 0);
        // Another device changed access meanwhile.
        {
            let mut saved = host.config.lock().unwrap();
            saved.sandbox = SandboxLevel::Auto;
            host.snapshots.send_replace(snapshot(&saved));
        }
        // The computer is back: its confirmed choices take the waiting pick.
        cx.update(|cx| {
            state.update(cx, |state, cx| {
                state.set_test_engine(crate::state::EngineHandle::from_test_client(
                    zuse_rpc::memory_client(host.clone()),
                ));
                state.reconcile_configuration_watch(cx);
            })
        });
        settle(cx, &runtime, || {
            cx.read(|cx| !state.read(cx).configuration_blocked())
        });
        let mut expected = picked.clone();
        expected.sandbox = SandboxLevel::Auto;
        assert_eq!(host.writes.load(Ordering::SeqCst), 1);
        assert_eq!(*host.config.lock().unwrap(), expected);
        cx.read(|cx| {
            let state = state.read(cx);
            assert_eq!(state.configuration_notice(), None);
            assert_eq!(
                state.selected_chat_row().unwrap().config.as_ref(),
                Some(&expected)
            );
        });
    }
    #[gpui::test]
    fn native_config_transport_replacement_ignores_late_receipts_and_discards_unsent_choices(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _runtime = runtime.enter();
        let host = Arc::new(Host::new(false));
        let state = state(cx, host.clone());
        settle(cx, &runtime, || {
            cx.read(|cx| !state.read(cx).configuration_blocked())
        });
        let old_connection = cx.read(|cx| state.read(cx).engine().unwrap().clone());
        let desired = config("late-commit", SandboxLevel::WorkspaceWrite);
        cx.update(|cx| {
            state.update(cx, |state, cx| {
                assert!(state.stage_chat_configuration(
                    ChatConfigPatch::model(desired.clone()),
                    desired.clone(),
                    cx
                ))
            })
        });
        settle(cx, &runtime, || host.writes.load(Ordering::SeqCst) == 1);
        cx.update(|cx| {
            state.update(cx, |state, cx| {
                assert!(state.stage_chat_configuration(
                    ChatConfigPatch::sandbox(SandboxLevel::DangerFullAccess),
                    desired.clone(),
                    cx
                ));
                state.reset_configuration_transport();
                state.set_test_engine(crate::state::EngineHandle::from_test_client(
                    zuse_rpc::memory_client(host.clone()),
                ));
                state.reconcile_configuration_watch(cx);
            })
        });
        settle(cx, &runtime, || {
            cx.read(|cx| !state.read(cx).configuration_blocked())
        });
        host.gate.notify_one();
        settle(cx, &runtime, || {
            cx.read(|cx| {
                state.read(cx).selected_chat_row().unwrap().config.as_ref() == Some(&desired)
            })
        });
        assert_eq!(host.writes.load(Ordering::SeqCst), 1);
        assert_eq!(*host.config.lock().unwrap(), desired);
        assert!(!cx.read(|cx| state.read(cx).configuration_blocked()));
        drop(old_connection);
    }
}
