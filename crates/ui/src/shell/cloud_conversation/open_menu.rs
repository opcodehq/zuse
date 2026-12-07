//! The submenus that open beside the computer menu: the synced folder's
//! apps, the ways in over SSH, and the devices a chat can be handed off to.
//! One component serves all three: a numbered list in the shared side
//! submenu ([`popover::SubmenuLevel`]), on whichever side of the computer
//! menu has room. Hovering the row or clicking its chevron opens it; arrows
//! move, Enter or a number picks, Escape or a click outside closes only it.
use super::computer::{SshAction, ssh_entries};
use super::handoff::Destination;
use super::*;
use crate::shell::open_in::OpenTarget;
use crate::shell::ssh_open::SshTarget;

/// Which computer menu row the submenu belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Folder,
    Ssh,
    Handoff,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Folder, Kind::Ssh, Kind::Handoff];

    /// The submenu's key in the computer menu's [`popover::Submenus`].
    pub(super) fn key(self) -> &'static str {
        match self {
            Kind::Folder => "folder",
            Kind::Ssh => "ssh",
            Kind::Handoff => "handoff",
        }
    }

    /// The trigger row's index in the computer menu.
    pub(super) fn index(self) -> usize {
        match self {
            Kind::Folder => 0,
            Kind::Ssh => 1,
            Kind::Handoff => 2,
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// The computer menu's level of the shared side submenu.
pub(super) fn level() -> popover::SubmenuLevel<CloudConversation> {
    popover::SubmenuLevel::root("computer-menu", |this: &mut CloudConversation| {
        &mut this.computer.submenus
    })
}

/// Where the computer menu's ordinary row indices start, past the
/// submenu triggers'.
pub(super) const PLAIN_ROWS: usize = 16;

/// What a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Pick {
    /// Open the synced folder in an app (and make it the default).
    Folder(OpenTarget),
    CopyPath,
    /// Stop sync if on and delete the kept folder.
    DeleteFolder,
    Ssh(SshAction),
    /// Move the chat to this device.
    Handoff(Destination),
}

/// One row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Item {
    pub(super) id: String,
    pub(super) label: SharedString,
    pub(super) pick: Pick,
    /// The number key that picks it.
    pub(super) number: Option<usize>,
    /// A shortcut that works while the menu is open, as a key combo.
    pub(super) shortcut: Option<&'static str>,
    pub(super) danger: bool,
    /// A hairline above the row.
    pub(super) separated: bool,
    /// Muted text at the row's end, such as "Offline".
    pub(super) meta: Option<&'static str>,
    /// Shown dimmed; picking it does nothing.
    pub(super) disabled: bool,
    pub(super) tip: Option<SharedString>,
}

impl Item {
    fn new(id: impl Into<String>, label: impl Into<SharedString>, pick: Pick) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            pick,
            number: None,
            shortcut: None,
            danger: false,
            separated: false,
            meta: None,
            disabled: false,
            tip: None,
        }
    }
}

/// Copy path's shortcut, the same as the titlebar's Open in menu.
pub(super) const COPY_PATH_SHORTCUT: &str = "mod-shift-c";

/// Number the rows 1 to 9 in order. A destructive or unavailable row never
/// gets a number, so a stray key can't delete anything.
fn numbered(mut items: Vec<Item>) -> Vec<Item> {
    let mut next = 1;
    for item in &mut items {
        if !item.danger && !item.disabled && next <= 9 {
            item.number = Some(next);
            next += 1;
        }
    }
    items
}

/// The synced folder's menu: every installed app, Copy path, then Delete
/// folder while sync is off and the folder is kept.
pub(super) fn folder_items(targets: &[OpenTarget], deletable: bool) -> Vec<Item> {
    let mut items: Vec<Item> = targets
        .iter()
        .map(|target| {
            Item::new(
                format!("cloud-folder-open-{}", target.id),
                target.label,
                Pick::Folder(target.clone()),
            )
        })
        .collect();
    let mut copy = Item::new("cloud-folder-copy-path", "Copy path", Pick::CopyPath);
    copy.shortcut = Some(COPY_PATH_SHORTCUT);
    copy.separated = !items.is_empty();
    items.push(copy);
    if deletable {
        let mut delete = Item::new("cloud-folder-delete", "Delete folder", Pick::DeleteFolder);
        delete.danger = true;
        delete.separated = true;
        items.push(delete);
    }
    numbered(items)
}

