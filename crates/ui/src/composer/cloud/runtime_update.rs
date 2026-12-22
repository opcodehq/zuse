//! Update computer: recreate a cloud chat's computer onto the newest base and
//! follow it to ready. Messages sent meanwhile wait in the server's queue
//! (see [`super::waiting`]), which sends them once the computer is up.
use super::*;
use crate::composer::tray::TrayPill;

const RECREATION_POLL: Duration = Duration::from_secs(2);
const RECREATION_LIMIT: Duration = Duration::from_secs(30 * 60);
pub(super) const UPDATING: &str = "Updating computer…";
pub(super) const RESTART_NOTE: &str = "This restarts the computer; your files and chats are kept.";

#[derive(Clone, Debug, PartialEq)]
pub(in crate::composer) enum Phase {
    Recreating {
        operation: Option<String>,
        since: Instant,
    },
    /// Update computer didn't finish: why.
    Failed(String),
}

#[derive(Default)]
pub(in crate::composer) struct State {
    pub(in crate::composer) phase: Option<Phase>,
    work: Option<Task<()>>,
}

impl Composer {
    fn recreation_failed(&mut self, reason: String, cx: &mut Context<Self>) {
        self.cloud.runtime.work = None;
        self.cloud.runtime.phase = Some(Phase::Failed(reason));
        cx.notify();
    }
    /// Update computer, for the messages the server's queue holds for it.
    pub(in crate::composer) fn update_cloud_computer(&mut self, cx: &mut Context<Self>) {
        if self.cloud_queue_needs_update_computer(cx) {
            self.start_cloud_computer_update(cx);
        }
    }
    /// Recreate this chat's computer onto the newest base and follow it to
    /// ready; the server then sends what waits for it. Also what the computer
    /// menu's Update computer runs. False when there is no cloud task or an
    /// update is already running.
    pub(crate) fn start_cloud_computer_update(&mut self, cx: &mut Context<Self>) -> bool {
        if matches!(self.cloud.runtime.phase, Some(Phase::Recreating { .. })) {
            return false;
        }
        let Some(task) = self.cloud.native.as_ref() else {
            return false;
        };
        let target = task.target.clone();
        let since = cx.background_executor().now();
        self.failure = None;
        self.cloud.runtime.phase = Some(Phase::Recreating {
            operation: None,
            since,
        });
        let scope = json!({"workspaceId":target.workspace,"expectedAccountId":target.subject,
            "expectedOrganizationId":target.organization});
        let mut start = scope.clone();
        start["action"] = json!("start");
        start["idempotencyKey"] = json!(uuid::Uuid::new_v4().to_string());
        start["targetRelease"] = json!("latest");
        self.cloud.runtime.work = Some(cx.spawn(async move |this, cx| {
            let result = target
                .controller
                .client()
                .call_scoped(methods::CLOUD_COMPUTER_RECREATION, start)
                .await;
            let operation = match result {
                Ok(value)
                    if value["accountId"] == target.subject
                        && value["organizationId"].as_str() == target.organization.as_deref()
                        && value["workspaceId"] == target.workspace
                        && value["computerRecreation"]["operationId"].is_string() =>
                {
                    let recreation = value["computerRecreation"].clone();
                    let operation = recreation["operationId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let _ = this.update(cx, |this, cx| {
                        if let Some(Phase::Recreating {
                            operation: current, ..
                        }) = &mut this.cloud.runtime.phase
                        {
                            *current = Some(operation.clone());
                        }
                        cx.emit(ComposerEvent::CloudComputerRecreating { recreation });
                        cx.notify();
                    });
                    operation
                }
                Ok(_) => {
                    let _ = this.update(cx, |this, cx| {
                        this.recreation_failed("the server didn't confirm it.".into(), cx)
                    });
                    return;
                }
                Err(error) => {
                    let _ =
                        this.update(cx, |this, cx| this.recreation_failed(error.to_string(), cx));
                    return;
                }
            };
            let mut status = scope;
            status["action"] = json!("status");
            status["operationId"] = json!(operation);
            loop {
                cx.background_executor().timer(RECREATION_POLL).await;
                let result = target
                    .controller
                    .client()
                    .call_scoped(methods::CLOUD_COMPUTER_RECREATION, status.clone())
                    .await;
                let state = match &result {
                    Ok(value)
                        if value["accountId"] == target.subject
                            && value["workspaceId"] == target.workspace =>
                    {
                        value["computerRecreation"]["state"]
                            .as_str()
                            .map(str::to_owned)
                    }
                    _ => None,
                };
                let expired =
                    cx.background_executor().now().duration_since(since) >= RECREATION_LIMIT;
                let done = this.update(cx, |this, cx| match state.as_deref() {
                    Some("ready") => {
                        this.cloud.runtime = Default::default();
                        cx.notify();
                        true
                    }
                    Some("attention-required" | "cancelled") => {
                        this.recreation_failed("the computer needs attention.".into(), cx);
                        true
                    }
                    _ if expired => {
                        this.recreation_failed("it is taking too long.".into(), cx);
                        true
                    }
                    _ => false,
                });
                if done.unwrap_or(true) {
                    return;
                }
            }
        }));
        cx.notify();
        true
    }
    /// Whether Update computer from here is still following a recreation.
    pub(crate) fn cloud_computer_recreating(&self) -> bool {
        matches!(self.cloud.runtime.phase, Some(Phase::Recreating { .. }))
    }
    /// The conversation's computer is updating (`Some(step)`) or not: the
    /// status above the composer says where it is.
    pub(crate) fn set_cloud_computer_update_step(
        &mut self,
        step: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        if self.cloud.update_step != step {
            self.cloud.update_step = step;
            cx.notify();
        }
    }
    #[cfg(test)]
    pub(crate) fn cloud_computer_update_step(&self) -> Option<&'static str> {
        self.cloud.update_step
    }
    pub(in crate::composer) fn cloud_runtime_update_row(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<TrayPill> {
        // Updating, whoever started it: where it is.
        if let Some(step) = self.cloud.update_step
            && !self.cloud_queue_needs_update_computer(cx)
            && self.cloud.waiting_copy.is_none()
        {
            return Some(
                TrayPill::new("cloud-computer-updating", UPDATING)
                    .subtitle(step)
                    .icon_element(crate::loaders::mini_mono_spinner(
                        "cloud-computer-updating-spinner",
                        2.,
                        theme.text_muted,
                        cx.entity_id(),
                        cx,
                    )),
            );
        }
        // The server's queue says what it waits for.
        self.cloud_queue_waiting_row(theme, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_chat::Chat;
    use super::*;

    fn recreation(state: &str) -> Value {
        json!({"accountId":"owner","organizationId":null,"workspaceId":"task",
            "computerRecreation":{"operationId":"op","state":state}})
    }
    /// A chat whose queued messages need Update computer, which was pressed.
    fn updating(cx: &mut gpui::TestAppContext) -> (Chat, Value) {
        let mut chat = Chat::new(cx);
        chat.state.update(cx, |state, _| {
            state.apply_queue(vec![zuse_doc::QueuedMessage {
                id: "waits".into(),
                text: "Fix the build".into(),
                attachments: vec![],
                hold_for_turn_end: true,
                issued_by: "cloud-authority".into(),
                issued_at: 0,
                edited_at: None,
                delivery_gate: None,
            }]);
            state.cloud_queue_error = Some((
                "session".into(),
                zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATE_UNAVAILABLE.into(),
            ));
        });
        chat.composer
            .update(cx, |c, cx| c.update_cloud_computer(cx));
        let start = chat.next(cx).expect("recreation is requested");
        assert_eq!(start["method"], methods::CLOUD_COMPUTER_RECREATION);
        (chat, start)
    }

    #[gpui::test]
    fn update_computer_recreates_onto_the_latest_base_and_follows_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let (mut chat, start) = updating(cx);
        assert_eq!(start["params"]["action"], "start");
        assert_eq!(start["params"]["targetRelease"], "latest");
        assert_eq!(start["params"]["workspaceId"], "task");
        assert!(uuid::Uuid::parse_str(start["params"]["idempotencyKey"].as_str().unwrap()).is_ok());
        let events = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = events.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&chat.composer, move |_, event, _| {
                if matches!(event, ComposerEvent::CloudComputerRecreating { .. }) {
                    seen.set(seen.get() + 1);
                }
            })
        });
        chat.answer(&start, recreation("quiescing"), cx);
        assert_eq!(events.get(), 1, "the conversation follows the recreation");
        for state in ["restoring", "ready"] {
            assert!(
                chat.composer
                    .read_with(cx, |c, _| c.cloud_computer_recreating())
            );
            chat.wait(RECREATION_POLL, cx);
            let check = chat.next(cx).expect("followed until ready");
            assert_eq!(check["params"]["action"], "status");
            assert_eq!(check["params"]["operationId"], "op");
            chat.answer(&check, recreation(state), cx);
        }
        chat.wait(RECREATION_POLL * 3, cx);
        assert!(chat.next(cx).is_none());
        chat.composer
            .read_with(cx, |c, _| assert!(c.cloud.runtime.phase.is_none()));
    }

    #[gpui::test]
    fn an_update_that_fails_offers_update_computer_again(cx: &mut gpui::TestAppContext) {
        let (mut chat, start) = updating(cx);
        chat.answer(&start, recreation("quiescing"), cx);
        chat.wait(RECREATION_POLL, cx);
        let check = chat.next(cx).expect("followed");
        chat.answer(&check, recreation("attention-required"), cx);
        chat.composer.read_with(cx, |c, cx| {
            assert!(matches!(c.cloud.runtime.phase, Some(Phase::Failed(_))));
            assert!(c.cloud_queue_needs_update_computer(cx));
        });
    }
}
