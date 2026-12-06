//! Hand off: move this cloud chat to this computer or another connected
//! device. A row in the computer menu opens the device picker; the chosen
//! engine runs the move (`MoveCloudChat`) and reports its steps here. When
//! it is done the local chat opens and this chat reads "Moved to <device>".
use super::computer::Tone;
use super::*;
use chrono::{DateTime, Utc};
use zuse_protocol::handoff::{self as wire, MoveProgress, MoveStage};

/// A device the chat can move to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Destination {
    /// `None`: this computer.
    pub device_id: Option<String>,
    pub name: String,
    pub online: bool,
    /// Its engine can receive a chat.
    pub supported: bool,
}

/// The picker, the running move and the chat's latest handoff.
#[derive(Default)]
pub(super) struct Handoff {
    picker: bool,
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

/// This computer first, then the user's other macOS and Linux devices.
pub(super) fn destinations(
    devices: &[zuse_protocol::Device],
    local: Option<&str>,
    now: DateTime<Utc>,
) -> Vec<Destination> {
    let local_name = local
        .and_then(|id| devices.iter().find(|d| d.id == id))
        .map(|d| d.name.clone());
    let mut out = vec![Destination {
        device_id: None,
        name: local_name.unwrap_or_else(|| "This computer".into()),
        online: true,
        supported: cfg!(unix),
    }];
    let mut others: Vec<_> = devices
        .iter()
        .filter(|d| Some(d.id.as_str()) != local)
        .filter(|d| matches!(d.platform.as_str(), "macos" | "darwin" | "linux"))
        .map(|d| Destination {
            device_id: Some(d.id.clone()),
            name: d.name.clone(),
            online: crate::settings::devices::device_online(d.last_seen_at, now),
            supported: d.supports(zuse_protocol::capabilities::CLOUD_HANDOFF_DESTINATION_V1),
        })
        .collect();
    others.sort_by(|a, b| b.online.cmp(&a.online).then(a.name.cmp(&b.name)));
    out.extend(others);
    out
}

/// What a step of the move reads as.
pub(super) fn stage_label(stage: MoveStage) -> &'static str {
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
    fn handoff_scope(&self, cx: &App) -> Option<Value> {
        let session = self.state.read(cx).selected_chat.clone()?;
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

    fn start_handoff(&mut self, destination: Destination, cx: &mut Context<Self>) {
        let handoff = &self.computer.handoff;
        if handoff.run.is_some() || !destination.online || !destination.supported {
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
        handoff.picker = false;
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

    /// The Hand off row, its device picker and its progress.
    pub(super) fn render_handoff_rows(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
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
        let handoff = &self.computer.handoff;
        let running = handoff.run.is_some();
        let label: SharedString = match (&handoff.progress, &handoff.destination) {
            (Some(progress), Some(name)) if running => {
                format!("{} {name}", stage_label(progress.stage)).into()
            }
            _ => "Hand off".into(),
        };
        let error = handoff.error.clone();
        let picker = handoff.picker;
        let mut row = popover::menu_row(theme, picker, "handoff")
            .id("handoff")
            .role(gpui::Role::Button)
            .text_size(crate::typography::text_xs())
            .child(
                icon(icons::LAPTOP)
                    .size(px(14.))
                    .text_color(theme.text_muted),
            )
            .child(div().flex_1().min_w_0().truncate().child(label));
        if running {
            row = row.child(crate::loaders::mini_mono_spinner(
                "handoff-spinner",
                2.,
                theme.text_muted,
                cx.entity_id(),
                cx,
            ));
        } else if let Some(error) = &error {
            row = row
                .child(
                    div()
                        .flex_none()
                        .size(px(6.))
                        .rounded_full()
                        .bg(Tone::Failed.color(theme)),
                )
                .tip(error.clone());
        } else {
            row = row.tip("Move this chat and its changes to a device");
        }
        out.push(
            row.on_click(cx.listener(move |this, _, _, cx| {
                if !running {
                    this.computer.handoff.picker = !picker;
                    cx.notify();
                }
            }))
            .into_any_element(),
        );
        if error.as_deref() == Some(UPDATE_REQUIRED)
            && let Some(action) = self.update_computer_action()
        {
            out.push(
                popover::menu_row(theme, false, "handoff-update")
                    .id("handoff-update")
                    .text_size(crate::typography::text_xs())
                    .child(
                        icon(icons::REFRESH)
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .child("Update computer")
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.confirm_computer_action(action, cx)),
                    )
                    .into_any_element(),
            );
        }
        if !picker || running {
            return out;
        }
        let list = {
            let state = self.state.read(cx);
            destinations(&state.devices, state.local_device_id.as_deref(), Utc::now())
        };
        for (index, destination) in list.into_iter().enumerate() {
            let available = destination.online && destination.supported;
            let tip = if !destination.supported {
                Some(if destination.device_id.is_none() {
                    "Hand off to macOS or Linux"
                } else {
                    "Update Zuse on this device to hand off"
                })
            } else if !destination.online {
                Some("Offline")
            } else {
                None
            };
            let id = SharedString::from(format!("handoff-device-{index}"));
            let local = destination.device_id.is_none();
            out.push(
                popover::menu_row(theme, false, id.clone())
                    .id(id)
                    .role(gpui::Role::Button)
                    .pl(px(30.))
                    .text_size(crate::typography::text_xs())
                    .opacity(if available { 1. } else { 0.45 })
                    .when_some(tip, |row, tip| row.tip(tip))
                    .child(div().flex_none().size(px(6.)).rounded_full().bg(
                        if destination.online {
                            Tone::Running.color(theme)
                        } else {
                            Tone::Idle.color(theme)
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(destination.name.clone()),
                    )
                    .when(local, |row| {
                        row.child(div().text_color(theme.text_muted).child("This computer"))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.start_handoff(destination.clone(), cx)
                    }))
                    .into_any_element(),
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(
        id: &str,
        name: &str,
        platform: &str,
        seen: Option<DateTime<Utc>>,
        caps: &[&str],
    ) -> zuse_protocol::Device {
        serde_json::from_value(json!({
            "id": id, "name": name, "platform": platform,
            "lastSeenAt": seen, "capabilities": caps,
        }))
        .unwrap()
    }

    #[test]
    fn this_computer_comes_first_then_online_macos_and_linux_devices() {
        let now = Utc::now();
        let cap = zuse_protocol::capabilities::CLOUD_HANDOFF_DESTINATION_V1;
        let devices = vec![
            device("me", "Studio", "macos", Some(now), &[cap]),
            device(
                "old",
                "Attic",
                "linux",
                Some(now - chrono::Duration::days(3)),
                &[cap],
            ),
            device("box", "Build box", "linux", Some(now), &[cap]),
            device("pc", "Gaming PC", "windows", Some(now), &[cap]),
            device("stale", "Laptop", "macos", Some(now), &[]),
        ];
        let list = destinations(&devices, Some("me"), now);
        let names: Vec<_> = list.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Studio", "Build box", "Laptop", "Attic"]);
        assert_eq!(list[0].device_id, None);
        assert!(list[1].online && list[1].supported);
        assert!(!list[2].supported, "an engine without the capability");
        assert!(!list[3].online);
    }

    #[test]
    fn steps_and_a_finished_move_read_as_short_labels() {
        assert_eq!(stage_label(MoveStage::Uploading), "Uploading…");
        assert_eq!(
            moved_to(&json!({"state":"completed","destinationName":"Build box"})).as_deref(),
            Some("Moved to Build box")
        );
        assert!(moved_to(&json!({"state":"failed"})).is_none());
        assert!(moved_to(&Value::Null).is_none());
    }
}
