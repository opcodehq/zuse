//! The menu as a panel reads it, over com.canonical.dbusmenu: entries with a
//! number and properties.

use std::collections::HashMap;

use futures::channel::mpsc::UnboundedSender;
use zbus::fdo;
use zbus::object_server::{InterfaceRef, SignalEmitter};
use zbus::zvariant::{OwnedValue, Value};

use crate::{Action, Event, Item};

/// The number of the menu itself.
const ROOT: i32 = 0;

type Properties = HashMap<&'static str, Value<'static>>;
/// An entry's number, its properties, and the entries in it as more of these.
type Layout = (i32, Properties, Vec<Value<'static>>);

#[derive(Debug, PartialEq)]
enum Entry {
    Heading(String),
    Row(String, Action),
    Separator,
}

impl From<Item> for Entry {
    fn from(item: Item) -> Self {
        match item {
            Item::Heading(label) => Self::Heading(label),
            Item::Row(row) => Self::Row(row.label, row.action),
            // GNOME unfolds a submenu among the other rows, and puts pictures
            // far from their names.
            Item::Submenu { label, action, .. } => Self::Row(label, action),
            Item::Separator => Self::Separator,
        }
    }
}

pub(super) struct MenuBar {
    events: UnboundedSender<Event>,
    /// The entries by their numbers. A number is never used again, so that a
    /// panel can keep the entries it has.
    entries: HashMap<i32, Entry>,
    /// The numbers of the entries in the menu, from the top.
    layout: Vec<i32>,
    /// The number the last new entry got.
    last: i32,
    /// Counts the layouts.
    revision: u32,
}

impl MenuBar {
    pub(super) fn new(events: UnboundedSender<Event>) -> Self {
        Self {
            events,
            entries: HashMap::new(),
            layout: Vec::new(),
            last: ROOT,
            revision: 0,
        }
    }

    /// Takes over `menu` and tells the panels to read it again if they have to.
    pub(super) async fn show(this: &InterfaceRef<Self>, menu: Vec<Item>) -> zbus::Result<()> {
        let revision = this.get_mut().await.replace(menu);
        if let Some(revision) = revision {
            Self::layout_updated(this.signal_emitter(), revision, ROOT).await?;
        }
        Ok(())
    }

    /// Takes over `menu`. Entries that stay keep their numbers. Returns the new
    /// revision, or None if every entry stays.
    fn replace(&mut self, menu: Vec<Item>) -> Option<u32> {
        let menu: Vec<_> = menu.into_iter().map(Entry::from).collect();
        let shown = self.layout.iter().map(|number| &self.entries[number]);
        let (old, new): (Vec<_>, Vec<_>) = (shown.collect(), menu.iter().collect());
        if old == new {
            return None;
        }
        let stay = staying(&old, &new);
        let before = std::mem::take(&mut self.layout);
        // What leaves the menu now stays known for one more layout, because a
        // click on it may be on its way.
        self.entries.retain(|number, _| before.contains(number));
        for (entry, stays) in menu.into_iter().zip(stay) {
            self.layout.push(match stays {
                Some(place) => before[place],
                None => {
                    self.last += 1;
                    self.entries.insert(self.last, entry);
                    self.last
                }
            });
        }
        self.revision += 1;
        Some(self.revision)
    }

    /// The properties of the entry `number` that are in `names`, or all of them
    /// if that is empty.
    fn properties(&self, number: i32, names: &[String]) -> Option<Properties> {
        // A single underscore marks the letter that picks the row.
        let label = |text: &str| ("label", Value::from(text.replace('_', "__")));
        let mut properties = match self.entries.get(&number) {
            Some(Entry::Heading(text)) => HashMap::from([
                label(text),
                ("enabled", false.into()),
                // Plasma has titles in its menus, and this asks for one.
                ("x-kde-title", true.into()),
            ]),
            Some(Entry::Row(text, _)) => HashMap::from([label(text)]),
            Some(Entry::Separator) => HashMap::from([("type", "separator".into())]),
            None if number == ROOT => HashMap::from([("children-display", "submenu".into())]),
            None => return None,
        };
        properties.retain(|name, _| names.is_empty() || names.iter().any(|n| n == name));
        Some(properties)
    }

    fn click(&self, number: i32, event: &str) {
        if event == "clicked"
            && let Some(Entry::Row(_, action)) = self.entries.get(&number)
        {
            let _ = self.events.unbounded_send(Event::Picked(action.clone()));
        }
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl MenuBar {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> fdo::Result<(u32, Layout)> {
        let entry = |number| -> Option<Layout> {
            let properties = self.properties(number, &property_names)?;
            Some((number, properties, Vec::new()))
        };
        let mut layout = entry(parent_id).ok_or_else(no_such_entry)?;
        if parent_id == ROOT && recursion_depth != 0 {
            let entries = self.layout.iter().filter_map(|number| entry(*number));
            layout.2 = entries.map(Value::from).collect();
        }
        Ok((self.revision, layout))
    }

    fn get_group_properties(
        &self,
        mut ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, Properties)> {
        if ids.is_empty() {
            ids.clone_from(&self.layout);
        }
        let entries = ids.into_iter();
        entries
            .filter_map(|id| Some((id, self.properties(id, &property_names)?)))
            .collect()
    }

    fn get_property(&self, id: i32, name: &str) -> fdo::Result<Value<'static>> {
        let properties = self.properties(id, &[]);
        properties
            .and_then(|mut properties| properties.remove(name))
            .ok_or_else(no_such_entry)
    }

    fn event(&self, id: i32, event_id: &str, _data: Value<'_>, _timestamp: u32) {
        self.click(id, event_id);
    }

    /// Returns the numbers that are not in the menu.
    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        for (id, event, ..) in &events {
            self.click(*id, event);
        }
        let ids = events.into_iter().map(|(id, ..)| id);
        ids.filter(|id| !self.entries.contains_key(id)).collect()
    }

    /// Whether the panel has to read the menu again before it shows it. It is
    /// told of every change as it happens.
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    /// The same for several, and the numbers that are not in the menu.
    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

/// Finds which of the `new` entries are `old` ones that stay, and their places
/// there. No two that stay change order, because GNOME's panel adds and removes
/// entries but fails to move them. Of all ways to do that, the most stay.
fn staying<T: PartialEq>(old: &[T], new: &[T]) -> Vec<Option<usize>> {
    // How many can stay of those from place `o` in `old` and `n` in `new` on.
    let mut most = vec![vec![0; new.len() + 1]; old.len() + 1];
    for o in (0..old.len()).rev() {
        for n in (0..new.len()).rev() {
            most[o][n] = if old[o] == new[n] {
                most[o + 1][n + 1] + 1
            } else {
                most[o + 1][n].max(most[o][n + 1])
            };
        }
    }
    let mut o = 0;
    let stays = |n: usize| {
        while o < old.len() && old[o] != new[n] && most[o + 1][n] >= most[o][n + 1] {
            o += 1;
        }
        (o < old.len() && old[o] == new[n]).then(|| {
            o += 1;
            o - 1
        })
    };
    (0..new.len()).map(stays).collect()
}

fn no_such_entry() -> fdo::Error {
    fdo::Error::InvalidArgs("no such menu entry".to_owned())
}

#[cfg(test)]
mod tests {
    use futures::channel::mpsc;

    use super::*;
    use crate::Row;

    fn row(label: &str, action: Action) -> Item {
        Item::Row(Row {
            label: label.to_owned(),
            face: None,
            shortcut: None,
            action,
        })
    }

    #[test]
    fn an_entry_keeps_its_number_and_a_number_its_entry() {
        let (events, mut picked) = mpsc::unbounded();
        let mut menu = MenuBar::new(events);
        let with = |first| vec![first, Item::Separator, row("Quit", Action::Quit)];
        let mut clicked = |menu: &MenuBar, number| {
            menu.click(number, "clicked");
            picked.try_recv().is_ok()
        };

        assert_eq!(menu.replace(with(row("First", Action::NewChat))), Some(1));
        assert_eq!(menu.layout, [1, 2, 3]);
        assert_eq!(menu.replace(with(row("First", Action::NewChat))), None);

        // One row makes way for another, and the rest stay as they are.
        assert_eq!(menu.replace(with(row("Second", Action::NewChat))), Some(2));
        assert_eq!(menu.layout, [4, 2, 3]);
        assert!(clicked(&menu, 1), "a click that was on its way");

        assert_eq!(menu.replace(with(row("Third", Action::NewChat))), Some(3));
        assert_eq!(menu.layout, [5, 2, 3]);
        assert!(!clicked(&menu, 1), "gone for long");
    }

    #[test]
    fn a_panel_that_cannot_move_entries_still_has_them_in_order() {
        let menus = [
            ["# Recent", "a", "b", "c", "Quit"].as_slice(),
            &["# Working", "b", "# Recent", "a", "c", "Quit"],
            &[
                "# Needs you",
                "b",
                "# Working",
                "c",
                "# Recent",
                "a",
                "Quit",
            ],
            &["# Recent", "c", "b", "a", "Quit"],
        ];
        let mut menu = MenuBar::new(mpsc::unbounded().0);
        let mut panel: Vec<i32> = Vec::new();
        for labels in menus {
            let items = labels.iter().map(|label| match label.strip_prefix("# ") {
                Some(heading) => Item::Heading(heading.to_owned()),
                None => row(label, Action::NewChat),
            });
            menu.replace(items.collect());
            panel.retain(|number| menu.layout.contains(number));
            for (place, number) in menu.layout.iter().enumerate() {
                if !panel.contains(number) {
                    panel.insert(place, *number);
                }
            }
            assert_eq!(panel, menu.layout, "{labels:?}");
        }
        assert_eq!(panel.last(), Some(&5), "what does not move stays");
    }

    #[test]
    fn a_panel_can_read_part_of_the_menu() {
        let mut menu = MenuBar::new(mpsc::unbounded().0);
        menu.replace(vec![row("Quit", Action::Quit)]);
        let names = vec!["type".to_owned(), "children-display".to_owned()];

        let (_, root) = menu.get_layout(ROOT, 1, names).unwrap();
        let quit: Layout = (1, HashMap::new(), Vec::new());
        assert_eq!((root.0, root.1.len()), (ROOT, 1));
        assert_eq!(root.2, [Value::from(quit)]);
        let (_, alone) = menu.get_layout(ROOT, 0, Vec::new()).unwrap();
        assert!(alone.2.is_empty());

        let all = menu.get_group_properties(Vec::new(), Vec::new());
        let label: Properties = HashMap::from([("label", "Quit".into())]);
        assert_eq!(all, [(1, label)]);
        assert!(menu.get_layout(9, -1, Vec::new()).is_err());
        assert!(menu.get_property(1, "type").is_err());
        let data = || OwnedValue::try_from(Value::from(0)).unwrap();
        let opened = |number| (number, "opened".to_owned(), data(), 0);
        assert_eq!(menu.event_group(vec![opened(1), opened(9)]), [9]);
    }
}
