//! A window draws exactly one [`Shell`]. Other computers' chats are shown by
//! that shell's one chat area, never by a second shell (see
//! internal-docs/computers.md). Debug builds check it on every frame.
use super::Shell;
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static SHELLS: RefCell<HashMap<gpui::WindowId, gpui::WeakEntity<Shell>>> =
        RefCell::new(HashMap::new());
}

/// Note that `shell` drew a frame in `window`. Panics when another live
/// shell has drawn in the same window.
pub(crate) fn check(window: gpui::WindowId, shell: &gpui::WeakEntity<Shell>) {
    SHELLS.with(|shells| {
        let mut shells = shells.borrow_mut();
        if let Some(existing) = shells.get(&window)
            && existing.entity_id() != shell.entity_id()
            && existing.upgrade().is_some()
        {
            panic!("a second Shell drew in one window; a window has exactly one shell");
        }
        shells.insert(window, shell.clone());
    });
}
