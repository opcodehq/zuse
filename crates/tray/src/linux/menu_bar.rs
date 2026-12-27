//! The menu as a panel reads it, over com.canonical.dbusmenu: entries with a
//! number, properties and further entries in them.

use std::collections::{BTreeMap, HashMap, HashSet};

use futures::channel::mpsc::UnboundedSender;
use zbus::fdo;
use zbus::object_server::{InterfaceRef, SignalEmitter};
use zbus::zvariant::{OwnedValue, Value};

use crate::{Event, Item, Row, icons};

/// The number of the menu itself.
const ROOT: i32 = 0;
/// A menu's 16 to 24 pixels on a screen scaled to 200%.
const FACE_PX: u32 = 48;

type Properties = HashMap<&'static str, Value<'static>>;
/// An entry's number, its properties, and the entries in it as more of these.
type Layout = (i32, Properties, Vec<Value<'static>>);

/// The numbers of the entries in the menu and in each submenu, by the number of
/// what they are in.
type Numbers = BTreeMap<i32, Vec<i32>>;

pub(super) struct MenuBar {
    events: UnboundedSender<Event>,
    /// The entries by their numbers. A number is never used again, so that a
    /// panel can keep the entries it has.
    entries: HashMap<i32, Item>,
    layout: Numbers,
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
            layout: BTreeMap::from([(ROOT, Vec::new())]),
            last: ROOT,
            revision: 0,
        }
    }

    /// Takes over `menu` and tells the panels what to read again.
    pub(super) async fn show(this: &InterfaceRef<Self>, menu: Vec<Item>) -> zbus::Result<()> {
        let (revision, changed) = this.get_mut().await.replace(menu);
        for parent in changed {
            Self::layout_updated(this.signal_emitter(), revision, parent).await?;
        }
        Ok(())
    }

    /// Takes over `menu`. Returns its revision, and the numbers of what now has
    /// other entries in it.
    fn replace(&mut self, menu: Vec<Item>) -> (u32, Vec<i32>) {
        let before = std::mem::take(&mut self.layout);
        // What leaves the menu now stays known for one more layout, because a
        // click on it may be on its way.
        let shown: HashSet<i32> = before.values().flatten().copied().collect();
        self.entries.retain(|number, _| shown.contains(number));
        self.arrange(ROOT, menu, &before);
        self.revision += 1;
        let changed = self.layout.iter();
        let changed = changed.filter(|(parent, entries)| before.get(parent) != Some(entries));
        (self.revision, changed.map(|(parent, _)| *parent).collect())
    }

    /// Puts `items` in `parent`. Those that stay from `before` keep their
    /// numbers.
    fn arrange(&mut self, parent: i32, items: Vec<Item>, before: &Numbers) {
        let (items, rows): (Vec<_>, Vec<_>) = items.into_iter().map(split_off_rows).unzip();
        let old = before.get(&parent).map_or(&[][..], Vec::as_slice);
        let old_items: Vec<_> = old.iter().map(|number| &self.entries[number]).collect();
        let stay = staying(&old_items, &items.iter().collect::<Vec<_>>());

        let mut numbers = Vec::with_capacity(items.len());
        for ((item, rows), stays) in items.into_iter().zip(rows).zip(stay) {
            let number = match stays {
                Some(place) => old[place],
                None => {
                    self.last += 1;
                    self.entries.insert(self.last, item);
                    self.last
                }
            };
            if let Some(rows) = rows {
                self.arrange(number, rows.into_iter().map(Item::Row).collect(), before);
            }
            numbers.push(number);
        }
        self.layout.insert(parent, numbers);
    }

    fn properties(&self, number: i32) -> Option<Properties> {
        if number == ROOT {
            return Some(HashMap::from([("children-display", "submenu".into())]));
        }
        // A single underscore marks the letter that picks the row.
        let label = |text: &str| ("label", Value::from(text.replace('_', "__")));
        Some(match self.entries.get(&number)? {
            Item::Heading(text) => HashMap::from([
                label(text),
                ("enabled", false.into()),
                // Plasma has titles in its menus, and this asks for one.
                ("x-kde-title", true.into()),
            ]),
            Item::Row(row) => {
                let face = row
                    .face
                    .as_ref()
                    .and_then(|face| icons::face(face, FACE_PX));
                let png = face.and_then(|face| face.encode_png().ok());
                let png = png.map(|png| ("icon-data", png.into()));
                HashMap::from_iter([label(&row.label)].into_iter().chain(png))
            }
            Item::Submenu { label: text, .. } => {
                HashMap::from([label(text), ("children-display", "submenu".into())])
            }
            Item::Separator => HashMap::from([("type", "separator".into())]),
        })
    }

    /// The entry `number` and `depth` levels in it, all of them if negative,
    /// with those of its properties that are in `names`, or all of them.
    fn read(&self, number: i32, depth: i32, names: &[String]) -> Option<Layout> {
        let mut properties = self.properties(number)?;
        properties.retain(|name, _| names.is_empty() || names.iter().any(|n| n == name));
        let entries = self.layout.get(&number).filter(|_| depth != 0);
        let entries = entries.into_iter().flatten();
        let entries = entries.filter_map(|entry| self.read(*entry, depth - 1, names));
        Some((number, properties, entries.map(Value::from).collect()))
    }

    fn click(&self, number: i32, event: &str) {
        if event == "clicked"
            && let Some(Item::Row(row)) = self.entries.get(&number)
        {
            let _ = self
                .events
                .unbounded_send(Event::Picked(row.action.clone()));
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
        let layout = self.read(parent_id, recursion_depth, &property_names);
        Ok((self.revision, layout.ok_or_else(no_such_entry)?))
    }

    fn get_group_properties(
        &self,
        mut ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, Properties)> {
        if ids.is_empty() {
            ids = self.layout.values().flatten().copied().collect();
        }
        let entries = ids.into_iter();
        entries
            .filter_map(|id| self.read(id, 0, &property_names))
            .map(|(id, properties, _)| (id, properties))
            .collect()
    }

    fn get_property(&self, id: i32, name: &str) -> fdo::Result<Value<'static>> {
        let properties = self.properties(id);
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

/// A submenu without its rows, and the rows.
fn split_off_rows(mut item: Item) -> (Item, Option<Vec<Row>>) {
    let rows = match &mut item {
        Item::Submenu { rows, .. } => Some(std::mem::take(rows)),
        Item::Heading(_) | Item::Row(_) | Item::Separator => None,
    };
    (item, rows)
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
    use crate::Action;

    fn row(label: &str, action: Action) -> Item {
        Item::Row(Row {
            label: label.to_owned(),
            face: None,
            shortcut: None,
            action,
        })
    }

    fn submenu(label: &str, rows: &[&str]) -> Item {
        let rows = rows.iter().map(|label| match row(label, Action::NewChat) {
            Item::Row(row) => row,
            _ => unreachable!(),
        });
        Item::Submenu {
            label: label.to_owned(),
            rows: rows.collect(),
        }
    }

    #[test]
    fn an_entry_keeps_its_number_and_a_number_its_entry() {
        let (events, mut picked) = mpsc::unbounded();
        let mut menu = MenuBar::new(events);
        let quit = || row("Quit", Action::Quit);
        let (_, changed) = menu.replace(vec![
            row("First", Action::NewChat),
            Item::Separator,
            submenu("Interns", &["Ada"]),
            Item::Separator,
            quit(),
        ]);
        assert_eq!(changed, [ROOT, 3]);
        assert_eq!(menu.layout[&ROOT], [1, 2, 3, 5, 6]);
        assert_eq!(menu.layout[&3], [4]);

        // One row makes way for another; the rest stay as they are.
        let (revision, changed) = menu.replace(vec![
            row("Second", Action::OpenSettings),
            Item::Separator,
            submenu("Interns", &["Ada"]),
            Item::Separator,
            quit(),
        ]);
        assert_eq!((revision, changed), (2, vec![ROOT]));
        assert_eq!(menu.layout[&ROOT], [7, 2, 3, 5, 6]);

        // A click on the row that has just gone still counts.
        menu.click(1, "clicked");
        assert!(matches!(
            picked.try_recv(),
            Ok(Event::Picked(Action::NewChat))
        ));

        // Only what is in the submenu changes.
        let (_, changed) = menu.replace(vec![
            row("Second", Action::OpenSettings),
            Item::Separator,
            submenu("Interns", &["Ben", "Ada"]),
            Item::Separator,
            quit(),
        ]);
        assert_eq!(changed, [3]);
        assert_eq!(menu.layout[&3], [8, 4]);

        // By now it does not.
        menu.click(1, "clicked");
        assert!(picked.try_recv().is_err());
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
            let layout = &menu.layout[&ROOT];
            panel.retain(|number| layout.contains(number));
            for (place, number) in layout.iter().enumerate() {
                if !panel.contains(number) {
                    panel.insert(place, *number);
                }
            }
            assert_eq!(panel, *layout, "{labels:?}");
        }
        assert_eq!(panel.last(), Some(&5), "what does not move stays");
    }

    #[test]
    fn a_panel_can_read_part_of_the_menu() {
        let mut menu = MenuBar::new(mpsc::unbounded().0);
        menu.replace(vec![submenu("Interns", &["Ada"])]);
        let names = ["type".to_owned(), "children-display".to_owned()];

        let (_, (root, properties, entries)) = menu.get_layout(ROOT, 1, names.to_vec()).unwrap();
        assert_eq!((root, properties.len(), entries.len()), (ROOT, 1, 1));
        let Value::Structure(interns) = &entries[0] else {
            panic!("not an entry");
        };
        assert_eq!(interns.fields()[2], Value::from(Vec::<Value>::new()));

        let all = menu.get_group_properties(Vec::new(), Vec::new());
        let labels: Vec<_> = all.iter().map(|(id, of)| (*id, &of["label"])).collect();
        assert_eq!(labels, [(1, &"Interns".into()), (2, &"Ada".into())]);
        assert!(menu.get_layout(9, -1, Vec::new()).is_err());
        assert!(menu.get_property(2, "icon-data").is_err());
        assert_eq!(
            menu.event_group(vec![(
                9,
                "opened".to_owned(),
                Value::from(0).try_into().unwrap(),
                0
            )]),
            [9]
        );
    }
}
