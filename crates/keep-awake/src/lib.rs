//! Stops this computer from going to sleep by itself while a [`Hold`] exists.
//! The screen may still turn off, and a person can still put the computer to
//! sleep: closing the lid, the power button and the Sleep menu all work.
//!
//! Every system ends the hold when this process ends, however it ends, so a
//! crash never leaves a computer awake.
//!
//! The calls may block for a moment. Make them off the async threads.

#[cfg(any(target_os = "linux", all(windows, test)))]
mod child;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
#[path = "other.rs"]
mod system;
#[cfg(any(target_os = "linux", all(windows, test)))]
mod wsl;

/// Who holds the computer awake, as the system's own tools list it.
const NAME: &str = "Zuse";
const REASON: &str = "Agents are working";

/// Keeps the computer awake until it is dropped.
#[derive(Debug)]
pub struct Hold(system::Hold);

impl Hold {
    /// Whether the system still honours it.
    pub fn active(&mut self) -> bool {
        self.0.active()
    }
}

/// Why the system did not grant a [`Hold`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The system offers it, but not to this process. On Linux, one that runs
    /// without a login session.
    NotAllowed,
    /// The system does not offer it, or its answer made no sense.
    Unavailable(String),
}

/// Keep the computer awake from now on.
pub fn hold() -> Result<Hold, Refused> {
    system::hold().map(Hold)
}

/// Whether the computer runs on its battery now. A computer without one, or
/// that doesn't say, is plugged in.
pub fn on_battery() -> bool {
    system::on_battery()
}
