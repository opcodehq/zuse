//! The composer as the desktop release gate (`crate::shell::release_gate`)
//! reads and drives it: the notice its tray shows, and files attached the
//! way a person attaches them.
use super::*;

impl Composer {
    /// The send notice the tray shows for this draft, titled as it is
    /// painted ("Couldn't send", "Chat choices unavailable", …), or `None`.
    pub(crate) fn gate_notice(&self, cx: &App) -> Option<String> {
        let message = self.visible_failure()?;
        let message = message.as_ref();
        let title = if message == "Engine not connected" {
            return Some(message.to_owned());
        } else if tray::is_configuration_notice(
            message,
            self.failure_key.as_deref(),
            self.state.read(cx).configuration_notice().as_ref(),
        ) {
            return Some(format!("Chat choices unavailable: {message}"));
        } else {
            "Couldn't send"
        };
        Some(format!("{title}: {}", tray::send_failure_detail(message)))
    }

    /// What the row about a message that ended badly says.
    pub(crate) fn gate_outcome(&self) -> Option<String> {
        self.cloud_outcome_title().map(str::to_owned)
    }

    /// What is said under the older message `id` that ended badly.
    pub(crate) fn gate_said_under(&self, id: &str, cx: &App) -> Option<String> {
        let note = self.state.read(cx).message_notes.get(id)?;
        note.failed.as_ref().map(|failed| failed.said.clone())
    }

    /// The failed turn the tray offers to retry: its message as shown.
    pub(crate) fn gate_failed_turn(&self, cx: &App) -> Option<String> {
        let (_, message) = tray::latest_transcript_error(&self.state.read(cx).transcript)?;
        (!self.run_live(cx)).then_some(message)
    }

    /// Attach `paths` as the paperclip and a drop do.
    pub(crate) fn gate_attach(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.add_paths(paths, cx);
    }

    /// The files on this draft, by name, once staging has finished; `None`
    /// while a file is still being read.
    pub(crate) fn gate_attached(&self) -> Option<Vec<String>> {
        (self.staging_in_flight == 0)
            .then(|| self.staged().iter().map(|file| file.name.clone()).collect())
    }

    /// The draft's text as typed.
    pub(crate) fn gate_type(&mut self, text: &str, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_text(text.to_owned(), cx));
    }

    /// Type `text` and press the force-submit chord (Cmd/Ctrl+Enter), which
    /// steers it into a running turn instead of queueing it behind.
    pub(crate) fn gate_steer(&mut self, text: &str, cx: &mut Context<Self>) {
        self.gate_type(text, cx);
        self.submit_with(SubmitIntent::Steer, cx);
    }
}
