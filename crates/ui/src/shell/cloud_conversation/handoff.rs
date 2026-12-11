//! Hand off: move this cloud chat to this computer or another connected
//! device. A row in the computer menu opens the devices in a side submenu
//! (see `open_menu`); the chosen
//! engine runs the move (`MoveCloudChat`) and reports its steps here. When
//! it is done the local chat opens and this chat reads "Moved to <device>".
use super::computer::{Tone, UPDATING_TIP};
use super::open_menu::Kind;
use super::*;
use chrono::{DateTime, Utc};
use zuse_protocol::handoff::{self as wire, MoveProgress, MoveStage};

/// A device the chat can move to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct Destination {
    /// `None`: this computer.
    pub device_id: Option<String>,
    /// The device's own name: the one it registered with, else (for this
    /// computer) its hostname, else its OS.
    pub name: String,
    /// What this computer is called at the end of its row ("This Mac").
    pub here: Option<&'static str>,
    pub online: bool,
    /// Its engine can receive a chat.
    pub supported: bool,
}

/// The running move and the chat's latest handoff.
#[derive(Default)]
pub(super) struct Handoff {
    run: Option<Task<()>>,
    progress: Option<MoveProgress>,
    /// Where the running (or last) move goes.
    destination: Option<String>,
    error: Option<String>,
    /// The server's latest handoff for this chat, once read.
    latest: Value,
    read: Option<Task<()>>,
    read_for: Option<String>,
}

/// What a device without a usable name is called: its OS.
fn platform_name(platform: &str) -> &'static str {
    match platform {
        "macos" | "darwin" => "Mac",
        "linux" => "Linux",
        "windows" => "Windows",
        _ => "Computer",
    }
}

/// A device's registered name, unless it is blank or a placeholder
/// (the engine's old "unknown-device", or the "Local" a local-only
/// workspace shows for it).
fn registered_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty() && name != "unknown-device" && name != "Local").then(|| name.to_owned())
}

/// This computer first, then the user's other macOS and Linux devices,
/// online before offline. Every row carries the device's own name;
/// `hostname` names this computer when its row is missing or unnamed.
pub(in crate::shell) fn destinations(
    devices: &[zuse_protocol::Device],
    local: Option<&str>,
    hostname: Option<&str>,
    now: DateTime<Utc>,
) -> Vec<Destination> {
    let local_name = local
        .and_then(|id| devices.iter().find(|d| d.id == id))
        .and_then(|d| registered_name(&d.name))
        .or_else(|| hostname.and_then(registered_name))
        .unwrap_or_else(|| platform_name(std::env::consts::OS).to_owned());
    let mut out = vec![Destination {
        device_id: None,
        name: local_name,
        here: Some(if cfg!(target_os = "macos") {
            "This Mac"
        } else {
            "This device"
        }),
        online: true,
        supported: cfg!(unix),
    }];
    let mut others: Vec<_> = devices
        .iter()
        .filter(|d| Some(d.id.as_str()) != local)
        .filter(|d| matches!(d.platform.as_str(), "macos" | "darwin" | "linux"))
        .map(|d| Destination {
            device_id: Some(d.id.clone()),
            name: registered_name(&d.name).unwrap_or_else(|| platform_name(&d.platform).to_owned()),
            here: None,
            online: crate::settings::devices::device_online(d.last_seen_at, now),
            supported: d.supports(zuse_protocol::capabilities::CLOUD_HANDOFF_DESTINATION_V1),
        })
        .collect();
    others.sort_by(|a, b| b.online.cmp(&a.online).then(a.name.cmp(&b.name)));
    out.extend(others);
    out
}

/// What a step of the move reads as.
pub(in crate::shell) fn stage_label(stage: MoveStage) -> &'static str {
    match stage {
        MoveStage::Preparing => "Preparing…",
        MoveStage::Uploading => "Uploading…",
        MoveStage::Restoring => "Restoring…",
        MoveStage::Starting => "Starting…",
        MoveStage::Done => "Moved",
        MoveStage::Failed => "Hand off failed",
    }
}

/// "Moved to <device>" for a completed handoff record.
pub(super) fn moved_to(latest: &Value) -> Option<String> {
    (latest["state"] == "completed").then(|| {
        format!(
            "Moved to {}",
            latest["destinationName"]
                .as_str()
                .unwrap_or("another device")
        )
    })
}

/// The server's words for an outdated computer.
const UPDATE_REQUIRED: &str = "Update computer to hand off.";

impl CloudConversation {
    fn handoff_restricted(&self) -> bool {
        self.config["sharing"]["canManage"] == false
    }

