//! New-chat destinations backed by independent authenticated engines.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComputerChoice {
    pub key: String,
    pub device_id: String,
    pub label: String,
    pub online: bool,
    /// It goes offline now and then; never picked on its own.
    pub often_offline: bool,
    /// Reached over an SSH tunnel this app keeps.
    pub ssh: bool,
    /// The projects it holds, by repository identity
    /// (`remote_workspaces::shared_project_key`).
    pub projects: Vec<String>,
    /// Each of `projects` with the name it shows, for the project picker.
    pub project_names: Vec<(String, String)>,
}

/// A shared project key only identifies existing checkouts. A Cloud or
/// missing repository also carries the endpoint needed on a new computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ComputerProject {
    None,
    Shared(String),
    Repository(crate::state::MissingRepository),
}

pub(crate) struct ComputerPicked(pub String, pub ComputerProject);
impl gpui::EventEmitter<ComputerPicked> for Pickers {}

impl Pickers {
    pub(crate) fn set_computers(&mut self, computers: Vec<ComputerChoice>, cx: &mut Context<Self>) {
        if self.computers != computers {
            self.computers = computers;
            cx.notify();
        }
    }

    pub(super) fn computer_label(&self, device: &str, fallback: &str, cx: &App) -> String {
        if let Some(computer) = self.computers.iter().find(|c| c.device_id == device) {
            computer.label.clone()
        } else if self.state.read(cx).local_device_id.as_deref() == Some(device) {
            "This computer".into()
        } else {
            fallback.into()
        }
    }

    pub(crate) fn computer_project(&self, cx: &App) -> ComputerProject {
        let state = self.state.read(cx);
        if state.cloud_project.is_some() || state.missing_repository.is_some() {
            return self
                .target_repository(cx)
                .map(ComputerProject::Repository)
                .unwrap_or(ComputerProject::None);
        }
        state
            .selected_space_row()
            .map(crate::shell::shared_project_key)
            .map(ComputerProject::Shared)
            .unwrap_or(ComputerProject::None)
    }

    /// A computer selection is explicit, so Cloud defaults cannot take over.
    pub(crate) fn select_computer_canvas(
        &mut self,
        project: ComputerProject,
        cx: &mut Context<Self>,
    ) {
        // The shell is applying a Run on choice. Routing by the destination
        // picker's own remembered computer here can bounce between canvases.
        let state = self.state.read(cx);
        let device = state.local_device_id.clone();
        let space = match project {
            ComputerProject::Repository(repository) => {
                return self.pick_repository(repository, device, cx);
            }
            ComputerProject::Shared(key) => state
                .spaces
                .iter()
                .find(|space| {
                    Some(&space.device_id) == device.as_ref()
                        && crate::shell::shared_project_key(space) == key
                })
                .map(|space| space.id.clone()),
            ComputerProject::None => None,
        };
        self.apply_canvas_project(space, device, cx);
    }
}
