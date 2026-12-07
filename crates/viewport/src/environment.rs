//! Client-local environment never changes engine ownership or call lifetime.
use super::*;
use zuse_protocol::presentation::motion;

pub(super) struct Environment {
    system_reduced: bool,
    pub visible: bool,
    focused: bool,
}
impl Default for Environment {
    fn default() -> Self {
        Self {
            system_reduced: false,
            visible: true,
            focused: true,
        }
    }
}
impl WorkspaceView {
    pub(super) fn receive_environment(&mut self, frame: &Value, cx: &mut Context<Self>) -> bool {
        let Some(value) = frame.get("environment") else {
            return false;
        };
        let (Some(reduced), Some(visible), Some(focused)) = (
            value["reduced"].as_bool(),
            value["visible"].as_bool(),
            value["focused"].as_bool(),
        ) else {
            return true;
        };
        self.environment = Environment {
            system_reduced: reduced,
            visible,
            focused,
        };
        self.sync_motion(cx);
        cx.notify();
        true
    }
    pub(super) fn sync_motion(&self, cx: &mut App) {
        cx.set_reduce_motion(motion::resolve(
            self.preferences.reduce_motion,
            self.environment.system_reduced,
            self.preferences.pause_animations_in_background,
            self.environment.visible && self.environment.focused,
        ));
    }
}
