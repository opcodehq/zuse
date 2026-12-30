//! Settings → Remote access: running Zuse inside a WSL distribution. Shown
//! on Windows when WSL is installed. The distribution is a computer like any
//! other; turning it on adds that computer and turning it off forgets it.
//! With WSL only, this computer's own engine runs in the distribution
//! instead, which is a setting the app reads when it starts.
use super::{pairing::row_glyph, widgets};
use crate::{popover, shell::Shell, state::ConnectionStatus, theme::Theme};
use gpui::{prelude::*, *};
use zuse_wsl::Distro;

/// The distribution this app runs now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActiveWsl {
    pub(crate) distro: String,
    pub(crate) connection: ConnectionStatus,
    /// WSL only is on.
    pub(crate) only: bool,
    /// Why this launch runs on Windows although it is.
    pub(crate) fell_back: Option<String>,
    /// A team workspace is open, which doesn't list it.
    pub(crate) unlisted: bool,
}

impl ActiveWsl {
    /// Whether this computer's own engine is the one in the distribution.
    fn is_this_computer(&self) -> bool {
        self.only && self.fell_back.is_none()
    }
}

/// How the app uses WSL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WslUse {
    Off,
    /// The distribution is one more computer beside Windows.
    Beside(String),
    /// This computer's engine runs in the distribution, and none on Windows.
    Only(String),
}

impl WslUse {
    pub(crate) fn distro(&self) -> Option<&str> {
        match self {
            Self::Off => None,
            Self::Beside(distro) | Self::Only(distro) => Some(distro),
        }
    }
}

pub(crate) struct WslCard {
    installed: bool,
    /// `None` until Windows has listed them.
    distros: Option<Vec<Distro>>,
    error: Option<String>,
    select: widgets::SelectState,
    /// A change that stops running agents, and what it changes.
    confirm: Option<(ActiveWsl, WslUse)>,
    focus: FocusHandle,
    load: Option<Task<()>>,
}

pub(super) struct Parts {
    pub(super) section: AnyElement,
    pub(super) dialog: Option<AnyElement>,
}

/// What the row under the switch says about a distribution that is on.
fn status_line(active: &ActiveWsl) -> String {
    if let Some(reason) = &active.fell_back {
        return format!("{reason} Zuse is running on Windows until you restart it.");
    }
    match &active.connection {
        ConnectionStatus::Ready if active.unlisted => {
            "Running. Its projects and chats are in your personal workspace.".into()
        }
        ConnectionStatus::Ready => "Running".into(),
        ConnectionStatus::Failed(message) => message.clone(),
        _ => "Starting. The first time, Zuse sets itself up there.".into(),
    }
}

/// What a change asks before it happens: title, body and its button.
fn question(active: &ActiveWsl, next: &WslUse) -> (String, String, &'static str) {
    let distro = &active.distro;
    let here = active.is_this_computer();
    let stops = format!("Agents and terminals running in {distro} stop.");
    match next {
        WslUse::Off if here => (
            "Turn off WSL?".into(),
            format!(
                "Zuse restarts and runs on Windows. {stops} Its projects and chats stay there and come back when you turn WSL on again."
            ),
            "Turn off and restart",
        ),
        WslUse::Off => (
            "Turn off WSL?".into(),
            format!(
                "{stops} Its projects and chats stay there and come back when you turn WSL on again."
            ),
            "Turn off",
        ),
        // Already on Windows: only the choice changes.
        WslUse::Beside(next) if next == distro && !here => (
            "Turn off WSL only?".into(),
            format!("Zuse keeps running on Windows, with {distro} beside it."),
            "Turn off",
        ),
        WslUse::Beside(next) if next == distro => (
            "Run Windows and WSL together?".into(),
            format!("Zuse restarts with your Windows projects back beside {distro}. {stops}"),
            "Restart",
        ),
        WslUse::Only(next) if next == distro => (
            "Run only in WSL?".into(),
            format!(
                "Zuse restarts and runs only in {distro}. Agents and terminals running now stop. Your Windows projects and chats stay where they are and come back when you turn this off. {distro} has its own Zuse sign-in."
            ),
            "Restart",
        ),
        WslUse::Beside(next) | WslUse::Only(next) => {
            let back = "Its projects and chats stay there and come back when you switch back.";
            let title = format!("Switch to {next}?");
            if active.only {
                (
                    title,
                    format!("Zuse restarts in {next}. {stops} {back}"),
                    "Restart",
                )
            } else {
                (title, format!("{stops} {back}"), "Switch")
            }
        }
    }
}

