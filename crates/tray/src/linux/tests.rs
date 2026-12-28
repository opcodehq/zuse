//! Against a bus of the test's own, so nothing shows on the desktop's panel.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use super::*;
use crate::{Action, Row};

const NAME: &str = "sh.zuse.app.tray-test";

struct Bus {
    daemon: Child,
    address: String,
    data: TempDir,
}

impl Bus {
    fn start() -> Self {
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("these tests need dbus-daemon");
        let mut address = String::new();
        let mut output = BufReader::new(daemon.stdout.take().unwrap());
        output.read_line(&mut address).unwrap();
        Self {
            daemon,
            address: address.trim().to_owned(),
            data: TempDir::new().unwrap(),
        }
    }

    fn builder(&self) -> Builder<'static> {
        Builder::address(self.address.as_str()).unwrap()
    }

    /// Starts a Zuse's tray, which has no menu yet.
    fn connect(&self) -> (Tray, Events) {
        let (events, received) = mpsc::unbounded();
        let address = self.address.clone();
        let bus = move || Builder::address(address.as_str());
        let folder = self.data.path().join("tray");
        let tray = Tray::on(bus, NAME.to_owned(), folder, events);
        (tray, Events(received))
    }

    /// Starts one that only quits, and waits until it has the icon or waits
    /// for it.
    fn tray(&self) -> (Tray, Events) {
        let waiting = self.in_line();
        let (tray, events) = self.connect();
        tray.show(vec![Item::Row(row("Quit Zuse", Action::Quit))]);
        wait_for("tray", || (self.in_line() > waiting).then_some(()));
        (tray, events)
    }

    /// How many processes have the icon's name or wait for it.
    fn in_line(&self) -> usize {
        let queue = async {
            let bus = self.builder().build().await?;
            let name = NAME.try_into()?;
            Ok(DBusProxy::new(&bus).await?.list_queued_owners(name).await?)
        };
        let queue: zbus::Result<Vec<_>> = block_on(queue);
        queue.map_or(0, |queue| queue.len())
    }

    /// Asks the Zuse on this bus to open a window, as a second one would.
    fn open(&self, url: &str) -> bool {
        block_on(ask_to_open(self.builder(), NAME, url)).unwrap_or(false)
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

struct Events(UnboundedReceiver<Event>);

impl Events {
    fn next(&mut self) -> Event {
        wait_for("event", || self.0.try_recv().ok())
    }

    fn shown(&mut self) -> bool {
        match self.next() {
            Event::Shown(shown) => shown,
            _ => panic!("expected to hear whether the icon can be seen"),
        }
    }

    fn picked(&mut self) -> Action {
        match self.next() {
            Event::Picked(action) => action,
            _ => panic!("expected a pick"),
        }
    }

    fn launched(&mut self) -> crate::Launch {
        match self.next() {
            Event::Launched(launch) => launch,
            _ => panic!("expected a second start"),
        }
    }
}

fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A panel that takes icons and reads them, as a real one does.
struct Panel {
    bus: Connection,
    icons: UnboundedReceiver<String>,
}

struct Icons(UnboundedSender<String>);

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Icons {
    fn register_status_notifier_item(&self, service: String) {
        let _ = self.0.unbounded_send(service);
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }
}

#[zbus::proxy(
    interface = "org.kde.StatusNotifierItem",
    default_path = "/StatusNotifierItem"
)]
trait IconOnPanel {
    fn activate(&self, x: i32, y: i32) -> zbus::Result<()>;

    #[zbus(property)]
    fn icon_name(&self) -> zbus::Result<String>;

    #[zbus(property)]
    fn icon_theme_path(&self) -> zbus::Result<String>;

    #[zbus(property)]
    fn icon_pixmap(&self) -> zbus::Result<Vec<(i32, i32, Vec<u8>)>>;

    #[zbus(property)]
    fn menu(&self) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(interface = "com.canonical.dbusmenu")]
