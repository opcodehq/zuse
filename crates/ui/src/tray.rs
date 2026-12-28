//! Zuse in the macOS menu bar, and in the tray on Windows and Linux: keeps the
//! menu in step with the app and does what the user picks from it.
//!
//! On Windows and Linux Zuse stays in the tray when its last window closes, and
//! its agents work on until the user picks Quit Zuse. A desktop that does not
//! show the icon would leave no way back, so there the last window ends Zuse.

use std::path::Path;
use std::time::Duration;

use futures::StreamExt as _;
use gpui::{App, Global, QuitMode, Subscription, Task};
use zuse_i18n::messages::native as msg;
use zuse_tray::{Action, ChatLink, Event, Tray};

use crate::session_alerts::SessionAlerts;
use crate::shell::{SettingsSection, Shell, windowless_tray_menu};
use crate::{ReopenState, activate_window, front_window, settings};

/// How long changes gather before the menu and alerts are made again. An agent
/// at work changes something many times a second.
const GATHER: Duration = Duration::from_millis(250);

struct AppTray {
    /// These go before the tray, which may be waiting for an answer to an event.
    _events: Task<()>,
    _subscriptions: [Subscription; 4],
    tray: Tray,
    /// Whether the icon can be seen, so that Zuse can do without a window.
    shown: bool,
    refresh: Task<()>,
    /// Follows the chats all the time, and speaks while no window is open.
    alerts: SessionAlerts,
}

impl Global for AppTray {}

/// Puts the icon up until Zuse quits. This goes before the first window, whose
/// changes the menu follows as well.
pub(crate) fn start(data_dir: &Path, cx: &mut App) {
    let (tray, mut events) = Tray::start(data_dir);
    let events = cx.spawn(async move |cx| {
        while let Some(event) = events.next().await {
            cx.update(|cx| receive(event, cx));
        }
    });
    let state = cx.global::<ReopenState>().state.clone();
    let subscriptions = [
        cx.observe(&state, |_, cx| changed(cx)),
        cx.observe_new(|_: &mut Shell, _, cx| cx.observe_self(|_, cx| changed(cx)).detach()),
        cx.observe_global::<settings::SettingsStore>(changed),
        cx.on_window_closed(|cx, _| {
            changed(cx);
            if cx.windows().is_empty() {
                say_zuse_stays(cx);
            }
        }),
    ];
    cx.set_global(AppTray {
        _events: events,
        _subscriptions: subscriptions,
        tray,
        shown: false,
        refresh: Task::ready(()),
        alerts: SessionAlerts::default(),
    });
    // The engine can take a while to stop. The icon does not wait for that.
    cx.on_app_quit(|cx| {
        cx.remove_global::<AppTray>();
        async {}
    })
    .detach();
}

/// Makes the menu and alerts again, once what changes together has changed.
fn changed(cx: &mut App) {
    if !cx
        .try_global::<AppTray>()
        .is_some_and(|tray| tray.refresh.is_ready())
    {
        return;
    }
    let refresh = cx.spawn(async move |cx| {
        cx.background_executor().timer(GATHER).await;
        cx.update(|cx| {
            show_menu(cx);
            alert(cx);
        });
    });
    cx.global_mut::<AppTray>().refresh = refresh;
}

fn show_menu(cx: &mut App) {
    let menu = match front_window(cx) {
        Some(window) => window.read_with(cx, |shell, cx| shell.tray_menu(window.window_id(), cx)),
        None => {
            let state = cx.global::<ReopenState>().state.read(cx);
            Ok(windowless_tray_menu(state, cx))
        }
    };
    if let Ok(menu) = menu {
        cx.global_mut::<AppTray>().tray.show(menu);
    }
}