/// The SSH menu: every app that opens the computer over SSH (the system
/// terminal until detection finishes), then Copy SSH command.
pub(super) fn ssh_items(targets: &[SshTarget]) -> Vec<Item> {
    let entries = ssh_entries(targets);
    let count = entries.len();
    numbered(
        entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                let mut item = Item::new(
                    format!("cloud-ssh-open-{}", entry.id()),
                    entry.label(),
                    Pick::Ssh(entry.action()),
                );
                item.separated = index + 1 == count && count > 1;
                item
            })
            .collect(),
    )
}

/// The hand-off devices: this computer first, then the user's other
/// devices. A row is the device's name alone; an offline device says so at
/// the row's end, and one that can't take the chat says why on hover.
pub(super) fn handoff_items(destinations: Vec<Destination>) -> Vec<Item> {
    numbered(
        destinations
            .into_iter()
            .enumerate()
            .map(|(index, destination)| {
                let local = destination.device_id.is_none();
                let label = if local {
                    "This computer".to_owned()
                } else {
                    destination.name.clone()
                };
                let tip: Option<SharedString> = if !destination.supported {
                    Some(if local {
                        "Hand off to macOS or Linux".into()
                    } else {
                        "Update Zuse on this device to hand off".into()
                    })
                } else if destination.name != label {
                    // This computer's own name, when it has one.
                    Some(destination.name.clone().into())
                } else {
                    None
                };
                let mut item = Item::new(
                    format!("handoff-device-{index}"),
                    label,
                    Pick::Handoff(destination.clone()),
                );
                item.meta = (!destination.online).then_some("Offline");
                item.disabled = !(destination.online && destination.supported);
                item.tip = tip;
                item
            })
            .collect(),
    )
}

/// The app the folder button opens in: the saved choice while it is still
/// installed, else the file manager, else the first app.
pub(super) fn default_target(targets: &[OpenTarget], saved: Option<&str>) -> Option<OpenTarget> {
    saved
        .and_then(|id| targets.iter().find(|target| target.id == id))
        .or_else(|| targets.iter().find(|target| target.id == "finder"))
        .or_else(|| targets.first())
        .cloned()
}

/// `path` with the home folder written as `~`.
pub(super) fn tilde(path: &str, home: Option<&str>) -> String {
    match home.map(|home| home.trim_end_matches('/')) {
        Some(home) if !home.is_empty() => match path.strip_prefix(home) {
            Some("") => "~".to_owned(),
            Some(rest) if rest.starts_with('/') => format!("~{rest}"),
            _ => path.to_owned(),
        },
        _ => path.to_owned(),
    }
}

/// A folder path cut to `max` characters in the middle: an ellipsis in
/// place of the folders between its root and as many of its last folders
/// as fit (a folder's own name matters most). The root stays unless
/// dropping it keeps one more folder. A path whose last folder alone is
/// too long loses characters from its middle instead.
pub(super) fn middle_truncate(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max || max < 3 {
        return text.to_owned();
    }
    let parts: Vec<&str> = text.split('/').collect();
    // "~/a/b" keeps "~"; "/Users/a/b" keeps "/Users".
    let root = if parts[0].is_empty() { 2 } else { 1 };
    // The last folders that fit after `lead`.
    let tail_after = |lead: &str| -> Vec<&str> {
        let mut tail = Vec::new();
        let mut length = lead.chars().count();
        for part in parts.iter().skip(root).rev() {
            length += 1 + part.chars().count();
            if length > max {
                break;
            }
            tail.insert(0, *part);
        }
        tail
    };
    if parts.len() > root + 1 {
        let head = format!("{}/…", parts[..root].join("/"));
        let with_root = tail_after(&head);
        let without_root = tail_after("…");
        if without_root.len() > with_root.len() {
            return format!("…/{}", without_root.join("/"));
        }
        if !with_root.is_empty() {
            return format!("{head}/{}", with_root.join("/"));
        }
    }
    let keep = max - 1;
    let tail = keep.div_ceil(5) * 3;
    let tail = tail.min(keep);
    let head = keep - tail;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// What a key does to the open menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyOutcome {
    Close,
    Highlight(usize),
    Pick(usize),
    /// Not the menu's key: let it through.
    Ignore,
}

