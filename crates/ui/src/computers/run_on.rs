//! Which computer a new chat runs on (the composer's "Run on" picker).
//!
//! The default is the computer last used for the project. A project that is
//! on one computer has nothing to choose. An offline default stays the
//! default and says so; it is never swapped for another computer silently.
//! Without a last-used computer, one that is often offline (a laptop) is
//! picked only when no other computer can take the chat.

/// A computer that can take a new chat for the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    /// Its key in [`super::Computers`].
    pub key: String,
    /// Its verified device id, when known.
    pub device: Option<String>,
    pub online: bool,
    /// It has gone offline before (see [`super::ComputerConnection::often_offline`]).
    pub often_offline: bool,
}

impl Candidate {
    fn is(&self, id: &str) -> bool {
        self.key == id || self.device.as_deref() == Some(id)
    }
}

/// Where a new chat goes and what the picker shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunOn {
    /// The chosen computer's key.
    pub key: String,
    /// It is offline: the picker says so and the composer keeps the draft.
    pub offline: bool,
    /// More than one computer can take the chat, so the picker offers them.
    pub choice: bool,
}

/// The computer a new chat for a project defaults to. `candidates` are the
/// computers holding the project, this computer first; `last_used` is the
/// key or device id last used for it. `None` when no computer holds it.
pub(crate) fn default_for(candidates: &[Candidate], last_used: Option<&str>) -> Option<RunOn> {
    let remembered = last_used.and_then(|id| candidates.iter().find(|c| c.is(id)));
    let chosen = remembered.or_else(|| {
        // Prefer one that can take the chat now and stays up, then any that
        // is up, then one that usually is.
        candidates
            .iter()
            .find(|c| c.online && !c.often_offline)
            .or_else(|| candidates.iter().find(|c| c.online))
            .or_else(|| candidates.iter().find(|c| !c.often_offline))
            .or_else(|| candidates.first())
    })?;
    Some(RunOn {
        key: chosen.key.clone(),
        offline: !chosen.online,
        choice: candidates.len() > 1,
    })
}

/// What the picker says about its computer: nothing while it is online.
/// A computer's glyph by what kind it is, when its platform says: a laptop
/// for a Mac, a server for Linux, else a monitor.
pub(crate) fn device_icon(platform: Option<&str>) -> &'static str {
    match platform {
        Some("macos") => crate::icons::LAPTOP,
        Some("linux") => crate::icons::REMOTE_SERVER,
        _ => crate::icons::DITHER_MONITOR,
    }
}

/// A computer's label inside a sentence: "this computer" is not a name.
pub(crate) fn mid_sentence(label: &str) -> std::borrow::Cow<'_, str> {
    if label == "This computer" {
        "this computer".into()
    } else {
        label.into()
    }
}

pub(crate) fn offline_note(label: &str) -> String {
    format!("{label} is offline")
}

/// The note under an offline computer's composer.
pub(crate) const KEEPS_DRAFT: &str = "What you write here stays and sends once it is back";

#[cfg(test)]
mod tests {
    use super::*;

    fn computer(key: &str, online: bool, often_offline: bool) -> Candidate {
        Candidate {
            key: key.into(),
            device: Some(format!("{key}-device")),
            online,
            often_offline,
        }
    }

    #[test]
    fn the_last_used_computer_is_the_default() {
        let candidates = [
            computer("local", true, false),
            computer("desk", true, false),
        ];
        let run_on = default_for(&candidates, Some("desk")).unwrap();
        assert_eq!(run_on.key, "desk");
        assert!(run_on.choice);
        assert!(!run_on.offline);
        // Remembered by device id as well as by key.
        assert_eq!(
            default_for(&candidates, Some("desk-device")).unwrap().key,
            "desk"
        );
    }

    #[test]
    fn a_project_on_one_computer_has_no_choice() {
        let run_on = default_for(&[computer("desk", true, false)], Some("gone")).unwrap();
        assert_eq!(run_on.key, "desk");
        assert!(!run_on.choice);
        assert_eq!(default_for(&[], None), None);
    }

    #[test]
    fn an_offline_default_says_so_and_is_never_swapped() {
        let candidates = [
            computer("local", true, false),
            computer("laptop", false, true),
        ];
        let run_on = default_for(&candidates, Some("laptop")).unwrap();
        assert_eq!(run_on.key, "laptop", "no silent swap to this computer");
        assert!(run_on.offline);
        assert_eq!(offline_note("Laptop"), "Laptop is offline");
    }

    #[test]
    fn an_often_offline_computer_is_not_picked_when_another_can_take_it() {
        let laptop_first = [
            computer("laptop", true, true),
            computer("server", true, false),
        ];
        assert_eq!(default_for(&laptop_first, None).unwrap().key, "server");
        // The steady computer is down right now: the laptop that is up takes it.
        let server_down = [
            computer("laptop", true, true),
            computer("server", false, false),
        ];
        assert_eq!(default_for(&server_down, None).unwrap().key, "laptop");
        // Nothing is up: the one that usually is, shown as offline.
        let all_down = [
            computer("laptop", false, true),
            computer("server", false, false),
        ];
        let run_on = default_for(&all_down, None).unwrap();
        assert_eq!(run_on.key, "server");
        assert!(run_on.offline);
        // A remembered laptop is still the user's own choice.
        assert_eq!(
            default_for(&laptop_first, Some("laptop")).unwrap().key,
            "laptop"
        );
    }
}
