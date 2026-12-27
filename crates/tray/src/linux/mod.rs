//! The tray on Linux: a StatusNotifierItem on the session bus. The panel draws
//! the icon and reads the menu from the same connection. KDE Plasma, Xfce and
//! most others take such icons, GNOME with the AppIndicator extension that
//! Ubuntu ships. On a panel that does not, there is no tray.

use std::path::Path;
use std::pin::pin;
use std::time::Duration;

use enumflags2::BitFlags;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use futures::executor::block_on;
use futures::future::select;
use futures::{StreamExt as _, stream};
use zbus::Connection;
use zbus::connection::Builder;
use zbus::fdo::DBusProxy;
use zbus::names::BusName;
use zbus::zvariant::ObjectPath;

use crate::{Action, Event, Item, icons};

mod menu_bar;
use menu_bar::MenuBar;

#[cfg(test)]
mod tests;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
/// Where every panel looks for the icon.
const ICON_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const APP_PATH: &str = "/sh/zuse/app";
const APP_INTERFACE: &str = "sh.zuse.app";
/// The longest wait for a panel, or for the Zuse that runs already.
const REPLY_TIME: Duration = Duration::from_secs(3);

pub(crate) struct Tray {
    menus: UnboundedSender<Vec<Item>>,
}

impl Tray {
    pub(crate) fn start(data_dir: &Path, events: UnboundedSender<Event>) -> Self {
        Self::on(Builder::session, bus_name(data_dir), events)
    }

    /// `bus` is the session bus, or a test's own.
    fn on(
        bus: impl FnOnce() -> zbus::Result<Builder<'static>> + Send + 'static,
        name: String,
        events: UnboundedSender<Event>,
    ) -> Self {
        let (menus, shown) = mpsc::unbounded();
        let run = move || {
            let ended = bus().and_then(|bus| block_on(run(bus, &name, shown, &events)));
            if let Err(error) = ended {
                tracing::info!(%error, "no tray on this session bus");
            }
            let _ = events.unbounded_send(Event::Shown(false));
        };
        let thread = std::thread::Builder::new().name("zuse-tray".to_owned());
        if let Err(error) = thread.spawn(run) {
            tracing::warn!(%error, "could not start the tray");
        }
        Self { menus }
    }

    pub(crate) fn show(&self, menu: Vec<Item>) {
        let _ = self.menus.unbounded_send(menu);
    }
}

pub(crate) fn hand_over(data_dir: &Path, url: &str) -> bool {
    let bus = Builder::session();
    bus.and_then(|bus| block_on(ask_to_open(bus, &bus_name(data_dir), url)))
        .unwrap_or(false)
}

/// Asks the Zuse called `name` to open a window. An error when there is none.
async fn ask_to_open(bus: Builder<'_>, name: &str, url: &str) -> zbus::Result<bool> {
    let bus = bus.method_timeout(REPLY_TIME).build().await?;
    let reply = bus.call_method(Some(name), APP_PATH, Some(APP_INTERFACE), "Open", &url);
    reply.await?.body().deserialize()
}

/// The name one process per data directory has on the bus.
fn bus_name(data_dir: &Path) -> String {
    format!("sh.zuse.app.tray-{}", crate::instance(data_dir))
}

/// Shows the icon with the latest of `menus`, until that ends or the bus does.
async fn run(
    bus: Builder<'_>,
    name: &str,
    mut menus: UnboundedReceiver<Vec<Item>>,
    events: &UnboundedSender<Event>,
) -> zbus::Result<()> {
    let bus = bus
        .method_timeout(REPLY_TIME)
        .serve_at(MENU_PATH, MenuBar::new(events.clone()))?
        .serve_at(APP_PATH, App(events.clone()))?
        .build()
        .await?;
    let menu_bar = bus.object_server().interface(MENU_PATH).await?;
    let mut show_next = async || {
        let Some(menu) = menus.next().await else {
            return Ok(false);
        };
        MenuBar::show(&menu_bar, menu).await?;
        zbus::Result::Ok(true)
    };
    // The icon waits for its first menu. GNOME reads the menu when the icon
    // comes, and never opens one that was empty then.
    if !show_next().await? {
        return Ok(());
    }
    let show = async {
        while show_next().await? {}
        Ok(())
    };
    select(pin!(show), pin!(keep_icon_up(&bus, name, events)))
        .await
        .factor_first()
        .0
}

