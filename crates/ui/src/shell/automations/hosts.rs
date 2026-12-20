//! Where a project's automations live. Every computer that holds the project
//! (matched by repository, like the composer's Run on picker) keeps its own
//! automations in its own engine, so the page lists them all and sends each
//! call to the engine of the computer that owns the automation.
use super::*;
use crate::computers::{Health, LOCAL};
use crate::shell::remote_workspaces::shared_project_key;
use crate::state::EngineHandle;

/// A computer that can run the page's project's automations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct AutomationHost {
    /// [`LOCAL`] or the other computer's key.
    pub key: String,
    pub label: String,
    /// The project's space id on that computer.
    pub project: String,
    /// The device an RPC targets (`targetDeviceId`).
    pub device: String,
    pub online: bool,
}

impl Shell {
    /// This computer first, then every other computer holding the project.
    pub(in crate::shell) fn automation_hosts(&self, cx: &App) -> Vec<AutomationHost> {
        let Some((project, device)) = self.automations.project.clone() else {
            return Vec::new();
        };
        let state = self.state.read(cx);
        let local_device = state.local_device_id.clone();
        let label = if local_device.as_deref() == Some(device.as_str()) {
            "This computer".to_owned()
        } else {
            state
                .device_name(&device)
                .unwrap_or("Project computer")
                .to_owned()
        };
        let key = state.space_row(&project).map(shared_project_key);
        let mut hosts = vec![AutomationHost {
            key: LOCAL.into(),
            label,
            project: project.clone(),
            device: device.clone(),
            online: !state.computer_offline(),
        }];
        let Some(key) = key else {
            return hosts;
        };
        for source in self.computer_sources(cx) {
            if source.key == LOCAL {
                continue;
            }
            let remote = source.data.read(cx);
            let Some(remote_device) = remote.local_device_id.clone() else {
                continue;
            };
            // The project's own device is already reached through this engine.
            if remote_device == device {
                continue;
            }
            let Some(space) = remote
                .spaces
                .iter()
                .find(|s| s.device_id == remote_device && shared_project_key(s) == key)
            else {
                continue;
            };
            hosts.push(AutomationHost {
                key: source.key.clone(),
                label: source.label.clone(),
                project: space.id.clone(),
                device: remote_device,
                online: Health::of(remote) == Health::Connected,
            });
        }
        hosts
    }

    /// The host owning `project` (a space id); this computer when unknown.
    pub(in crate::shell) fn automation_host(&self, project: &str, cx: &App) -> AutomationHost {
        let hosts = self.automation_hosts(cx);
        // An Intern's own automation has no project: it lives where the Intern does.
        if let Some(intern) = a::scoped_intern(project)
            && let Some(home) = self.intern_home(intern, cx)
            && let Some(host) = hosts.iter().find(|h| h.device == home)
        {
            return AutomationHost {
                project: project.to_owned(),
                ..host.clone()
            };
        }
        hosts
            .iter()
            .find(|h| h.project == project)
            .or_else(|| hosts.first())
            .cloned()
            .unwrap_or_else(|| AutomationHost {
                key: LOCAL.into(),
                label: "This computer".into(),
                project: project.to_owned(),
                device: self
                    .state
                    .read(cx)
                    .space_row(project)
                    .map(|s| s.device_id.clone())
                    .unwrap_or_default(),
                online: true,
            })
    }

    /// The device an Intern on any connected computer lives on.
    fn intern_home(&self, id: &str, cx: &App) -> Option<String> {
        let home = |state: &crate::state::AppState| {
            state
                .interns
                .iter()
                .find(|z| z.id == id)
                .map(|z| z.config.home_device_id.clone())
        };
        home(self.state.read(cx)).or_else(|| {
            self.computer_sources(cx)
                .iter()
                .find_map(|source| home(source.data.read(cx)))
        })
    }

    /// The engine that answers for `host`.
    pub(in crate::shell) fn automation_engine(&self, host: &str, cx: &App) -> Option<EngineHandle> {
        if host == LOCAL {
            return self.state.read(cx).engine().cloned();
        }
        self.computer_sources(cx)
            .into_iter()
            .find(|source| source.key == host)?
            .data
            .read(cx)
            .engine()
            .cloned()
    }

    /// Open an automation's chat on the computer that ran it.
    pub(in crate::shell) fn open_automation_chat(
        &mut self,
        project: &str,
        chat: String,
        cx: &mut Context<Self>,
    ) {
        let host = self.automation_host(project, cx);
        if host.key == LOCAL {
            self.open_chat(chat, cx);
            return;
        }
        let Some(index) = self
            .computers
            .remote()
            .iter()
            .position(|workspace| workspace.key == host.key)
        else {
            crate::toast::error(cx, format!("Connect to {} to open this chat.", host.label));
            return;
        };
        let key = self.computers.remote()[index].key.clone();
        if self.front_computer(&key, cx) {
            self.open_chat(chat, cx);
        }
        cx.notify();
    }
}
