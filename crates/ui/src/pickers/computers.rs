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
    /// The projects it holds, by repository identity
    /// (`remote_workspaces::shared_project_key`).
    pub projects: Vec<String>,
    /// Each of `projects` with the name it shows, for the project picker.
    pub project_names: Vec<(String, String)>,
}

/// A new chat goes to computer `.0`; `.1` is the project (by repository
/// identity) picked there, when the pick named one this computer lacks.
pub(crate) struct ComputerPicked(pub String, pub Option<String>);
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

    /// A computer selection is explicit, so Cloud defaults cannot take over.
    pub(crate) fn select_computer_canvas(&mut self, space: Option<String>, cx: &mut Context<Self>) {
        match space {
            Some(space) => self.pick_space(space, cx),
            None => self.pick_no_project(cx),
        }
        let device = self.state.read(cx).local_device_id.clone();
        if let Some(device) = device {
            self.state
                .update(cx, |state, cx| state.select_device(device, cx));
            self.remember_target(cx);
        }
    }
}
