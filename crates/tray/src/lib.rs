//! Zuse's icon in the macOS menu bar, and in the tray on Windows and Linux.
//!
//! [`menu`] decides what the menu says, once for all of them. [`Tray`] shows it
//! as the system's own kind of menu and reports what the user does with it as
//! [`Event`]s. Neither knows about the app's windows.

use std::path::Path;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{self, UnboundedReceiver};
use futures::channel::oneshot;

#[cfg(any(not(target_os = "linux"), test))]
mod faces;
mod icons;
#[cfg(any(target_os = "macos", test))]
mod key_equivalent;
mod menu;
#[cfg_attr(target_os = "linux", path = "linux/mod.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod platform;

pub use menu::{
    Action, Appshots, Chat, ChatLink, Face, Intern, Item, Row, Shortcut, Snapshot, menu,
};

/// Something that happened to the tray.
pub enum Event {
    /// Whether the icon can now be seen. It is not said on macOS, where the
    /// menu bar always takes it and an app outlives its windows anyway.
    Shown(bool),
    /// The user picked a row, or clicked the icon to open Zuse.
    Picked(Action),
    /// Zuse was started again on the same data. macOS does this by itself.
    Launched(Launch),
}

/// How long a second start waits for the first one's answer.
const REPLY_TIME: Duration = Duration::from_secs(3);

/// A second start of Zuse, which waits to hear whether this process takes it
/// over. Dropping the launch lets the second one go on by itself.
pub struct Launch {
    /// The link it was started with.
    pub url: Option<String>,
    accept: oneshot::Sender<()>,
    came: Instant,
}

impl Launch {
    /// Ends the second process, for this one to open a window in its place.
    /// False if it has waited so long that it may go on by itself.
    pub fn accept(self) -> bool {
        // The other half is for the answer to get there.
        self.came.elapsed() < REPLY_TIME / 2 && self.accept.send(()).is_ok()
    }
}

/// The icon and its menu, for as long as this is kept.
pub struct Tray {
    platform: platform::Tray,
    menu: Vec<Item>,
}

impl Tray {
    /// Puts the icon up for the Zuse that runs on `data_dir`, on Linux together
    /// with its first menu. Two processes on the same data share one icon, which
    /// the later one gets when the earlier one ends. Call this on the main
    /// thread.
    pub fn start(data_dir: &Path) -> (Self, UnboundedReceiver<Event>) {
        let (events, received) = mpsc::unbounded();
        let tray = Self {
            platform: platform::Tray::start(data_dir, events),
            menu: Vec::new(),
        };
        (tray, received)
    }

    /// Shows `menu` from now on. It costs nothing while the menu stays the same.
    pub fn show(&mut self, menu: Vec<Item>) {
        if menu != self.menu {
            self.platform.show(menu.clone());
            self.menu = menu;
        }
    }

    /// Shows a notification that comes from the icon.
    #[cfg(windows)]
    pub fn notify(&self, title: &str, body: &str) {
        self.platform.notify(title, body);
    }
}

/// Asks a Zuse that already runs on `data_dir` to open a window, on `url` if
/// there is one. True when it does, which leaves this process nothing to do.
#[cfg(not(target_os = "macos"))]
pub fn hand_over(data_dir: &Path, url: Option<&str>) -> bool {
    platform::hand_over(data_dir, url.unwrap_or_default())
}

/// Passes on a start of Zuse that `url` came with, empty for none, and resolves
/// to whether the app takes it over.
#[cfg(not(target_os = "macos"))]
fn launched(
    events: &mpsc::UnboundedSender<Event>,
    url: String,
) -> impl Future<Output = bool> + use<> {
    let (accept, accepted) = oneshot::channel();
    let _ = events.unbounded_send(Event::Launched(Launch {
        url: Some(url).filter(|url| !url.is_empty()),
        accept,
        came: Instant::now(),
    }));
    async { accepted.await.is_ok() }
}

/// Tells the Zuse on this data apart from one on other data, such as a
/// development build.
#[cfg(not(target_os = "macos"))]
fn instance(data_dir: &Path) -> String {
    use sha2::{Digest, Sha256};
    let data_dir = data_dir
        .canonicalize()
        .unwrap_or_else(|_| data_dir.to_owned());
    let hash = Sha256::digest(data_dir.as_os_str().as_encoded_bytes());
    hash[..8].iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_start_that_stopped_waiting_is_not_taken_over() {
        for (waited, taken) in [(Duration::ZERO, true), (REPLY_TIME, false)] {
            let (accept, mut accepted) = oneshot::channel();
            let launch = Launch {
                url: None,
                accept,
                came: Instant::now() - waited,
            };
            assert_eq!(launch.accept(), taken);
            assert_eq!(accepted.try_recv().is_ok(), taken);
        }
    }
}