/// Arrows move (wrapping), Enter picks the highlighted row, a number picks
/// its row, the row's shortcut picks it, Escape closes.
pub(super) fn key_outcome(
    items: &[Item],
    highlighted: Option<usize>,
    key: &str,
    modifiers: gpui::Modifiers,
) -> KeyOutcome {
    let combo_mod = modifiers.platform || modifiers.control;
    if let Some(index) = items.iter().position(|item| {
        item.shortcut == Some(COPY_PATH_SHORTCUT) && key == "c" && modifiers.shift && combo_mod
    }) {
        return KeyOutcome::Pick(index);
    }
    if combo_mod || modifiers.alt {
        return KeyOutcome::Ignore;
    }
    match popover::classify_key(key, false, false) {
        popover::MenuKey::Escape => return KeyOutcome::Close,
        popover::MenuKey::Up => {
            return popover::menu_step(highlighted, items.len(), -1)
                .map_or(KeyOutcome::Ignore, KeyOutcome::Highlight);
        }
        popover::MenuKey::Down => {
            return popover::menu_step(highlighted, items.len(), 1)
                .map_or(KeyOutcome::Ignore, KeyOutcome::Highlight);
        }
        popover::MenuKey::Enter => {
            return highlighted
                .filter(|index| *index < items.len())
                .map_or(KeyOutcome::Ignore, KeyOutcome::Pick);
        }
        _ => {}
    }
    key.parse::<usize>()
        .ok()
        .and_then(|number| items.iter().position(|item| item.number == Some(number)))
        .map_or(KeyOutcome::Ignore, KeyOutcome::Pick)
}

impl CloudConversation {
    /// The rows of `kind`'s menu as things stand.
    fn nested_items(&self, kind: Kind, cx: &App) -> Vec<Item> {
        match kind {
            Kind::Folder => folder_items(&self.computer.open_targets, self.checkout_deletable()),
            Kind::Ssh => ssh_items(&self.computer.ssh_targets),
            Kind::Handoff => {
                let state = self.state.read(cx);
                handoff_items(super::handoff::destinations(
                    &state.devices,
                    state.local_device_id.as_deref(),
                    chrono::Utc::now(),
                ))
            }
        }
    }

    /// The submenu open beside the computer menu.
    pub(super) fn open_submenu(&self) -> Option<Kind> {
        self.computer
            .submenus
            .open_key(0)
            .and_then(|key| Kind::from_key(key))
    }

    /// Whether `kind`'s submenu is the one open.
    pub(super) fn nested_open(&self, kind: Kind) -> bool {
        self.open_submenu() == Some(kind)
    }

    /// Review captures: `FIXTURE_NESTED=folder|ssh|handoff` opens that
    /// submenu along with the computer menu.
    #[cfg(feature = "appshots-fixture")]
    pub(super) fn open_fixture_nested(&mut self, cx: &mut Context<Self>) {
        let kind = match std::env::var("FIXTURE_NESTED").as_deref() {
            Ok("folder") => Kind::Folder,
            Ok("ssh") => Kind::Ssh,
            Ok("handoff") => Kind::Handoff,
            _ => return,
        };
        self.computer.submenus.open(0, kind.index(), kind.key());
        self.computer.submenus.set_highlighted(1, Some(0));
        cx.notify();
    }

    pub(super) fn close_nested(&mut self, cx: &mut Context<Self>) {
        self.computer.submenus.close_from(0);
        self.computer.confirm_delete = false;
        self.computer.submenu_row = None;
        cx.notify();
    }

