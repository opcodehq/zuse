use super::tray::{TrayPill, TrayTone, tray_primary_action, tray_quiet_action, tray_text_action};
use super::*;
use zuse_protocol::project_creation::*;

impl Composer {
    /// The selected project's creation state as a tray row: what is
    /// happening and the one next action, like the composer's other notices.
    pub(super) fn project_creation_row(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<TrayPill> {
        let state = self.state.read(cx);
        if let Some(repository) = &state.missing_repository {
            let name =
                zuse_protocol::presentation::repository_owner_and_name(&repository.clone_url)?;
            let device = state.effective_device_id();
            let here = crate::computers::is_this_computer(self.state.entity_id(), cx)
                && device == state.local_device_id;
            let computer = if here {
                "this computer"
            } else {
                device
                    .as_deref()
                    .and_then(|id| state.device_name(id))
                    .unwrap_or("the selected computer")
            };
            let pill = TrayPill::new(
                "composer-missing-project",
                format!("{name} isn’t on {computer}"),
            )
            .tone(TrayTone::Warning)
            .glyph(crate::icons::DANGER_TRIANGLE);
            // On this computer a folder may already hold it, or be where it
            // should go: that's the main action, with Clone (to the default
            // location) beside it. Elsewhere Clone is the only way.
            let clone = |primary: bool| {
                let action = if primary {
                    tray_primary_action("composer-clone-project", "Clone", theme)
                } else {
                    tray_quiet_action("composer-clone-project", "Clone", theme)
                };
                action.on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(crate::shell::CloneMissingProject), cx)
                })
            };
            if !here {
                return Some(pill.action(clone(true)));
            }
            return Some(
                pill.action(clone(false)).action(
                    tray_primary_action("composer-missing-project-folder", "Choose folder", theme)
                        .on_click(|_, window, cx| {
                            window.dispatch_action(
                                Box::new(crate::shell::ChooseMissingProjectFolder),
                                cx,
                            )
                        }),
                ),
            );
        }
        let op = self.state.read(cx).selected_project_creation()?.clone();
        if op.status == ProjectCreationStatus::Ready
            && op.publish_error.is_none()
            && op.warning.is_none()
        {
            return None;
        }
        let name = &op.request.name;
        let running = op.status == ProjectCreationStatus::Running;
        let (tone, title, subtitle) = match op.status {
            ProjectCreationStatus::Running => (
                TrayTone::Default,
                format!("Setting up {name}"),
                format!(
                    "{}{}",
                    op.stage,
                    op.percent.map(|p| format!(" {p}%")).unwrap_or_default()
                ),
            ),
            ProjectCreationStatus::Cancelled => (
                TrayTone::Default,
                format!("Setup of {name} was cancelled"),
                op.error.clone().unwrap_or_default(),
            ),
            ProjectCreationStatus::Interrupted => (
                TrayTone::Warning,
                format!("Setup of {name} was interrupted"),
                op.error.clone().unwrap_or_default(),
            ),
            ProjectCreationStatus::Failed => (
                TrayTone::Danger,
                format!("Couldn't create {name}"),
                op.error.clone().unwrap_or_default(),
            ),
            ProjectCreationStatus::Ready if op.publish_error.is_some() => (
                TrayTone::Warning,
                "Not published to GitHub".to_owned(),
                op.publish_error.clone().unwrap_or_default(),
            ),
            ProjectCreationStatus::Ready => (
                TrayTone::Warning,
                format!("{name} is ready"),
                op.warning.clone().unwrap_or_default(),
            ),
        };
        let mut pill = TrayPill::new("composer-project-creation", title).tone(tone);
        pill = if running {
            pill.icon_element(crate::loaders::retro_loader(
                "composer-project-spinner",
                12.0,
                theme.loader_glyph(),
            ))
        } else if tone == TrayTone::Danger {
            pill.glyph(crate::icons::DANGER_TRIANGLE)
        } else {
            pill.glyph(crate::icons::INFO_CIRCLE)
        };
        if !subtitle.is_empty() {
            pill = pill.subtitle(subtitle);
        }
        let retry = matches!(
            op.status,
            ProjectCreationStatus::Failed
                | ProjectCreationStatus::Cancelled
                | ProjectCreationStatus::Interrupted
        ) || op.publish_error.is_some();
        if !(running || retry) {
            return Some(pill);
        }
        let (label, method) = if running {
            ("Cancel", CANCEL)
        } else {
            ("Retry", RETRY)
        };
        Some(pill.action(
            tray_text_action("composer-project-action", label, None, theme).on_click(cx.listener(
                move |this, _, _, cx| {
                    let Some(engine) = this.state.read(cx).engine().cloned() else {
                        return;
                    };
                    let mut params = serde_json::json!({"id": op.id});
                    if this.state.read(cx).local_device_id.as_deref() != Some(op.device_id.as_str())
                    {
                        params["targetDeviceId"] = op.device_id.clone().into();
                    }
                    cx.spawn(async move |this, cx| {
                        let result = engine.client().call(method, params).await;
                        this.update(cx, |composer, cx| {
                            if let Err(error) = result {
                                composer.failure = Some(error.to_string().into());
                                composer.failure_key =
                                    composer.state.read(cx).selected_chat.clone();
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .detach();
                },
            )),
        ))
    }
}