    fn handoff_scope(&self, cx: &App) -> Option<Value> {
        // This view already knows the server conversation before its guest
        // connects. Handoff itself can wake and connect to the guest.
        let session = self
            .state
            .read(cx)
            .selected_chat
            .as_deref()
            .unwrap_or(&self.target.initial_session);
        if session.is_empty() {
            return None;
        }
        Some(json!({
            "workspaceId": self.target.workspace,
            "sessionId": session,
            "expectedAccountId": self.target.subject,
            "expectedOrganizationId": self.target.organization,
        }))
    }

    /// Whether this chat has moved off its computer.
    pub(super) fn moved_away(&self) -> Option<String> {
        moved_to(&self.computer.handoff.latest)
    }

    /// Read the chat's latest handoff once per chat while the menu shows.
    fn read_handoff(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.handoff_scope(cx) else {
            return;
        };
        let key = scope["sessionId"].as_str().map(str::to_owned);
        let handoff = &mut self.computer.handoff;
        if !self.availability.owner() || handoff.read.is_some() || handoff.read_for == key {
            return;
        }
        handoff.read_for = key;
        let target = self.target.clone();
        handoff.read = Some(cx.spawn(async move |this, cx| {
            let result = target
                .controller
                .client()
                .call_scoped(wire::CLOUD_HANDOFF_STATUS, scope)
                .await;
            let _ = this.update(cx, |this, cx| {
                let handoff = &mut this.computer.handoff;
                handoff.read = None;
                if let Ok(latest) = result {
                    handoff.latest = latest;
                }
                cx.notify();
            });
        }));
    }

    /// Where this chat can move: this computer and the account's other
    /// devices, from the app's account state (this view's own state is the
    /// cloud computer's and lists no devices).
    pub(super) fn handoff_destinations(&self, cx: &App) -> Vec<Destination> {
        let hostname = gethostname::gethostname().into_string().ok();
        let account = self
            .computer
            .account
            .as_ref()
            .and_then(|state| state.upgrade());
        let state = account.as_ref().unwrap_or(&self.state).read(cx);
        destinations(
            &state.devices,
            state.local_device_id.as_deref(),
            hostname.as_deref(),
            Utc::now(),
        )
    }

    /// Whether a move is underway.
    pub(super) fn handoff_running(&self) -> bool {
        self.computer.handoff.run.is_some()
    }

