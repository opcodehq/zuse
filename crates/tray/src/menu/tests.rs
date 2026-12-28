use chrono::TimeDelta;
use zuse_i18n::Locale;
use zuse_protocol::presentation::intern_mascots::default_avatar;

use super::*;

/// A chat last used `age` minutes ago.
fn chat(id: &str, status: ChatIndicator, age: i64) -> Chat<'_> {
    Chat {
        computer: "",
        id,
        title: Some(id),
        status,
        last_active: DateTime::UNIX_EPOCH - TimeDelta::minutes(age),
    }
}

fn intern(name: &str, mood: Mood) -> Intern<'_> {
    Intern {
        computer: "",
        chat: name,
        name,
        face: Face {
            avatar: default_avatar(name),
            picture: None,
            mood,
            style: MascotStyle::Flat,
        },
    }
}

/// The menu as text: `# heading`, `---`, and a submenu's rows indented.
fn outline(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .flat_map(|item| match item {
            Item::Heading(label) => vec![format!("# {label}")],
            Item::Row(row) => vec![row.label.clone()],
            Item::Submenu { label, rows, .. } => std::iter::once(format!("{label} >"))
                .chain(rows.iter().map(|row| format!("  {}", row.label)))
                .collect(),
            Item::Separator => vec!["---".to_owned()],
        })
        .collect()
}

fn english(snapshot: Snapshot) -> Vec<Item> {
    menu(snapshot, &Localizer::default())
}

/// The rows above the first separator, where the chats are.
fn chats_of(snapshot: Snapshot) -> Vec<String> {
    let mut lines = outline(&english(snapshot));
    lines.truncate(lines.iter().position(|line| line == "---").unwrap());
    lines
}

fn rows(items: &[Item]) -> Vec<&Row> {
    items
        .iter()
        .flat_map(|item| match item {
            Item::Row(row) => std::slice::from_ref(row),
            Item::Submenu { rows, .. } => rows,
            Item::Heading(_) | Item::Separator => &[],
        })
        .collect()
}

#[test]
fn what_needs_you_comes_first_then_what_works_then_what_is_recent() {
    use ChatIndicator::*;
    let menu = english(Snapshot {
        chats: vec![
            chat("Read the logs", Idle, 1),
            chat("Fix the login", Working, 9),
            chat("Pick a license", AwaitingInput, 30),
            chat("Broken build", Errored, 3),
            chat("Finished report", Completed, 2),
        ],
        interns: vec![intern("Ada", Mood::Working), intern("Ben", Mood::NeedsYou)],
        appshots: Appshots::On { shortcut: None },
        ..Snapshot::default()
    });
    assert_eq!(
        outline(&menu),
        [
            "# Needs you",
            "Ben",
            "Pick a license",
            "# Working",
            "Fix the login",
            "# Recent",
            "Read the logs",
            "Finished report",
            "Broken build",
            "---",
            "New Chat",
            "Capture Appshot…",
            "Interns >",
            "  Ada",
            "  Ben",
            "---",
            "Open Zuse",
            "Settings…",
            "---",
            "Quit Zuse",
        ]
    );
}

#[test]
fn a_menu_with_nothing_to_list_has_only_actions() {
    assert_eq!(
        outline(&english(Snapshot::default())),
        [
            "New Chat",
            "---",
            "Open Zuse",
            "Settings…",
            "---",
            "Quit Zuse"
        ]
    );
}

#[test]
fn recent_chats_are_the_three_used_last() {
    let ids = ["a", "b", "c", "d"];
    let chats = (0..).zip(ids);
    assert_eq!(
        chats_of(Snapshot {
            chats: chats
                .map(|(i, id)| chat(id, ChatIndicator::Idle, 10 - i))
                .collect(),
            ..Snapshot::default()
        }),
        ["# Recent", "d", "c", "b"]
    );
}

