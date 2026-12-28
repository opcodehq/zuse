//! The icon in the macOS menu bar with its `NSMenu`, all on the main thread.

use std::cell::RefCell;
use std::path::Path;

use futures::channel::mpsc::UnboundedSender;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject, Sel};
use objc2::{
    AnyThread as _, ClassType as _, DefinedClass as _, MainThreadMarker, MainThreadOnly,
    define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSEventModifierFlags, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSObject, NSSize, NSString};
use resvg::tiny_skia::Pixmap;

use crate::key_equivalent::key_equivalent;
use crate::menu::{Action, Item, Row, Shortcut};
use crate::{Event, faces, icons};

/// The side of the icon and of a face, in points and in a Retina screen's pixels.
const SIDE: f64 = 18.0;
const SIDE_PX: u32 = 36;
/// Around the mark, in its units, for the size other icons in the menu bar have.
const MARGIN: f32 = 3.8;

pub(crate) struct Tray {
    icon: Retained<NSStatusItem>,
    /// Kept here because the menu and its items do not keep it.
    contents: Retained<Contents>,
}

impl Tray {
    pub(crate) fn start(_data_dir: &Path, events: UnboundedSender<Event>) -> Self {
        let mtm = MainThreadMarker::new().expect("the menu bar belongs to the main thread");
        let icon = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = icon.button(mtm) {
            match icons::mark("#000", MARGIN, SIDE_PX).and_then(|mark| image(&mark)) {
                Some(mark) => {
                    // The menu bar draws a template in black or white, whichever it needs.
                    mark.setTemplate(true);
                    button.setImage(Some(&mark));
                }
                None => button.setTitle(&NSString::from_str("Z")),
            }
            button.setToolTip(Some(&NSString::from_str("Zuse")));
        }
        let contents = Contents::new(mtm, events);
        let menu = new_menu(mtm, "Zuse");
        menu.setDelegate(Some(ProtocolObject::from_ref(&*contents)));
        icon.setMenu(Some(&menu));
        Self { icon, contents }
    }

    pub(crate) fn show(&self, menu: Vec<Item>) {
        self.contents.ivars().next.replace(Some(menu));
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.icon);
    }
}

struct State {
    events: UnboundedSender<Event>,
    /// What the menu says the next time it opens, if that is something new.
    next: RefCell<Option<Vec<Item>>>,
    /// What the rows do. A row's tag is its place here.
    actions: RefCell<Vec<Action>>,
}

define_class!(
    /// Fills the menu, and hears which row was picked.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ZuseMenuBarContents"]
    #[ivars = State]
    struct Contents;

    unsafe impl NSObjectProtocol for Contents {}

    unsafe impl NSMenuDelegate for Contents {
        /// The menu is about to open. One that is open stays as it is.
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            if let Some(items) = self.ivars().next.take() {
                self.fill(menu, &items);
            }
        }
    }

    impl Contents {
        #[unsafe(method(pick:))]
        fn pick(&self, row: &NSMenuItem) {
            let actions = self.ivars().actions.borrow();
            let action = usize::try_from(row.tag()).ok().and_then(|tag| actions.get(tag));
            if let Some(action) = action {
                let _ = self.ivars().events.unbounded_send(Event::Picked(action.clone()));
            }
        }
    }
);

impl Contents {
    fn new(mtm: MainThreadMarker, events: UnboundedSender<Event>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(State {
            events,
            next: RefCell::new(None),
            actions: RefCell::new(Vec::new()),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn fill(&self, menu: &NSMenu, items: &[Item]) {
        let mtm = self.mtm();
        menu.removeAllItems();
        self.ivars().actions.borrow_mut().clear();
        for item in items {
            let item = match item {
                Item::Heading(label) => heading(mtm, label),
                Item::Row(row) => self.row(row),
                Item::Submenu { label, rows, .. } => {
                    let submenu = new_menu(mtm, label);
                    for row in rows {
                        submenu.addItem(&self.row(row));
                    }
                    let item = new_item(mtm, label, None);
                    item.setSubmenu(Some(&submenu));
                    item
                }
                Item::Separator => NSMenuItem::separatorItem(mtm),
            };
            menu.addItem(&item);
        }
    }

    fn row(&self, row: &Row) -> Retained<NSMenuItem> {
        let item = new_item(self.mtm(), &row.label, Some(sel!(pick:)));
        unsafe { item.setTarget(Some(self)) };
        let mut actions = self.ivars().actions.borrow_mut();
        item.setTag(actions.len() as isize);
        actions.push(row.action.clone());

        let face = row
            .face
            .as_ref()
            .and_then(|face| faces::draw(face, SIDE_PX));
        item.setImage(face.and_then(|face| image(&face)).as_deref());
        if row.action == Action::OpenSettings {
            item.setKeyEquivalent(&NSString::from_str(","));
            item.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        } else if let Some(shortcut) = &row.shortcut
            && let Some(key) = key_equivalent(&shortcut.key)
        {
            item.setKeyEquivalent(&NSString::from_str(&key.to_string()));
            item.setKeyEquivalentModifierMask(modifiers(shortcut));
        }
        item
    }
}

fn new_menu(mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    // Rows work without a window that answers for them.
    menu.setAutoenablesItems(false);
    menu
}

fn new_item(mtm: MainThreadMarker, title: &str, action: Option<Sel>) -> Retained<NSMenuItem> {
    let (title, no_key) = (NSString::from_str(title), NSString::new());
    let item = NSMenuItem::alloc(mtm);
    unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(item, &title, action, &no_key) }
}

/// A section header, which macOS has since 14. Before that, a grey line.
fn heading(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
    let header = sel!(sectionHeaderWithTitle:);
    if unsafe { msg_send![NSMenuItem::class(), respondsToSelector: header] } {
        return NSMenuItem::sectionHeaderWithTitle(&NSString::from_str(title), mtm);
    }
    let item = new_item(mtm, title, None);
    item.setEnabled(false);
    item
}

fn modifiers(shortcut: &Shortcut) -> NSEventModifierFlags {
    [
        (shortcut.control, NSEventModifierFlags::Control),
        (shortcut.alt, NSEventModifierFlags::Option),
        (shortcut.shift, NSEventModifierFlags::Shift),
        (shortcut.platform, NSEventModifierFlags::Command),
    ]
    .into_iter()
    .filter_map(|(held, flag)| held.then_some(flag))
    .collect()
}

fn image(picture: &Pixmap) -> Option<Retained<NSImage>> {
    let png = NSData::with_bytes(&picture.encode_png().ok()?);
    let image = NSImage::initWithData(NSImage::alloc(), &png)?;
    image.setSize(NSSize::new(SIDE, SIDE));
    Some(image)
}