    /// Keys while the computer menu is open: the open submenu's first, then
    /// Escape closes the computer menu. True when the key was taken.
    pub(in crate::shell) fn computer_menu_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.computer.open {
            return false;
        }
        let keystroke = &event.keystroke;
        let Some(kind) = self.open_submenu() else {
            if keystroke.key == "escape" {
                self.close_computer(cx);
                return true;
            }
            return false;
        };
        let items = self.nested_items(kind, cx);
        let highlighted = self.computer.submenus.highlighted(1);
        match key_outcome(&items, highlighted, &keystroke.key, keystroke.modifiers) {
            KeyOutcome::Close => self.close_nested(cx),
            KeyOutcome::Highlight(index) => {
                self.computer.submenus.set_highlighted(1, Some(index));
                self.computer.confirm_delete = false;
                cx.notify();
            }
            KeyOutcome::Pick(index) => self.pick_nested(kind, index, cx),
            KeyOutcome::Ignore => return false,
        }
        true
    }

    fn pick_nested(&mut self, kind: Kind, index: usize, cx: &mut Context<Self>) {
        let Some(item) = self.nested_items(kind, cx).into_iter().nth(index) else {
            return;
        };
        if item.disabled {
            return;
        }
        match item.pick {
            Pick::Folder(target) => {
                let Some(path) = self.checkout_folder() else {
                    return;
                };
                self.remember_folder_app(target.id, cx);
                self.close_nested(cx);
                cx.emit(CloudConversationEvent::OpenPathIn(target, path));
                self.close_computer(cx);
            }
            Pick::CopyPath => {
                self.close_nested(cx);
                if let Some(path) = self.checkout_folder() {
                    cx.write_to_clipboard(ClipboardItem::new_string(path));
                    crate::toast::show(cx, crate::toast::ToastKind::Success, "Path copied");
                }
            }
            Pick::DeleteFolder if !self.computer.confirm_delete => {
                self.computer.confirm_delete = true;
                self.computer.submenus.set_highlighted(1, Some(index));
                cx.notify();
            }
            Pick::DeleteFolder => {
                self.close_nested(cx);
                self.delete_checkout_folder(cx);
            }
            Pick::Ssh(action) => {
                self.close_nested(cx);
                if self.computer_running(cx) {
                    self.open_ssh(action, cx);
                }
            }
            Pick::Handoff(destination) => {
                self.close_nested(cx);
                self.start_handoff(destination, cx);
            }
        }
    }

    /// Whether `kind`'s rows can be picked now.
    fn nested_enabled(&self, kind: Kind, cx: &App) -> bool {
        match kind {
            Kind::Folder => self.computer.checkout.change_idle(),
            Kind::Ssh => self.computer_running(cx) && !self.ssh_busy(),
            Kind::Handoff => !self.handoff_running(),
        }
    }

    /// A computer menu row that opens `kind`'s submenu beside the menu:
    /// `body`, then a chevron. A `body` with its own click (opening the
    /// default app) keeps it; hovering the row or clicking the chevron opens
    /// the submenu. A disabled row is an ordinary, dimmed row.
    pub(super) fn submenu_row(
        &mut self,
        kind: Kind,
        id: &'static str,
        body: AnyElement,
        enabled: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = enabled && self.nested_open(kind);
        let mut row = popover::menu_row(theme, open, id)
            .id(id)
            .debug_selector(move || id.to_owned())
            .relative()
            .text_size(crate::typography::text_xs())
            .aria_expanded(open)
            .opacity(if enabled { 1. } else { 0.45 })
            .child(body)
            .child(
                div()
                    .id(SharedString::from(format!("{id}-more")))
                    .debug_selector(move || format!("{id}-more"))
                    .flex_none()
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(popover::submenu_chevron(theme)),
            );
        if open {
            // Where the row is, so a press on it leaves its submenu open.
            let entity = cx.entity().downgrade();
            row = row.child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let _ =
                            entity.update(cx, |this, _| this.computer.submenu_row = Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        }
        let level = level();
        if !enabled {
            return level.item(kind.index(), row, cx).into_any_element();
        }
        let panel = open.then(|| self.render_submenu(kind, theme, cx));
        level
            .trigger(kind.index(), kind.key(), row, panel, cx)
            .into_any_element()
    }

    /// The card of `kind`'s submenu, placed beside the computer menu by the
    /// trigger row.
    fn render_submenu(&mut self, kind: Kind, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let items = self.nested_items(kind, cx);
        let enabled = self.nested_enabled(kind, cx);
        let highlight = self.computer.submenus.highlighted(1);
        let confirm_delete = self.computer.confirm_delete;
        let level = level().child();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            if item.separated {
                rows.push(popover::menu_separator().into_any_element());
            }
            let highlighted = highlight == Some(index);
            let is_delete = item.pick == Pick::DeleteFolder;
            let label: SharedString = if is_delete && confirm_delete {
                "Delete folder and its files?".into()
            } else {
                item.label.clone()
            };
            let glyph = self.nested_glyph(&item.pick, theme);
            let available = enabled && !item.disabled;
            let id = item.id.clone();
            let row =
                popover::menu_row_nav(theme, false, highlighted, id.clone())
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .role(gpui::Role::MenuItem)
                    .aria_label(label.clone())
                    .gap(px(10.))
                    .h(px(32.))
                    .text_size(crate::typography::text_sm())
                    .opacity(if available { 1. } else { 0.5 })
                    .when(item.danger, |row| row.text_color(theme.danger))
                    .when_some(item.tip.clone(), |row, tip| row.tip(tip))
                    .child(
                        div()
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(glyph),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .children(item.meta.map(|meta| {
                        div()
                            .flex_none()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(meta)
                    }))
                    .children(item.shortcut.map(|combo| {
                        popover::kbd_hint(theme, &crate::settings::badge_combo(combo))
                    }))
                    .children(item.number.map(|number| {
                        div()
                            .w(px(12.))
                            .flex()
                            .justify_end()
                            .child(popover::kbd_hint(theme, &number.to_string()))
                    }))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        // Delete folder asks again once the pointer leaves it.
                        if !is_delete && this.computer.confirm_delete {
                            this.computer.confirm_delete = false;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if available {
                            this.pick_nested(kind, index, cx);
                        }
                    }));
            rows.push(level.item(index, row, cx).into_any_element());
        }
        popover::popover_card(theme)
            .id(match kind {
                Kind::Folder => "cloud-folder-menu",
                Kind::Ssh => "cloud-ssh-menu",
                Kind::Handoff => "cloud-handoff-menu",
            })
            .w(px(240.))
            .font_family(crate::typography::effective_family_name(cx))
            .flex()
            .flex_col()
            .role(gpui::Role::Menu)
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                // A press on the row that opened it leaves it open.
                if !this
                    .computer
                    .submenu_row
                    .is_some_and(|row| row.contains(&event.position))
                {
                    this.close_nested(cx);
                }
            }))
            .children(rows)
            .into_any_element()
    }

    fn nested_glyph(&self, pick: &Pick, theme: &Theme) -> AnyElement {
        use crate::shell::open_in::{app_icon, fallback_glyph};
        let glyph = |name: &'static str| {
            icon(name)
                .size(px(16.))
                .flex_none()
                .text_color(theme.text_muted)
                .into_any_element()
        };
        match pick {
            Pick::Folder(target) => crate::shell::open_in::target_icon(target, theme),
            Pick::CopyPath | Pick::Ssh(SshAction::Copy) => glyph(icons::COPY),
            Pick::DeleteFolder => icon(icons::TRASH_BIN_MINIMALISTIC)
                .size(px(16.))
                .flex_none()
                .text_color(theme.danger)
                .into_any_element(),
            Pick::Ssh(SshAction::Open(target)) => app_icon(
                target.app.id(),
                target.icon.as_ref(),
                if target.app.is_terminal() {
                    icons::TERMINAL
                } else {
                    fallback_glyph(target.app.id())
                },
                20.,
                theme,
            ),
            Pick::Ssh(_) => glyph(icons::TERMINAL),
            Pick::Handoff(destination) => glyph(if destination.device_id.is_none() {
                icons::LAPTOP
            } else {
                icons::MONITOR
            }),
        }
    }
}