#[test]
fn a_long_section_says_how_many_it_leaves_out_and_opens_zuse() {
    let ids: Vec<_> = (0..7).map(|i| format!("chat {i}")).collect();
    let waiting = |count: usize| Snapshot {
        chats: ids[..count]
            .iter()
            .map(|id| chat(id, ChatIndicator::AwaitingInput, 0))
            .collect(),
        ..Snapshot::default()
    };
    assert_eq!(chats_of(waiting(5)).len(), 1 + 5);
    let lines = ["# Needs you", "chat 0", "chat 1", "chat 2", "chat 3"];
    assert_eq!(
        chats_of(waiting(6)),
        [&lines[..], &["2 more…"][..]].concat()
    );

    let menu = english(waiting(7));
    let more = rows(&menu)[4];
    assert_eq!(
        (more.label.as_str(), &more.action),
        ("3 more…", &Action::OpenZuse)
    );
}

#[test]
fn a_row_opens_its_chat_on_its_computer_in_its_window() {
    let menu = english(Snapshot {
        window: Some(7),
        chats: vec![Chat {
            computer: "studio",
            ..chat("c1", ChatIndicator::Working, 0)
        }],
        interns: vec![intern("Ada", Mood::Resting)],
        ..Snapshot::default()
    });
    let link = |computer: &str, chat: &str| {
        Action::OpenChat(ChatLink {
            window: Some(7),
            computer: computer.to_owned(),
            chat: chat.to_owned(),
        })
    };
    let rows = rows(&menu);
    assert_eq!(rows[0].action, link("studio", "c1"));
    let ada = rows.iter().find(|row| row.label == "Ada").unwrap();
    assert_eq!(ada.action, link("", "Ada"));
    assert!(ada.face.is_some());
}

#[test]
fn appshots_are_offered_only_where_they_work() {
    let appshot_row = |appshots| {
        let menu = english(Snapshot {
            appshots,
            ..Snapshot::default()
        });
        let row = rows(&menu)[1];
        (row.label.clone(), row.shortcut.clone(), row.action.clone())
    };
    let shortcut = Some(Shortcut {
        key: "space".to_owned(),
        control: true,
        alt: true,
        shift: false,
        platform: false,
    });
    assert_eq!(
        appshot_row(Appshots::On {
            shortcut: shortcut.clone()
        }),
        (
            "Capture Appshot…".to_owned(),
            shortcut,
            Action::CaptureAppshot
        )
    );
    assert_eq!(
        appshot_row(Appshots::NotSetUp),
        ("Set Up Appshots…".to_owned(), None, Action::SetUpAppshots)
    );
    assert_eq!(appshot_row(Appshots::Unavailable).2, Action::OpenZuse);
}

#[test]
fn titles_fit_on_one_menu_line() {
    let titled = |title| {
        chats_of(Snapshot {
            chats: vec![Chat {
                title,
                ..chat("c1", ChatIndicator::Idle, 0)
            }],
            ..Snapshot::default()
        })
        .remove(1)
    };
    assert_eq!(titled(None), "Untitled chat");
    assert_eq!(titled(Some(" \n ")), "Untitled chat");
    assert_eq!(titled(Some("Fix\n the\tnav ")), "Fix the nav");
    let exact = "é".repeat(MAX_LABEL_CHARS);
    assert_eq!(titled(Some(&exact)), exact);
    let long = "Find out why the cloud computer drops its terminal panes";
    assert_eq!(titled(Some(long)), "Find out why the cloud computer drops…");
}

#[test]
fn every_language_has_its_own_words() {
    let snapshot = || Snapshot {
        chats: vec![chat("c1", ChatIndicator::Working, 0)],
        ..Snapshot::default()
    };
    let german = outline(&menu(snapshot(), &Localizer::new(Locale::De)));
    assert_eq!(german[0], "# In Arbeit");
    assert_eq!(german.last().unwrap(), "Zuse beenden");
}