/// Gives the icon to every panel that comes, and says when it can be seen.
async fn keep_icon_up(
    bus: &Connection,
    name: &str,
    events: &UnboundedSender<Event>,
) -> zbus::Result<()> {
    let dbus = DBusProxy::new(bus).await?;
    let watcher = WatcherProxy::new(bus).await?;
    let mut owners = stream::select(
        dbus.receive_name_owner_changed_with_args(&[(0, name)])
            .await?,
        dbus.receive_name_owner_changed_with_args(&[(0, WATCHER)])
            .await?,
    );
    let mut panels = stream::select(
        watcher
            .receive_status_notifier_host_registered()
            .await?
            .map(drop),
        watcher
            .receive_status_notifier_host_unregistered()
            .await?
            .map(drop),
    );
    // Without flags this waits in line while another Zuse on the same data has
    // the name.
    bus.request_name_with_flags(name, BitFlags::empty()).await?;

    let register = async || {
        let owner = dbus.get_name_owner(BusName::try_from(name)?).await?;
        if bus.unique_name() != Some(&owner) {
            return Ok(false);
        }
        // Not sooner, because some panels search the bus for icons.
        bus.object_server()
            .at(ICON_PATH, Icon(events.clone()))
            .await?;
        watcher.register_status_notifier_item(name).await?;
        zbus::Result::Ok(true)
    };
    let (mut registered, mut shown) = (false, false);
    loop {
        futures::select! {
            _ = owners.select_next_some() => registered = register().await.unwrap_or(false),
            _ = panels.select_next_some() => {}
            complete => return Ok(()),
        }
        let seen = registered
            && watcher
                .is_status_notifier_host_registered()
                .await
                .unwrap_or(false);
        if seen != shown {
            shown = seen;
            let _ = events.unbounded_send(Event::Shown(shown));
        }
    }
}

/// Where panels learn about icons. Each panel is a "host" of it.
#[zbus::proxy(
    interface = "org.kde.StatusNotifierWatcher",
    default_service = "org.kde.StatusNotifierWatcher",
    default_path = "/StatusNotifierWatcher"
)]
trait Watcher {
    fn register_status_notifier_item(&self, service: &str) -> zbus::Result<()>;

    #[zbus(property(emits_changed_signal = "false"))]
    fn is_status_notifier_host_registered(&self) -> zbus::Result<bool>;

    #[zbus(signal)]
    fn status_notifier_host_registered(&self) -> zbus::Result<()>;

    #[zbus(signal)]
    fn status_notifier_host_unregistered(&self) -> zbus::Result<()>;
}

struct Icon(UnboundedSender<Event>);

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

    /// Several sizes of the icon: width, height, and the pixels from the top
    /// left, each as alpha, red, green, blue.
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        let sizes = [22, 24, 32, 48, 64];
        let tiles = sizes.into_iter().filter_map(icons::tile);
        tiles
            .map(|tile| {
                let pixels = tile.pixels().iter().flat_map(|pixel| {
                    let color = pixel.demultiply();
                    [color.alpha(), color.red(), color.green(), color.blue()]
                });
                (tile.width() as i32, tile.height() as i32, pixels.collect())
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
        let _ = self.0.unbounded_send(Event::Picked(Action::OpenZuse));
    }

    fn secondary_activate(&self, x: i32, y: i32) {
        self.activate(x, y);
    }

    /// The panel shows the menu itself.
    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}
}

/// What a second Zuse on the same data asks this one.
struct App(UnboundedSender<Event>);

#[zbus::interface(name = "sh.zuse.app")]
impl App {
    /// Whether this process opens a window for the one that calls.
    async fn open(&self, url: String) -> bool {
        crate::launched(&self.0, url).await
    }
}