trait MenuOnPanel {
    #[allow(clippy::type_complexity)]
    fn get_layout(
        &self,
        parent: i32,
        depth: i32,
        names: &[&str],
    ) -> zbus::Result<(u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>))>;

    fn event(&self, id: i32, event: &str, data: &Value<'_>, time: u32) -> zbus::Result<()>;
}

impl Panel {
    fn on(bus: &Bus) -> Self {
        let (given, icons) = mpsc::unbounded();
        let panel = bus
            .builder()
            .serve_at("/StatusNotifierWatcher", Icons(given))
            .and_then(|panel| panel.name(WATCHER))
            .unwrap();
        let bus = block_on(panel.build()).unwrap();
        Self { bus, icons }
    }

    /// The icon this panel was given last.
    fn icon(&mut self) -> IconOnPanelProxy<'static> {
        let service = wait_for("icon", || self.icons.try_recv().ok());
        let icon = IconOnPanelProxy::new(&self.bus, service);
        block_on(icon).unwrap()
    }

    fn menu(&self, icon: &IconOnPanelProxy<'_>) -> MenuOnPanelProxy<'static> {
        let service = icon.inner().destination().to_owned();
        let menu = async { MenuOnPanelProxy::new(&self.bus, service, icon.menu().await?).await };
        block_on(menu).unwrap()
    }
}

/// The entries of the menu with their numbers.
fn read(menu: &MenuOnPanelProxy<'_>) -> Vec<(i32, String)> {
    let (_, (_, _, entries)) = block_on(menu.get_layout(0, -1, &[])).unwrap();
    entries.iter().map(|entry| outline(entry)).collect()
}

fn outline(entry: &Value<'_>) -> (i32, String) {
    let Value::Structure(entry) = entry else {
        panic!("not an entry");
    };
    let [
        Value::I32(id),
        Value::Dict(properties),
        Value::Array(entries),
    ] = entry.fields()
    else {
        panic!("not an entry");
    };
    let text = |name: &str| properties.get::<_, String>(&name).unwrap();
    let label = text("label").unwrap_or_default();
    let enabled = properties
        .get::<_, bool>(&"enabled")
        .unwrap()
        .unwrap_or(true);
    let line = match text("type").as_deref() {
        Some("separator") => "---".to_owned(),
        _ if !enabled => format!("# {label}"),
        _ => label,
    };
    assert!(entries.is_empty(), "entries in {line}");
    (*id, line)
}

fn row(label: &str, action: Action) -> Row {
    Row {
        label: label.to_owned(),
        face: None,
        shortcut: None,
        action,
    }
}

#[test]
fn a_panel_shows_the_menu_and_sends_back_what_is_picked() {
    let bus = Bus::start();
    let mut panel = Panel::on(&bus);
    let (tray, mut events) = bus.tray();
    assert!(events.shown());
    let icon = panel.icon();
    assert_eq!(icon.inner().destination().as_str(), NAME);

    tray.show(vec![
        Item::Heading("Working".to_owned()),
        Item::Row(row("Fix read_file", Action::NewChat)),
        Item::Separator,
        Item::Submenu {
            label: "Interns".to_owned(),
            rows: vec![row("Ada", Action::OpenSettings)],
            action: Action::OpenInterns,
        },
        Item::Separator,
        Item::Row(row("Quit Zuse", Action::Quit)),
    ]);
    let menu = panel.menu(&icon);
    let entries = wait_for("menu", || Some(read(&menu)).filter(|menu| menu.len() > 1));
    let lines: Vec<_> = entries.iter().map(|(_, line)| line.as_str()).collect();
    assert_eq!(
        lines,
        [
            "# Working",
            "Fix read__file",
            "---",
            "Interns",
            "---",
            "Quit Zuse",
        ]
    );

    let number = |line: usize| entries[line].0;
    block_on(async {
        menu.event(number(3), "hovered", &0.into(), 0).await?;
        menu.event(number(3), "clicked", &0.into(), 0).await?;
        menu.event(number(0), "clicked", &0.into(), 0).await?;
        icon.activate(0, 0).await
    })
    .unwrap();
    assert_eq!(events.picked(), Action::OpenInterns);
    assert_eq!(events.picked(), Action::OpenZuse);
}

