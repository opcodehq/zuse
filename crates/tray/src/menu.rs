//! What the menu says. [`menu`] turns what Zuse knows into rows, once for
//! every platform; a platform only draws them and reports which was picked.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use zuse_i18n::{Localizer, messages};
use zuse_protocol::ChatIndicator;
use zuse_protocol::interns::InternAvatar;
use zuse_protocol::presentation::intern_mascots::{MascotStyle, Mood};
use zuse_protocol::view::single_line;

/// The most rows under one heading. A longer list ends in a row that says how
/// many are left out and opens Zuse, where they are.
const MAX_ROWS: usize = 5;
const MAX_RECENT: usize = 3;
const MAX_LABEL_CHARS: usize = 38;

/// What Zuse knows that the menu shows.
#[derive(Default)]
pub struct Snapshot<'a> {
    /// The window these lists were read from. Windows can know different
    /// computers, so a picked chat opens in the one that listed it.
    pub window: Option<u64>,
    /// Every chat the sidebar lists, in any order.
    pub chats: Vec<Chat<'a>>,
    /// Every Intern the sidebar lists, in its order.
    pub interns: Vec<Intern<'a>>,
    pub appshots: Appshots,
}

pub struct Chat<'a> {
    pub computer: &'a str,
    pub id: &'a str,
    pub title: Option<&'a str>,
    pub status: ChatIndicator,
    pub last_active: DateTime<Utc>,
}

pub struct Intern<'a> {
    pub computer: &'a str,
    /// Its own chat with the user.
    pub chat: &'a str,
    pub name: &'a str,
    pub face: Face,
}

/// How an Intern looks right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Face {
    pub avatar: InternAvatar,
    /// The user's own picture for it, as a data URL. Shown instead of the avatar.
    pub picture: Option<Arc<str>>,
    pub mood: Mood,
    pub style: MascotStyle,
}

/// Whether Appshots can be captured here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Appshots {
    /// Not on this system.
    #[default]
    Unavailable,
    /// Turned off, or without something they need, such as a permission. Their
    /// settings say what.
    NotSetUp,
    On {
        shortcut: Option<Shortcut>,
    },
}

/// A key combination that works while another app is in front. Only macOS draws
/// it: elsewhere the desktop may have bound another one in its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    /// A single character, or a name such as `space`, `f5` or `pageup`.
    pub key: String,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    /// Command on macOS; the Windows or Super key elsewhere.
    pub platform: bool,
}

/// One entry of the menu, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// Names the rows under it.
    Heading(String),
    Row(Row),
    Submenu {
        label: String,
        rows: Vec<Row>,
        /// What the label does where `rows` cannot open beside it.
        action: Action,
    },
    Separator,
}

/// An entry the user can pick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    pub face: Option<Face>,
    pub shortcut: Option<Shortcut>,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    OpenChat(ChatLink),
    NewChat,
    CaptureAppshot,
    SetUpAppshots,
    OpenInterns,
    OpenZuse,
    OpenSettings,
    Quit,
}

/// A chat to open, on the computer and in the window that listed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatLink {
    pub window: Option<u64>,
    pub computer: String,
    pub chat: String,
}

impl Row {
    fn new(label: impl Into<String>, action: Action) -> Self {
        Self {
            label: label.into(),
            face: None,
            shortcut: None,
            action,
        }
    }
}

