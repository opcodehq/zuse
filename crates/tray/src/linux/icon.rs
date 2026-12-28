//! The icon as a panel reads it, over org.kde.StatusNotifierItem.

use std::path::Path;

use futures::channel::mpsc::UnboundedSender;
use zbus::zvariant::ObjectPath;

use super::MENU_PATH;
use crate::icons::{self, MARGIN};
use crate::{Action, Event};

/// The name of the icon's file. Panels draw one with this ending in the colour
/// of their own icons.
const NAME: &str = "zuse-symbolic";
/// Shows on a light panel and on a dark one.
const GREY: &str = "#888";

#[derive(Clone)]
pub(super) struct Icon {
    events: UnboundedSender<Event>,
    /// The full path of the file's folder, or None if it could not be written.
    folder: Option<String>,
}

impl Icon {
    /// Writes the icon's file to `folder` for panels to read.
    pub(super) fn new(folder: &Path, events: UnboundedSender<Event>) -> Self {
        let file = folder.join(NAME).with_extension("svg");
        // Another Zuse may be showing this file, so it is never half written.
        let draft = file.with_extension(std::process::id().to_string());
        let written = std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::write(&draft, svg()))
            .and_then(|()| std::fs::rename(&draft, &file))
            .and_then(|()| folder.canonicalize())
            .inspect_err(|error| tracing::warn!(%error, "could not write the tray icon"));
        let folder = written
            .ok()
            .and_then(|folder| folder.to_str().map(str::to_owned));
        Self { events, folder }
    }
}

/// The mark in grey, which KDE turns into its own colour by writing that into
/// this style.
fn svg() -> String {
    let style = format!(
        r#"<style id="current-color-scheme" type="text/css">.ColorScheme-Text {{ color: {GREY}; }}</style>"#
    );
    let path = format!(r#"{style}<path class="ColorScheme-Text""#);
    icons::logo(MARGIN).replacen("<path", &path, 1)
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Icon {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "zuse"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        "Zuse"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    /// Empty without the file. Some panels show nothing for a name they cannot
    /// find, not even the pixels.
    #[zbus(property)]
    fn icon_name(&self) -> &str {
        self.folder.as_ref().map_or("", |_| NAME)
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> &str {
        self.folder.as_deref().unwrap_or_default()
    }

    /// The icon in grey for a panel that does not read files, in several sizes:
    /// width, height, and the pixels from the top left, each as alpha, red,
    /// green, blue.
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        let sizes = [22, 24, 32, 48, 64];
        let marks = sizes
            .into_iter()
            .filter_map(|px| icons::mark(GREY, MARGIN, px));
        marks
            .map(|mark| {
                let pixels = mark.pixels().iter().flat_map(|pixel| {
                    let color = pixel.demultiply();
                    [color.alpha(), color.red(), color.green(), color.blue()]
                });
                (mark.width() as i32, mark.height() as i32, pixels.collect())
            })
            .collect()
    }

    /// False, so that a click opens Zuse and the menu keeps to the right button.
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'_> {
        ObjectPath::from_static_str_unchecked(MENU_PATH)
    }

    fn activate(&self, _x: i32, _y: i32) {
        let _ = self.events.unbounded_send(Event::Picked(Action::OpenZuse));
    }

    fn secondary_activate(&self, x: i32, y: i32) {
        self.activate(x, y);
    }

    /// The panel shows the menu itself.
    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}
}

#[cfg(test)]
mod tests {
    use futures::channel::mpsc;

    use super::*;

    #[test]
    fn the_file_is_the_mark_in_grey_or_in_the_colour_kde_writes_into_it() {
        let drawn = |svg: &str| icons::draw("0 0 24 24", svg, 32).unwrap();
        assert_eq!(drawn(&svg()), icons::mark(GREY, MARGIN, 32).unwrap());
        let light = svg().replace(GREY, "#fcfcfc");
        assert_eq!(drawn(&light), icons::mark("#fcfcfc", MARGIN, 32).unwrap());
    }

    #[test]
    fn without_its_file_the_icon_has_only_pixels() {
        let icon = Icon::new(Path::new("/dev/null/tray"), mpsc::unbounded().0);
        assert_eq!([icon.icon_name(), icon.icon_theme_path()], [""; 2]);
        assert!(!icon.icon_pixmap().is_empty());
    }
}