/// Chimes and banners for this computer's chats. An open window makes them
/// itself, so until it closes this only keeps up.
fn alert(cx: &mut App) {
    let mut settings = settings::current(cx);
    if !cx.windows().is_empty() {
        settings.sound_enabled = false;
        settings.notifications_enabled = false;
    }
    let mut alerts = std::mem::take(&mut cx.global_mut::<AppTray>().alerts);
    let state = cx.global::<ReopenState>().state.read(cx);
    alerts.update(crate::computers::LOCAL, state, &settings, cx);
    cx.global_mut::<AppTray>().alerts = alerts;
}

fn receive(event: Event, cx: &mut App) {
    match event {
        Event::Shown(shown) => {
            cx.global_mut::<AppTray>().shown = shown;
            cx.set_quit_mode(if shown {
                QuitMode::Explicit
            } else {
                QuitMode::Default
            });
        }
        Event::Picked(action) => pick(action, cx),
        // While a window is open, starting Zuse again opens one more.
        Event::Launched(mut launch) => {
            let link = launch.url.take();
            if front_window(cx).is_none() && launch.accept() {
                crate::activate_main_window(cx);
                if let Some(link) = link {
                    let state = cx.global::<ReopenState>().state.clone();
                    state.update(cx, |state, cx| state.open_deep_link(&link, cx));
                }
            }
        }
    }
}

fn pick(action: Action, cx: &mut App) {
    match action {
        Action::OpenChat(chat) => open_chat(chat, cx),
        Action::NewChat => {
            activate_window(None, cx, |shell, cx| shell.open_new_session(None, cx));
        }
        Action::CaptureAppshot => {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            capture_appshot(cx);
        }
        Action::SetUpAppshots => activate_window(None, cx, |shell, cx| {
            shell.open_settings(SettingsSection::Appshots, cx);
        }),
        Action::OpenInterns => activate_window(None, cx, |shell, cx| shell.open_interns(cx)),
        Action::OpenZuse => activate_window(None, cx, |_, _| {}),
        Action::OpenSettings => {
            activate_window(None, cx, |shell, cx| shell.open_last_settings(cx));
        }
        Action::Quit => crate::app_menus::request_quit(cx),
    }
}

fn open_chat(chat: ChatLink, cx: &mut App) {
    let listed_in = cx
        .windows()
        .into_iter()
        .find(|window| Some(window.window_id().as_u64()) == chat.window)
        .and_then(|window| window.downcast());
    activate_window(listed_in, cx, |shell, cx| {
        shell.open_intern_chat_on(&chat.computer, chat.chat, cx);
    });
}

/// Takes an Appshot of the app in front, or of the one behind Zuse.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn capture_appshot(cx: &mut App) {
    cx.spawn(async move |cx| {
        let executor = cx.background_executor().clone();
        // The menu, and then Zuse, take a moment to leave the screen.
        executor.timer(Duration::from_millis(100)).await;
        if cx.update(step_aside) {
            executor.timer(Duration::from_millis(220)).await;
        }
        cx.update(|cx| {
            let requests = &cx.global::<crate::AppshotRequests>().0;
            let _ = requests.unbounded_send(());
        });
    })
    .detach();
}

/// Hides Zuse if it is the app in front, and says whether it was.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn step_aside(cx: &mut App) -> bool {
    if cx.active_window().is_none() {
        return false;
    }
    #[cfg(target_os = "macos")]
    cx.hide();
    #[cfg(not(target_os = "macos"))]
    for window in cx.windows() {
        let _ = window.update(cx, |_, window, _| window.minimize_window());
    }
    true
}

/// Tells the user, the first time, that closing the last window did not end
/// Zuse.
fn say_zuse_stays(cx: &mut App) {
    if !cx.global::<AppTray>().shown || settings::current(cx).tray_notice_shown {
        return;
    }
    settings::update(settings::SavePolicy::Immediate, cx, |settings| {
        settings.tray_notice_shown = true;
    });
    let title = crate::localization::message(cx, msg::tray_still_running);
    let body = crate::localization::message(cx, msg::tray_still_running_body);
    #[cfg(windows)]
    cx.global::<AppTray>().tray.notify(&title, &body);
    #[cfg(not(windows))]
    crate::notify::post(&title, &body, None, cx);
}
