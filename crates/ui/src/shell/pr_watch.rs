//! One failure transition produces one attention notification, regardless of
//! which chat is selected. Initial snapshots seed silently; repeated reconnect snapshots stay silent.
//! Each host also gets the auto-fix, branch and pull request defaults chosen
//! in Settings.
use super::*;
use zuse_protocol::pr_watch::{PrWatchDefaults, PrWatchStatus};
use zuse_protocol::pull_request_settings::GitDefaults;

#[derive(Default)]
pub(super) struct DeviceWatch {
    task: Option<Task<()>>,
    notifications: zuse_protocol::pr_watch::PrWatchNotificationState,
    /// The defaults this host last confirmed, and the push in progress.
    defaults: Option<PrWatchDefaults>,
    defaults_task: Option<(PrWatchDefaults, Task<()>)>,
    /// The same for branches and pull requests.
    git_defaults: Option<GitDefaults>,
    git_defaults_task: Option<(GitDefaults, Task<()>)>,
}

impl Shell {
    pub(super) fn refresh_pr_watches(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if !matches!(state.connection, ConnectionStatus::Ready) {
            self.pr_watch_devices.clear();
            return;
        }
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        let devices: std::collections::HashSet<_> = state
            .devices
            .iter()
            .map(|d| d.id.clone())
            .chain(std::iter::once(engine.engine_info().device_id.clone()))
            .filter(|id| {
                state.device_supports(id, zuse_protocol::capabilities::PR_WATCH_V1)
                    && state.device_online(id, Utc::now())
            })
            .collect();
        let takes_defaults: std::collections::HashSet<_> = devices
            .iter()
            .filter(|id| {
                state.device_supports(id, zuse_protocol::capabilities::PR_WATCH_DEFAULTS_V1)
            })
            .cloned()
            .collect();
        let takes_git_defaults: std::collections::HashSet<_> = devices
            .iter()
            .filter(|id| state.device_supports(id, zuse_protocol::capabilities::GIT_DEFAULTS_V1))
            .cloned()
            .collect();
        let settings = crate::settings::current(cx);
        let git = settings.pull_requests.git_defaults();
        let defaults = PrWatchDefaults {
            auto_fix: settings.pr_auto_fix,
            review_bots: settings.pull_requests.auto_fix_bots(),
        };
        self.pr_watch_devices.retain(|id, _| devices.contains(id));
        for device in devices {
            let entry = self.pr_watch_devices.entry(device.clone()).or_default();
            if takes_defaults.contains(&device)
                && entry.defaults.as_ref() != Some(&defaults)
                && entry
                    .defaults_task
                    .as_ref()
                    .is_none_or(|(pushing, _)| *pushing != defaults)
            {
                entry.defaults_task = Some((
                    defaults.clone(),
                    Self::push_pr_watch_defaults(
                        engine.clone(),
                        device.clone(),
                        defaults.clone(),
                        cx,
                    ),
                ));
            }
            if takes_git_defaults.contains(&device)
                && entry.git_defaults.as_ref() != Some(&git)
                && entry
                    .git_defaults_task
                    .as_ref()
                    .is_none_or(|(sent, _)| *sent != git)
            {
                entry.git_defaults_task = Some((
                    git.clone(),
                    Self::push_git_defaults(engine.clone(), device.clone(), git.clone(), cx),
                ));
            }
            if entry.task.is_some() {
                continue;
            }
            let engine = engine.clone();
            entry.task = Some(cx.spawn(async move |this, cx| {
                let mut delay = 1;
                loop {
                    if let Ok(mut stream) = engine
                        .client()
                        .subscribe_checked(
                            methods::WATCH_PR_WATCHES,
                            serde_json::json!({"targetDeviceId": device}),
                        )
                        .await
                    {
                        while let Some(value) = stream.recv().await {
                            let Ok(statuses) = serde_json::from_value::<Vec<PrWatchStatus>>(value)
                            else {
                                break;
                            };
                            if this
                                .update(cx, |shell, cx| {
                                    shell.notify_pr_failures(&device, statuses, cx)
                                })
                                .is_err()
                            {
                                return;
                            }
                            delay = 1;
                        }
                    }
                    cx.background_executor()
                        .timer(Duration::from_secs(delay))
                        .await;
                    delay = (delay * 2).min(60);
                }
            }));
        }
    }

    fn push_git_defaults(
        engine: crate::state::EngineHandle,
        device: String,
        defaults: GitDefaults,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut params = serde_json::to_value(&defaults).unwrap();
            params["targetDeviceId"] = device.clone().into();
            let result = engine
                .client()
                .call(methods::SET_GIT_DEFAULTS, params)
                .await;
            if let Err(error) = &result {
                tracing::debug!(%error, device, "Git defaults not applied");
            }
            let _ = this.update(cx, |shell, _| {
                let Some(entry) = shell.pr_watch_devices.get_mut(&device) else {
                    return;
                };
                if entry
                    .git_defaults_task
                    .as_ref()
                    .is_some_and(|(sent, _)| *sent == defaults)
                {
                    // A failed push retries with the next refresh.
                    entry.git_defaults_task = None;
                    if result.is_ok() {
                        entry.git_defaults = Some(defaults);
                    }
                }
            });
        })
    }

    fn push_pr_watch_defaults(
        engine: crate::state::EngineHandle,
        device: String,
        defaults: PrWatchDefaults,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut params = serde_json::to_value(&defaults).unwrap();
            params["targetDeviceId"] = device.clone().into();
            let result = engine
                .client()
                .call(methods::SET_PR_WATCH_DEFAULTS, params)
                .await;
            if let Err(error) = &result {
                tracing::debug!(%error, device, "auto-fix default not applied");
            }
            let _ = this.update(cx, |shell, _| {
                let Some(entry) = shell.pr_watch_devices.get_mut(&device) else {
                    return;
                };
                if entry
                    .defaults_task
                    .as_ref()
                    .is_some_and(|(pushed, _)| *pushed == defaults)
                {
                    // A failed push retries with the next refresh.
                    entry.defaults_task = None;
                    if result.is_ok() {
                        entry.defaults = Some(defaults);
                    }
                }
            });
        })
    }

    fn notify_pr_failures(
        &mut self,
        device: &str,
        statuses: Vec<PrWatchStatus>,
        cx: &mut Context<Self>,
    ) {
        let Some(watch) = self.pr_watch_devices.get_mut(device) else {
            return;
        };
        // Consumed either way, so a quiet thread's failures never replay
        // when it returns.
        let failures = watch.notifications.consume(statuses);
        for status in failures {
            if !self
                .state
                .read(cx)
                .attention_alerts(&status.chat_id, Utc::now())
            {
                continue;
            }
            let chats = &self.state.read(cx).chats;
            let title = chats
                .iter()
                .find(|c| c.id == status.chat_id)
                .and_then(|c| c.title.as_deref())
                .unwrap_or("Pull request CI failed");
            let body = if status.auto_fix {
                "CI failed. Auto-fix will investigate when the chat is idle."
            } else {
                "CI failed. Open the pull request to inspect the checks."
            };
            self.alerts.alert(
                crate::sound::Sound::Attention,
                (title, body),
                Some(&status.chat_id),
                &self.settings,
                cx,
            );
        }
    }
}
