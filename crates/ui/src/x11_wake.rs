//! Gets a new window drawn on X11.
//!
//! The toolkit reads its X11 events when another one arrives, and on every
//! frame while a window is on the screen. A window that opens when there is no
//! other, as from the tray, may get neither. The event that it is on the screen
//! can then have come in along with the answer to a request, where it waits
//! unread, and the window stays empty. One more event has them all read.

use gpui::{App, WindowHandle};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use x11rb::protocol::xproto::{AtomEnum, PropMode};
use x11rb::wrapper::ConnectionExt as _;

use crate::shell::Shell;

/// Sends `window` an event, once what opened it has let go of the main thread.
pub(crate) fn after_opening(window: WindowHandle<Shell>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let id = window.update(cx, |_, window, _| {
            let handle = HasWindowHandle::window_handle(window).ok()?;
            match handle.as_raw() {
                RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
                _ => None,
            }
        });
        let Ok(Some(id)) = id else { return };
        let touched = cx.background_executor().spawn(async move { touch(id) });
        if let Err(error) = touched.await {
            tracing::debug!(%error, "could not wake a new window");
        }
    })
    .detach();
}

/// Adds nothing to the title of window `id`, which X11 reports as a change.
fn touch(id: u32) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (x11, _) = x11rb::connect(None)?;
    let (title, text) = (AtomEnum::WM_NAME, AtomEnum::STRING);
    x11.change_property8(PropMode::APPEND, id, title, text, &[])?
        .check()?;
    Ok(())
}