#[test]
fn the_icon_comes_with_a_menu() {
    let bus = Bus::start();
    let mut panel = Panel::on(&bus);
    let (tray, _events) = bus.connect();
    std::thread::sleep(Duration::from_millis(200));
    assert!(panel.icons.try_recv().is_err(), "an icon without a menu");
    tray.show(vec![Item::Row(row("Quit Zuse", Action::Quit))]);
    let icon = panel.icon();
    assert_eq!(read(&panel.menu(&icon))[0].1, "Quit Zuse");
}

#[test]
fn a_panel_gets_the_icon_as_a_file_and_as_pixels() {
    let bus = Bus::start();
    let mut panel = Panel::on(&bus);
    let _tray = bus.tray();
    let icon = panel.icon();
    let file = async {
        let (folder, name) = (icon.icon_theme_path().await?, icon.icon_name().await?);
        zbus::Result::Ok(Path::new(&folder).join(name).with_extension("svg"))
    };
    let file = block_on(file).unwrap();
    // Panels draw a file with this ending in the colour of their own icons.
    assert!(file.ends_with("zuse-symbolic.svg"));
    assert!(std::fs::read_to_string(file).unwrap().contains("<svg"));

    let sizes = block_on(icon.icon_pixmap()).unwrap();
    assert!(!sizes.is_empty());
    for (width, height, pixels) in sizes {
        assert_eq!(pixels.len() as i32, width * height * 4);
        let pixel = |x: i32, y: i32| {
            let start = (y * width + x) as usize * 4;
            <[u8; 4]>::try_from(&pixels[start..start + 4]).unwrap()
        };
        assert_eq!(pixel(width / 2, 0)[0], 0, "a clear edge");
        assert_eq!(pixel(width / 2, height / 4), [255, 136, 136, 136]);
    }
}

#[test]
fn the_icon_shows_while_there_is_a_panel_for_it() {
    let bus = Bus::start();
    let (tray, mut events) = bus.tray();
    let mut panel = Panel::on(&bus);
    assert!(events.shown());
    drop(panel);
    assert!(!events.shown());
    panel = Panel::on(&bus);
    assert!(events.shown());
    panel.icon();

    drop(tray);
    assert!(!events.shown());
    // The bus hears of it a moment later.
    wait_for("free name", || (bus.in_line() == 0).then_some(()));
}

#[test]
fn a_second_start_asks_the_zuse_that_runs_to_open_a_window() {
    let bus = Bus::start();
    assert!(!bus.open(""));
    let (_tray, mut events) = bus.tray();
    std::thread::scope(|scope| {
        let second = scope.spawn(|| bus.open("zuse://chat/1"));
        let launch = events.launched();
        assert_eq!(launch.url.as_deref(), Some("zuse://chat/1"));
        assert!(launch.accept());
        assert!(second.join().unwrap());

        let second = scope.spawn(|| bus.open(""));
        let launch = events.launched();
        assert_eq!(launch.url, None);
        assert!(launch.accept());
        assert!(second.join().unwrap());

        let second = scope.spawn(|| bus.open(""));
        drop(events.launched());
        assert!(!second.join().unwrap());
    });
}

#[test]
fn a_second_zuse_gets_the_icon_when_the_first_one_ends() {
    let bus = Bus::start();
    let mut panel = Panel::on(&bus);
    let (first, mut first_events) = bus.tray();
    assert!(first_events.shown());
    panel.icon();

    let (_second, mut second_events) = bus.tray();
    assert!(panel.icons.try_recv().is_err());
    drop(first);
    assert!(second_events.shown());
    panel.icon();
}