/// The menu for `snapshot`: the chats and Interns waiting on the user, then
/// what is working, then a few recent chats, then what Zuse can do.
pub fn menu(snapshot: Snapshot<'_>, text: &Localizer) -> Vec<Item> {
    let Snapshot {
        window,
        mut chats,
        interns,
        appshots,
    } = snapshot;
    // The id keeps chats with equal times from trading places.
    chats.sort_unstable_by(|a, b| b.last_active.cmp(&a.last_active).then(a.id.cmp(b.id)));

    let row = |computer: &str, chat: &str, label: Option<&str>| {
        let label = label.map(single_line).filter(|label| !label.is_empty());
        Row::new(
            label.map_or_else(|| messages::native::tray_untitled_chat(text), clip),
            Action::OpenChat(ChatLink {
                window,
                computer: computer.to_owned(),
                chat: chat.to_owned(),
            }),
        )
    };
    let intern_row = |intern: &Intern| row(intern.computer, intern.chat, Some(intern.name));
    let chat_row = |chat: &Chat| row(chat.computer, chat.id, chat.title);
    let chats_with = |status| {
        chats
            .iter()
            .filter(move |chat| chat.status == status)
            .map(chat_row)
    };

    let needs_you = interns
        .iter()
        .filter(|intern| intern.face.mood == Mood::NeedsYou)
        .map(intern_row)
        .chain(chats_with(ChatIndicator::AwaitingInput))
        .collect();
    let working = chats_with(ChatIndicator::Working).collect();
    let recent = chats
        .iter()
        .filter(|chat| {
            !matches!(
                chat.status,
                ChatIndicator::AwaitingInput | ChatIndicator::Working
            )
        })
        .take(MAX_RECENT)
        .map(chat_row)
        .collect();
    let chats = [
        section(
            messages::native::tray_needs_you(text),
            shorten(needs_you, text),
        ),
        section(messages::native::tray_working(text), shorten(working, text)),
        section(messages::native::tray_recent(text), recent),
    ]
    .concat();

    let mut actions = vec![Item::Row(Row::new(
        messages::desktop::new_chat(text),
        Action::NewChat,
    ))];
    actions.extend(match appshots {
        Appshots::Unavailable => None,
        Appshots::NotSetUp => Some(Item::Row(Row::new(
            messages::native::tray_set_up_appshots(text),
            Action::SetUpAppshots,
        ))),
        Appshots::On { shortcut } => Some(Item::Row(Row {
            shortcut,
            ..Row::new(
                messages::native::tray_capture_appshot(text),
                Action::CaptureAppshot,
            )
        })),
    });
    if !interns.is_empty() {
        actions.push(Item::Submenu {
            label: messages::projects::masters_masters(text),
            rows: interns
                .iter()
                .map(|intern| Row {
                    face: Some(intern.face.clone()),
                    ..intern_row(intern)
                })
                .collect(),
            action: Action::OpenInterns,
        });
    }

    let zuse = vec![
        Item::Row(Row::new(
            messages::native::tray_open_zuse(text),
            Action::OpenZuse,
        )),
        Item::Row(Row::new(
            messages::desktop::settings(text),
            Action::OpenSettings,
        )),
    ];
    let quit = vec![Item::Row(Row::new(
        messages::native::quit_zuse(text),
        Action::Quit,
    ))];

    [chats, actions, zuse, quit]
        .into_iter()
        .filter(|group| !group.is_empty())
        .collect::<Vec<_>>()
        .join(&Item::Separator)
}

/// `rows` under their heading, or nothing when there are none.
fn section(heading: String, rows: Vec<Row>) -> Vec<Item> {
    if rows.is_empty() {
        return Vec::new();
    }
    std::iter::once(Item::Heading(heading))
        .chain(rows.into_iter().map(Item::Row))
        .collect()
}

/// At most [`MAX_ROWS`] rows, the last one counting those left out.
fn shorten(mut rows: Vec<Row>, text: &Localizer) -> Vec<Row> {
    if rows.len() > MAX_ROWS {
        let hidden = rows.split_off(MAX_ROWS - 1).len();
        // Without the direction marks the message puts around its number, which
        // a native menu may draw as boxes.
        let more =
            messages::native::tray_more_plural(text, hidden).replace(['\u{2068}', '\u{2069}'], "");
        rows.push(Row::new(more, Action::OpenZuse));
    }
    rows
}

/// `label` cut to a width a menu can hold.
fn clip(label: String) -> String {
    match label.char_indices().nth(MAX_LABEL_CHARS) {
        Some((end, _)) => format!("{}…", label[..end].trim_end()),
        None => label,
    }
}

#[cfg(test)]
mod tests;