impl WslCard {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let mut card = Self {
            installed: zuse_wsl::installed(),
            distros: None,
            error: None,
            select: widgets::SelectState::default(),
            confirm: None,
            focus: cx.focus_handle(),
            load: None,
        };
        card.refresh(cx);
        card
    }

    /// List the distributions again; one may have been added meanwhile.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.installed = zuse_wsl::installed();
        if !self.installed {
            return;
        }
        let list = gpui_tokio::Tokio::spawn(cx, async {
            zuse_wsl::list(&zuse_wsl::Launcher::default()).await
        });
        self.load = Some(cx.spawn(async move |this, cx| {
            let result = list.await;
            let _ = this.update(cx, |card, cx| {
                match result {
                    Ok(Ok(distros)) => {
                        card.distros = Some(distros);
                        card.error = None;
                    }
                    Ok(Err(error)) => card.error = Some(error.to_string()),
                    Err(error) => card.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let dismissed = self.confirm.take().is_some();
        if dismissed {
            cx.notify();
        }
        dismissed
    }

    fn change(
        &mut self,
        active: ActiveWsl,
        next: WslUse,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm = Some((active, next));
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn apply(&mut self, shell: &Entity<Shell>, cx: &mut Context<Self>) {
        let Some((_, next)) = self.confirm.take() else {
            return;
        };
        shell.update(cx, |shell, cx| shell.use_wsl(next, cx));
        cx.notify();
    }

    /// The section and its dialog; `None` where there is no WSL.
    pub(super) fn parts(
        &mut self,
        active: Option<ActiveWsl>,
        shell: Entity<Shell>,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<Parts> {
        if !self.installed && active.is_none() {
            return None;
        }
        let theme = Theme::of(cx).for_settings_surface();
        let mut distros = self.distros.clone().unwrap_or_default();
        // One that was removed from Windows still shows as what is on.
        if let Some(active) = &active
            && !distros.iter().any(|distro| distro.name == active.distro)
        {
            distros.insert(
                0,
                Distro {
                    name: active.distro.clone(),
                    default: false,
                    version: 2,
                },
            );
        }
        let on = active.is_some();
        let enabled = on || !distros.is_empty();
        let toggle = {
            let shell = shell.clone();
            let active = active.clone();
            let first = distros.first().map(|distro| distro.name.clone());
            widgets::toggle_switch(&theme, on, "wsl-toggle")
                .id("wsl-toggle")
                .debug_selector(|| "wsl-toggle".into())
                .role(Role::Switch)
                .aria_label("Run Zuse in WSL")
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .tab_index(0)
                .when(!enabled, |v| v.opacity(0.4).cursor_default())
                .on_click(
                    cx.listener(move |card, _, window, cx| match (&active, &first) {
                        (Some(active), _) => card.change(active.clone(), WslUse::Off, window, cx),
                        (None, Some(first)) => {
                            let next = WslUse::Beside(first.clone());
                            shell.update(cx, |shell, cx| shell.use_wsl(next, cx));
                            cx.notify();
                        }
                        (None, None) => {}
                    }),
                )
        };
        let copy = if self.error.is_none() && self.distros.is_some() && distros.is_empty() {
            "No Linux distribution is installed. Run wsl --install in a terminal, then open this page again."
        } else {
            "Agents, terminals and git run inside Linux on this computer. Projects stay where they are."
        };
        let mut card = widgets::section_card(&theme).mt_0().child(
            widgets::card_row(&theme, true)
                .flex_nowrap()
                .child(row_glyph(&theme, "terminal"))
                .child(widgets::row_copy(
                    &theme,
                    "Run in WSL",
                    self.error.as_deref().unwrap_or(copy),
                ))
                .child(toggle),
        );
        if let Some(active) = &active {
            let names: Vec<String> = distros.iter().map(|distro| distro.name.clone()).collect();
            let selected = names
                .iter()
                .position(|name| *name == active.distro)
                .unwrap_or(0);
            let current = active.clone();
            let picker = widgets::select(
                "wsl-distribution",
                "Linux distribution",
                &theme,
                |card: &mut Self| &mut card.select,
            )
            .options(
                distros.iter().map(|distro| {
                    let option = widgets::SelectOption::new(distro.name.clone());
                    match (distro.default, distro.version) {
                        (_, 1) => option.detail("WSL 1"),
                        (true, _) => option.detail("Default"),
                        _ => option,
                    }
                }),
                selected,
            )
            .compact()
            .width(180.0)
            .on_select(move |card, index, window, cx| {
                if let Some(name) = names.get(index).filter(|name| **name != current.distro) {
                    let next = if current.only {
                        WslUse::Only(name.clone())
                    } else {
                        WslUse::Beside(name.clone())
                    };
                    card.change(current.clone(), next, window, cx);
                }
            })
            .render(&self.select, cx);
            let failed = matches!(active.connection, ConnectionStatus::Failed(_));
            let retry = shell.clone();
            card = card.child(
                widgets::card_row(&theme, false)
                    .flex_nowrap()
                    .child(widgets::row_copy(
                        &theme,
                        "Distribution",
                        &status_line(active),
                    ))
                    .when(failed, |row| {
                        row.child(
                            widgets::text_action(&theme, widgets::ActionTone::Quiet, "Retry")
                                .id("wsl-retry")
                                .debug_selector(|| "wsl-retry".into())
                                .tab_index(0)
                                .role(Role::Button)
                                .on_click(move |_, _, cx| {
                                    retry.update(cx, |shell, cx| shell.retry_wsl(cx))
                                }),
                        )
                    })
                    .child(picker),
            );
            let only = active.only;
            let current = active.clone();
            card = card.child(
                widgets::card_row(&theme, false)
                    .flex_nowrap()
                    .child(widgets::row_copy(
                        &theme,
                        "WSL only",
                        "Run nothing on Windows but this window. Zuse restarts when this changes.",
                    ))
                    .child(
                        widgets::toggle_switch(&theme, only, "wsl-only-toggle")
                            .id("wsl-only-toggle")
                            .debug_selector(|| "wsl-only-toggle".into())
                            .role(Role::Switch)
                            .aria_label("WSL only")
                            .aria_toggled(if only { Toggled::True } else { Toggled::False })
                            .tab_index(0)
                            .on_click(cx.listener(move |card, _, window, cx| {
                                let distro = current.distro.clone();
                                let next = if only {
                                    WslUse::Beside(distro)
                                } else {
                                    WslUse::Only(distro)
                                };
                                card.change(current.clone(), next, window, cx);
                            })),
                    ),
            );
        }
        Some(Parts {
            section: widgets::group(&theme, "Windows Subsystem for Linux", "")
                .child(card)
                .into_any_element(),
            dialog: self.dialog(&shell, viewport, cx),
        })
    }

    fn dialog(
        &self,
        shell: &Entity<Shell>,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (active, next) = self.confirm.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let (title, body, action) = question(active, next);
        let confirm = shell.clone();
        let button = |id: &'static str, tone, label: &'static str| {
            widgets::text_action(&theme, tone, label)
                .id(id)
                .debug_selector(move || id.into())
                .tab_index(0)
                .role(Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
        };
        let card = popover::dialog_card(&theme)
            .id("wsl-confirm")
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .on_key_down(cx.listener(|card, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && card.dismiss_on_escape(cx) {
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, &title))
            .child(popover::dialog_body(&theme, body).mt(px(8.0)))
            .child(
                popover::dialog_footer(&theme)
                    .child(
                        button("wsl-cancel", widgets::ActionTone::Quiet, "Cancel").on_click(
                            cx.listener(|card, _, _, cx| {
                                card.dismiss_on_escape(cx);
                            }),
                        ),
                    )
                    .child(
                        button("wsl-confirm-change", widgets::ActionTone::Solid, action)
                            .on_click(cx.listener(move |card, _, _, cx| card.apply(&confirm, cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("wsl-confirm-dialog", viewport, card))
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it brings in `gpui::test`, which shadows `#[test]`.
    use super::{ActiveWsl, Distro, Shell, Theme, WslCard, WslUse, question, status_line};
    use crate::state::{AppState, ConnectionStatus};
    use gpui::{
        AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _, Render,
        Styled as _, TestAppContext, VisualTestContext, Window, div,
    };

    struct Page {
        shell: Entity<Shell>,
        card: Entity<WslCard>,
    }

    impl Render for Page {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let active = self.shell.read(cx).active_wsl(cx);
            let (shell, viewport) = (self.shell.clone(), window.viewport_size());
            let parts = self
                .card
                .update(cx, |card, cx| card.parts(active, shell, viewport, cx))
                .unwrap();
            div()
                .size_full()
                .child(parts.section)
                .children(parts.dialog)
        }
    }

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        redraw(cx);
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is not on screen"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        redraw(cx);
    }

    fn redraw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }

    fn page<'a>(
        target: Option<crate::state::RemoteTarget>,
        directory: &std::path::Path,
        runtime: &tokio::runtime::Runtime,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Shell>, &'a mut VisualTestContext) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_base::init(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            cx.set_global(Theme::default());
            crate::settings::init(Default::default(), directory, cx);
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
        });
        let (page, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| AppState::new());
            let boot = crate::EngineBootConfig {
                target,
                data_dir: directory.into(),
                ipc_port: 0,
                edge_url: "http://127.0.0.1:1".into(),
                edge_token: None,
                org_id: None,
                workos_client_id: None,
                default_harness: zuse_protocol::HarnessId::Mock,
            };
            let shell = cx.new(|cx| Shell::new(state, boot, cx));
            let card = cx.new(|cx| {
                let mut card = WslCard::new(cx);
                card.installed = true;
                card.distros = Some(
                    [("Ubuntu", true), ("Debian", false)]
                        .map(|(name, default)| Distro {
                            name: name.into(),
                            default,
                            version: 2,
                        })
                        .into(),
                );
                card
            });
            Page { shell, card }
        });
        let shell = page.read_with(cx, |page, _| page.shell.clone());
        // As drawing its window does.
        shell.update(cx, |shell, cx| shell.restore_computers(cx));
        (shell, cx)
    }

    /// The switch starts the default distribution at once; stopping it,
    /// which ends its agents, asks first.
    #[gpui::test]
    fn the_switch_turns_wsl_on_and_asks_before_turning_it_off(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (shell, cx) = page(None, directory.path(), &runtime, cx);
        let on = |cx: &mut VisualTestContext| {
            shell.read_with(cx, |shell, cx| shell.active_wsl(cx).map(|wsl| wsl.distro))
        };
        assert_eq!(on(cx), None);
        click("wsl-toggle", cx);
        assert_eq!(on(cx).as_deref(), Some("Ubuntu"));

        click("wsl-toggle", cx);
        assert_eq!(on(cx).as_deref(), Some("Ubuntu"), "it asks first");
        click("wsl-cancel", cx);
        assert_eq!(on(cx).as_deref(), Some("Ubuntu"));
        click("wsl-toggle", cx);
        click("wsl-confirm-change", cx);
        assert_eq!(on(cx), None);
    }

    fn saved_distros(directory: &std::path::Path) -> Vec<String> {
        let path = directory.join(crate::computers::saved::FILE);
        let file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let computers = file["computers"].as_array().unwrap();
        computers
            .iter()
            .map(|computer| computer["key"].as_str().unwrap().to_owned())
            .collect()
    }

    fn next_start(directory: &std::path::Path) -> Option<String> {
        crate::settings::UiSettings::load(directory).wsl_only
    }

    #[gpui::test]
    fn wsl_only_asks_and_is_read_by_the_next_start(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (_, cx) = page(None, directory.path(), &runtime, cx);
        click("wsl-toggle", cx);
        click("wsl-only-toggle", cx);
        click("wsl-cancel", cx);
        assert_eq!(next_start(directory.path()), None);
        click("wsl-only-toggle", cx);
        click("wsl-confirm-change", cx);
        assert_eq!(next_start(directory.path()).as_deref(), Some("Ubuntu"));
        // Beside Windows again the day it is turned off.
        assert_eq!(saved_distros(directory.path()), ["wsl:Ubuntu"]);
    }

    #[gpui::test]
    fn with_wsl_only_this_computer_is_the_distribution(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let engine = crate::state::WslOnly::new("Debian".into(), 0);
        let target = crate::state::RemoteTarget::WslOnly(engine);
        let (shell, cx) = page(Some(target), directory.path(), &runtime, cx);
        cx.update(|_, cx| {
            crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |settings| {
                settings.wsl_only = Some("Debian".into());
            });
        });
        let active = shell.read_with(cx, |shell, cx| shell.active_wsl(cx).unwrap());
        assert!(active.only && active.distro == "Debian");

        shell.update(cx, |shell, cx| {
            shell.use_wsl(WslUse::Beside("Debian".into()), cx);
            // Not a second time in this run: the restart opens it.
            shell.restore_computers(cx);
            assert!(shell.wsl_computer().is_none());
        });
        assert_eq!(next_start(directory.path()), None);
        assert_eq!(saved_distros(directory.path()), ["wsl:Debian"]);

        shell.update(cx, |shell, cx| {
            shell.use_wsl(WslUse::Only("Ubuntu".into()), cx)
        });
        assert_eq!(next_start(directory.path()).as_deref(), Some("Ubuntu"));
        assert_eq!(saved_distros(directory.path()), ["wsl:Ubuntu"]);

        shell.update(cx, |shell, cx| shell.use_wsl(WslUse::Off, cx));
        assert_eq!(next_start(directory.path()), None);
        assert!(saved_distros(directory.path()).is_empty());
    }

    #[test]
    fn only_a_change_that_restarts_says_so() {
        let active = |only: bool, fell_back: Option<&str>| ActiveWsl {
            distro: "Ubuntu".into(),
            connection: crate::state::ConnectionStatus::Ready,
            only,
            fell_back: fell_back.map(str::to_owned),
            unlisted: false,
        };
        let restarts = |active: &ActiveWsl, next| question(active, &next).1.contains("restarts");
        let (off, own, other) = (
            WslUse::Off,
            WslUse::Beside("Ubuntu".into()),
            WslUse::Only("Debian".into()),
        );
        let only = active(true, None);
        for next in [&off, &own, &other] {
            assert!(restarts(&only, next.clone()), "{next:?}");
        }
        let windows = active(true, Some("It didn't start."));
        assert!(!restarts(&windows, off.clone()));
        assert!(!restarts(&windows, own));
        let beside = active(false, None);
        assert!(!restarts(&beside, off));
        assert!(!restarts(&beside, WslUse::Beside("Debian".into())));
        assert!(restarts(&beside, WslUse::Only("Ubuntu".into())));
    }

    #[test]
    fn the_status_names_the_personal_workspace_when_the_distribution_is_not_listed() {
        let active =
            |connection: ConnectionStatus, fell_back: Option<&str>, unlisted: bool| ActiveWsl {
                distro: "Ubuntu".into(),
                connection,
                only: false,
                fell_back: fell_back.map(str::to_owned),
                unlisted,
            };
        let ready = active(ConnectionStatus::Ready, None, false);
        assert_eq!(status_line(&ready), "Running");
        let unlisted = active(ConnectionStatus::Ready, None, true);
        assert_eq!(
            status_line(&unlisted),
            "Running. Its projects and chats are in your personal workspace."
        );
        let failed = active(
            ConnectionStatus::Failed("It didn't start.".into()),
            None,
            true,
        );
        assert_eq!(status_line(&failed), "It didn't start.");
        let fell_back = active(ConnectionStatus::Ready, Some("It didn't start."), true);
        assert_eq!(
            status_line(&fell_back),
            "It didn't start. Zuse is running on Windows until you restart it."
        );
    }
}