    pub(super) fn start_handoff(&mut self, destination: Destination, cx: &mut Context<Self>) {
        let handoff = &self.computer.handoff;
        if self.handoff_restricted()
            || handoff.run.is_some()
            || !destination.online
            || !destination.supported
        {
            return;
        }
        let Some(mut params) = self.handoff_scope(cx) else {
            return;
        };
        params["destinationName"] = json!(destination.name);
        params["requestId"] = json!(uuid::Uuid::new_v4().to_string());
        if let Some(device) = &destination.device_id {
            params["targetDeviceId"] = json!(device);
        }
        let target = self.target.clone();
        let handoff = &mut self.computer.handoff;
        handoff.error = None;
        handoff.destination = Some(destination.name.clone());
        handoff.progress = Some(MoveProgress::at(MoveStage::Preparing));
        handoff.run = Some(cx.spawn(async move |this, cx| {
            let mut last: Option<MoveProgress> = None;
            let failure = match target
                .controller
                .client()
                .subscribe_checked(wire::MOVE_CLOUD_CHAT, params)
                .await
            {
                Ok(mut stream) => {
                    while let Some(item) = stream.recv().await {
                        let Ok(progress) = serde_json::from_value::<MoveProgress>(item) else {
                            continue;
                        };
                        last = Some(progress.clone());
                        if this
                            .update(cx, |this, cx| {
                                this.computer.handoff.progress = Some(progress);
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    None
                }
                Err(error) => Some(error.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                let handoff = &mut this.computer.handoff;
                handoff.run = None;
                match (failure, last) {
                    (None, Some(done)) if done.stage == MoveStage::Done => {
                        handoff.latest = json!({
                            "state": "completed",
                            "destinationName": handoff.destination,
                            "localChatId": done.chat_id,
                        });
                        handoff.progress = None;
                        if let Some(chat) = done.chat_id {
                            this.close_computer(cx);
                            cx.emit(CloudConversationEvent::OpenLocalChat(chat));
                        }
                    }
                    (None, Some(failed)) if failed.stage == MoveStage::Failed => {
                        handoff.progress = None;
                        handoff.error = failed.error.or(Some("Hand off failed.".into()));
                    }
                    (Some(error), _) => {
                        handoff.progress = None;
                        handoff.error = Some(error);
                    }
                    _ => {
                        handoff.progress = None;
                        handoff.error = Some(
                            "The connection to the device closed. Open the menu again to check the chat."
                                .into(),
                        );
                        handoff.read_for = None;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The Hand off row (its devices open beside the menu) and its progress.
    pub(super) fn render_handoff_rows(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if self.handoff_restricted() {
            return vec![
                div()
                    .id("handoff-restricted")
                    .px(px(8.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(
                        icon(icons::LAPTOP)
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .child("Hand off")
                    .tip("Only the chat creator can hand it off.")
                    .into_any_element(),
            ];
        }
        self.read_handoff(cx);
        let mut out = Vec::new();
        if let Some(moved) = self.moved_away() {
            out.push(
                div()
                    .id("handoff-moved")
                    .px(px(8.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(theme.text_muted)
                    .child(
                        icon(icons::LAPTOP)
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .child(div().min_w_0().truncate().child(moved))
                    .into_any_element(),
            );
            return out;
        }
        // A running turn is stopped first; other chats on the computer go on.
        let state = self.state.read(cx);
        let turn_running = state.selected_chat.as_deref().is_some_and(|chat| {
            state.sessions.iter().any(|session| {
                session.chat_id == chat
                    && matches!(
                        session.status,
                        zuse_protocol::SessionStatus::Working
                            | zuse_protocol::SessionStatus::AwaitingInput
                    )
            })
        });
        let handoff = &self.computer.handoff;
        let running = handoff.run.is_some();
        let label: SharedString = match (&handoff.progress, &handoff.destination) {
            (Some(progress), Some(_))
                if running && progress.stage == MoveStage::Preparing && turn_running =>
            {
                "Stopping this turn…".into()
            }
            (Some(progress), Some(name)) if running => {
                format!("{} {name}", stage_label(progress.stage)).into()
            }
            _ => "Hand off".into(),
        };
        let error = handoff.error.clone();
        let level = super::open_menu::level();
        // An update replaces the machine: nothing moves until it's done.
        let updating = self.computer_updating(cx);
        if running {
            // The move's progress, in place of the row.
            let row = popover::menu_row(theme, false, "handoff")
                .id("handoff")
                .text_size(crate::typography::text_xs())
                .child(
                    icon(icons::LAPTOP)
                        .size(px(14.))
                        .text_color(theme.text_muted),
                )
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(crate::loaders::mini_mono_spinner(
                    "handoff-spinner",
                    2.,
                    theme.text_muted,
                    cx.entity_id(),
                    cx,
                ));
            out.push(
                level
                    .item(Kind::Handoff.index(), row, cx)
                    .into_any_element(),
            );
            return out;
        }
        // The devices open beside the menu.
        let body = div()
            .id("handoff-label")
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .role(gpui::Role::Button)
            .aria_label("Hand off")
            .child(
                icon(icons::LAPTOP)
                    .size(px(14.))
                    .text_color(theme.text_muted),
            )
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when_some(error.clone(), |body, error| {
                body.child(
                    div()
                        .flex_none()
                        .size(px(6.))
                        .rounded_full()
                        .bg(Tone::Failed.color(theme)),
                )
                .tip(error)
            })
            .when(error.is_none() && !updating, |body| {
                body.tip(if turn_running {
                    "Stop this turn and move this chat and its changes to a device"
                } else {
                    "Move this chat and its changes to a device"
                })
            })
            .when(updating, |body| body.tip(UPDATING_TIP));
        out.push(self.submenu_row(
            Kind::Handoff,
            "handoff",
            body.into_any_element(),
            !updating,
            theme,
            cx,
        ));
        if error.as_deref() == Some(UPDATE_REQUIRED)
            && (updating || self.update_computer_action().is_some())
        {
            // Onto the newest base: recreating on the same one wouldn't
            // bring the runtime hand off needs. Off while one runs.
            let row = popover::menu_row(theme, false, "handoff-update")
                .id("handoff-update")
                .text_size(crate::typography::text_xs())
                .opacity(if updating { 0.45 } else { 1. })
                .child(
                    icon(icons::REFRESH)
                        .size(px(14.))
                        .text_color(theme.text_muted),
                )
                .tip(if updating {
                    UPDATING_TIP
                } else {
                    "Moves the computer to the latest version. Your files and chats are kept."
                })
                .child("Update computer")
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !updating {
                        this.update_computer(cx)
                    }
                }));
            out.push(
                level
                    .item(super::open_menu::PLAIN_ROWS - 1, row, cx)
                    .into_any_element(),
            );
        }
        out
    }
}
