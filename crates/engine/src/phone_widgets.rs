//! The widgets agents made on this computer for a phone's Home Screen (see
//! [`zuse_protocol::phone_widgets`]).

use crate::new_id;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use zuse_protocol::phone_widgets::{MAX_WIDGETS, PhoneWidget, SaveWidget, WidgetList};

#[derive(Clone)]
pub struct PhoneWidgets {
    /// Shared by every workspace profile of this computer. Locked while it
    /// is read and written back.
    path: Arc<Mutex<PathBuf>>,
}

impl PhoneWidgets {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            path: Arc::new(Mutex::new(data_dir.join("phone-widgets.json"))),
        }
    }

    pub fn list(&self) -> Result<WidgetList> {
        read(&self.path.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Makes a widget, or replaces the one `save` names. One that another
    /// computer made, or that was deleted, is made again under its id: an
    /// automation that keeps it current can run anywhere.
    pub fn save(&self, save: SaveWidget) -> Result<PhoneWidget> {
        save.check().map_err(anyhow::Error::msg)?;
        let path = self.path.lock().unwrap_or_else(PoisonError::into_inner);
        let mut list = read(&path)?;
        let replaced = save
            .id
            .as_ref()
            .and_then(|id| list.widgets.iter().position(|widget| widget.id == *id))
            .map(|index| list.widgets.remove(index));
        anyhow::ensure!(
            list.widgets.len() < MAX_WIDGETS,
            "This computer has {MAX_WIDGETS} widgets already. Replace or delete one."
        );
        let now = chrono::Utc::now().timestamp_millis();
        let widget = PhoneWidget {
            id: save.id.unwrap_or_else(|| format!("widget-{}", new_id())),
            title: save.title,
            items: save.items,
            chat_id: save.chat_id,
            updated_at: replaced.map_or(now, |before| now.max(before.updated_at + 1)),
        };
        list.widgets.insert(0, widget.clone());
        write(&path, &list)?;
        Ok(widget)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let path = self.path.lock().unwrap_or_else(PoisonError::into_inner);
        let mut list = read(&path)?;
        let before = list.widgets.len();
        list.widgets.retain(|widget| widget.id != id);
        anyhow::ensure!(
            list.widgets.len() < before,
            "This computer has no widget with that id."
        );
        write(&path, &list)
    }
}

/// The UI block that shows `widget` in its chat.
pub(crate) fn card(widget: &PhoneWidget) -> Result<String> {
    let json = serde_json::to_string(widget)?;
    Ok(format!(
        "root = PhoneWidget({})",
        serde_json::to_string(&json)?
    ))
}

fn read(path: &Path) -> Result<WidgetList> {
    match std::fs::read(path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).context("The widgets of this computer are unreadable.")
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(WidgetList::default()),
        Err(error) => Err(error).context("The widgets of this computer could not be read."),
    }
}

fn write(path: &Path, list: &WidgetList) -> Result<()> {
    // Whole or not at all: a file cut short would lose every widget.
    let next = path.with_extension("next");
    crate::auth::write_private(&next, &serde_json::to_vec(list)?)
        .and_then(|()| std::fs::rename(&next, path))
        .context("This computer could not save the widget.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::phone_widgets::{TextStyle, Tone, WidgetItem};

    fn save(title: &str, id: Option<&str>) -> SaveWidget {
        SaveWidget {
            chat_id: "chat".into(),
            id: id.map(str::to_owned),
            title: title.into(),
            items: vec![WidgetItem::Text {
                text: "3 open \"now\"".into(),
                style: TextStyle::Body,
                tone: Tone::Neutral,
            }],
        }
    }

    fn titles(widgets: &PhoneWidgets) -> Vec<String> {
        let list = widgets.list().unwrap().widgets;
        list.into_iter().map(|widget| widget.title).collect()
    }

    #[test]
    fn a_widget_is_replaced_by_its_id_and_outlives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let widgets = PhoneWidgets::new(dir.path());
        assert!(titles(&widgets).is_empty());
        let first = widgets.save(save("Pull requests", None)).unwrap();
        widgets.save(save("Weather", None)).unwrap();
        let again = widgets
            .save(save("My pull requests", Some(&first.id)))
            .unwrap();
        assert_eq!(again.id, first.id);
        assert!(again.updated_at > first.updated_at);
        let widgets = PhoneWidgets::new(dir.path());
        assert_eq!(titles(&widgets), ["My pull requests", "Weather"]);
        widgets.delete(&first.id).unwrap();
        assert_eq!(titles(&widgets), ["Weather"]);
        assert!(widgets.delete(&first.id).is_err());
    }

    #[test]
    fn a_widget_of_another_computer_can_be_kept_current_here() {
        let dir = tempfile::tempdir().unwrap();
        let widgets = PhoneWidgets::new(dir.path());
        let id = format!("widget-{}", new_id());
        assert_eq!(widgets.save(save("Weather", Some(&id))).unwrap().id, id);
    }

    #[test]
    fn a_refused_widget_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let widgets = PhoneWidgets::new(dir.path());
        assert!(widgets.save(save("", None)).is_err());
        for index in 0..MAX_WIDGETS {
            widgets
                .save(save(&format!("Widget {index}"), None))
                .unwrap();
        }
        let error = widgets.save(save("One more", None)).unwrap_err();
        assert!(error.to_string().contains("Replace or delete one"));
        let list = widgets.list().unwrap().widgets;
        assert_eq!(list.len(), MAX_WIDGETS);
        widgets
            .save(save("Still replaces", Some(&list[0].id)))
            .unwrap();
    }

    #[test]
    fn the_card_says_what_was_saved() {
        let dir = tempfile::tempdir().unwrap();
        let widget = PhoneWidgets::new(dir.path())
            .save(save("Pull requests", None))
            .unwrap();
        let spec = zuse_ui_block::parse(&card(&widget).unwrap()).unwrap();
        let zuse_ui_block::Component::PhoneWidget { widget: json } = spec.root else {
            panic!("not a widget card");
        };
        assert_eq!(serde_json::from_str::<PhoneWidget>(&json).unwrap(), widget);
    }
}
