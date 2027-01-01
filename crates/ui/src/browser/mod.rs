//! Device-local browser tabs. GPUI owns chrome; the native host owns pages.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod markup;
#[cfg(target_os = "linux")]
use linux as native;
#[cfg(target_os = "macos")]
use macos as native;
#[cfg(windows)]
mod windows_webview;
#[cfg(windows)]
use windows_webview as native;
#[cfg(target_os = "linux")]
mod controls;
pub mod model;
pub(crate) mod profile;
mod recent;
mod view;

use crate::composer::{ComposerInput, ComposerInputEvent};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Window,
};
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn annotation_palette(theme: &crate::theme::Theme) -> serde_json::Value {
    serde_json::json!({
        "--fg": theme.text.to_string(),
        "--muted": theme.text_muted.to_string(),
        "--surface": theme.surface_overlay.to_string(),
        "--border": theme.border.to_string(),
        "--hover": theme.element_hover.to_string(),
        "--accent": theme.accent.to_string(),
        "--accent-fill": theme.accent_strong.to_string(),
        "--on-accent": theme.on_accent.to_string(),
        "--wash": theme.accent_wash.to_string(),
        "--hover-wash": theme.accent.opacity(0.04).to_string(),
        "--primary": theme.solid.to_string(),
        "--on-primary": theme.on_solid.to_string(),
        "--shadow": gpui::black().opacity(if theme.appearance.is_dark() { 0.25 } else { 0.12 }).to_string(),
        "--font": format!("{}, system-ui, sans-serif", theme.font_sans),
    })
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn annotation_script(theme: &crate::theme::Theme, generation: u64) -> String {
    format!(
        "const zuseAnnotationGeneration = {generation};\nconst zuseAnnotationTheme = {};\n{}",
        annotation_palette(theme),
        include_str!("select_element.js")
    )
}

use model::{PageState, Presentation};
gpui::actions!(
    browser,
    [
        Reload,
        FocusAddress,
        NewTab,
        CloseTab,
        Back,
        Forward,
        ZoomIn,
        ZoomOut,
        ZoomReset
    ]
);

pub(crate) fn bind_keys(cx: &mut App, keymap: &crate::settings::KeymapConfig) {
    use crate::settings::{ShortcutId, platform_combo};
    // Existing customized app chords win. In particular old settings may
    // already assign mod-shift-r to the right pane.
    let available = |combo: &str, own: Option<ShortcutId>| {
        !combo.is_empty()
            && !ShortcutId::ALL.iter().any(|id| {
                Some(*id) != own
                    && gpui::Keystroke::parse(&platform_combo(keymap.get(*id))).ok()
                        == gpui::Keystroke::parse(&platform_combo(combo)).ok()
            })
    };
    macro_rules! bind {
        ($combo:literal, $action:ident) => {
            if available($combo, None) {
                cx.bind_keys([gpui::KeyBinding::new(
                    &platform_combo($combo),
                    $action,
                    Some("Browser"),
                )]);
            }
        };
    }
    bind!("mod-l", FocusAddress);
    bind!("mod-t", NewTab);
    bind!("mod-w", CloseTab);
    bind!("mod-[", Back);
    bind!("mod-]", Forward);
    // Page zoom is only wired to the Linux WebKit host so far.
    #[cfg(target_os = "linux")]
    {
        bind!("mod-=", ZoomIn);
        bind!("mod-+", ZoomIn);
        bind!("mod--", ZoomOut);
        bind!("mod-0", ZoomReset);
    }
    let reload = keymap.get(ShortcutId::BrowserReload);
    if available(reload, Some(ShortcutId::BrowserReload))
        && gpui::Keystroke::parse(&platform_combo(reload)).is_ok()
    {
        cx.bind_keys([gpui::KeyBinding::new(
            &platform_combo(reload),
            Reload,
            Some("Browser"),
        )]);
    }
}

/// Only application commands leave an embedded page. Text-editing shortcuts
/// stay in its inputs so Enter, Shift+Enter and Save keep their browser meaning.
#[cfg(any(target_os = "macos", windows, test))]
fn forwarded_shortcuts(keymap: &crate::settings::KeymapConfig) -> Vec<String> {
    use crate::settings::{ShortcutId, platform_combo};
    let desktop = keymap
        .desktop_bindings()
        .into_iter()
        .filter(|rule| rule.command.context().is_none())
        .filter(|rule| {
            rule.when.as_deref().is_none_or(|when| {
                crate::settings::keybindings::evaluate_when(when).unwrap_or(false)
            })
        })
        .map(|rule| rule.key);
    let native = ShortcutId::ALL
        .into_iter()
        .filter(|id| !matches!(id, ShortcutId::Desktop(_)) && id.key_context().is_none())
        .map(|id| keymap.get(id).to_owned());
    desktop
        .chain(native)
        .filter(|combo| !combo.is_empty())
        .map(|combo| platform_combo(&combo))
        .filter(|combo| gpui::Keystroke::parse(combo).is_ok())
        .collect()
}

#[derive(Clone, Debug)]
pub enum BrowserEvent {
    Changed,
    NewTab(Option<String>),
    Close,
    ElementSelected(crate::context_items::ContextItem),
    AnnotationRemoved(String),
}

/// A profile's website data, allocated on first navigation. Default contexts are
/// ephemeral, for unresolved identities and isolated fixtures.
#[derive(Clone, Default)]
pub struct BrowserContext {
    recent: std::rc::Rc<std::cell::RefCell<recent::Recent>>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    data: native::BrowserData,
}

impl BrowserContext {
    pub(crate) fn for_profile(profile: profile::BrowserProfile) -> Self {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            Self {
                recent: recent::shared(profile.root.clone()),
                data: native::BrowserData::for_profile(profile),
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = profile;
            Self::default()
        }
    }
}

pub struct BrowserSurface {
    hide_toolbar: bool,
    context: BrowserContext,
    address: Entity<ComposerInput>,
    focus: FocusHandle,
    pub page: PageState,
    pub favicon: Option<std::sync::Arc<gpui::Image>>,
    address_edited: bool,
    validation: Option<String>,
    toolbar_menu: crate::popover::Popup<()>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    appearance_menu_open: bool,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    appearance_menu_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    appearance_hover: crate::popover::HoverIntent<()>,
    hovered_toolbar_button: Option<&'static str>,
    screenshot: Option<(std::path::PathBuf, Vec<u8>)>,
    markup: Option<markup::Markup>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    selecting_element: bool,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    annotation_theme: Option<String>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    selection_generation: u64,
    remote: bool,
    previews: zuse_protocol::PreviewSnapshot,
    previews_loading: bool,
    previews_task: Option<gpui::Task<()>>,
    /// The computer and chat this tab belongs to. Another computer's
    /// `localhost` is forwarded here before the page loads.
    source: Option<(crate::state::Controller, String)>,
    forwarding: Option<gpui::Task<()>>,
    ports: crate::port_forward::PagePorts,
    /// The port row being edited, with the other computer's port and the one
    /// it gets here.
    forward_edit: Option<ForwardEdit>,
    forward_remote: gpui::Entity<ComposerInput>,
    forward_local: gpui::Entity<ComposerInput>,
    forward_error: Option<String>,
    forward_task: Option<gpui::Task<()>>,
    _forwards_sub: Subscription,
    #[cfg(feature = "browser-fixture")]
    fixture_preview_open: std::rc::Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>,
    presentation: Presentation,
    #[cfg(target_os = "macos")]
    resize_inset: gpui::Pixels,
    #[cfg(any(target_os = "macos", windows))]
    right_occlusion: gpui::Pixels,
    _input_sub: Subscription,
    _focus_blur_sub: Subscription,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    native: Option<native::NativePage>,
    #[cfg(target_os = "linux")]
    native_startup: Option<gpui::Task<()>>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    native_tx: tokio::sync::mpsc::Sender<native::NativeEvent>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    _native_task: gpui::Task<()>,
    #[cfg(any(target_os = "macos", windows))]
    favicon_task: Option<gpui::Task<()>>,
    #[cfg(any(target_os = "macos", windows))]
    favicon_generation: u64,
    /// The page's pointer cursor (Windows: GPUI owns the cursor).
    #[cfg(windows)]
    page_cursor: gpui::CursorStyle,
}

impl EventEmitter<BrowserEvent> for BrowserSurface {}
impl Focusable for BrowserSurface {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ForwardEdit {
    /// A listed port, by its number on the other computer.
    Port(u16),
    /// One the user names.
    New,
}

fn port_input(
    placeholder: &'static str,
    cx: &mut Context<BrowserSurface>,
) -> gpui::Entity<ComposerInput> {
    cx.new(|cx| {
        ComposerInput::with_context(placeholder, "PaletteSearch", cx)
            .with_text_metrics(crate::typography::TEXT_XS, 16.0)
            .with_single_line()
            .with_accessibility_role(gpui::Role::TextInput)
    })
}

impl BrowserSurface {
    pub fn new(
        context: BrowserContext,
        remote: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address = cx.new(|cx| {
            ComposerInput::with_context("Search or enter a website", "PaletteSearch", cx)
                .with_text_metrics(crate::typography::TEXT_XS, 16.0)
                .with_single_line()
                .with_accessibility_role(gpui::Role::TextInput)
        });
        let input_sub = cx.subscribe(&address, |this, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                this.address_edited =
                    this.address.read(cx).text() != this.page.url.as_deref().unwrap_or_default();
                this.validation = None;
                cx.notify();
            }
        });
        let focus = cx.focus_handle();
        let focus_blur_sub = cx.on_blur(&focus, window, |this, _, _| {
            this.release_native_focus();
        });
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        let (native_tx, mut events) = tokio::sync::mpsc::channel(64);
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        let native_task = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.recv().await {
                if this
                    .update_in(cx, |this, window, cx| {
                        this.on_native_event(event, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
                // An animated offscreen page may produce updates faster than
                // a redraw finishes. Tokio's cooperative budget is not driven
                // by GPUI's executor: explicitly return control to its event loop.
                #[cfg(target_os = "linux")]
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1))
                    .await;
            }
        });
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = window;
        Self {
            hide_toolbar: false,
            context,
            address,
            focus,
            page: PageState::default(),
            favicon: None,
            address_edited: false,
            validation: None,
            toolbar_menu: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            appearance_menu_open: false,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            appearance_menu_bounds: None,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            appearance_hover: Default::default(),
            hovered_toolbar_button: None,
            screenshot: None,
            markup: None,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            selecting_element: false,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            annotation_theme: None,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            selection_generation: 0,
            remote,
            previews: zuse_protocol::PreviewSnapshot::default(),
            previews_loading: true,
            previews_task: None,
            source: None,
            forwarding: None,
            ports: Default::default(),
            forward_edit: None,
            forward_remote: port_input("5173", cx),
            forward_local: port_input("Same", cx),
            forward_error: None,
            forward_task: None,
            _forwards_sub: crate::port_forward::observe(cx),
            #[cfg(feature = "browser-fixture")]
            fixture_preview_open: Default::default(),
            presentation: Presentation::Hidden,
            #[cfg(target_os = "macos")]
            resize_inset: gpui::px(0.0),
            #[cfg(any(target_os = "macos", windows))]
            right_occlusion: gpui::px(0.0),
            _input_sub: input_sub,
            _focus_blur_sub: focus_blur_sub,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            native: None,
            #[cfg(target_os = "linux")]
            native_startup: None,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            native_tx,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            _native_task: native_task,
            #[cfg(any(target_os = "macos", windows))]
            favicon_task: None,
            #[cfg(any(target_os = "macos", windows))]
            favicon_generation: 0,
            #[cfg(windows)]
            page_cursor: gpui::CursorStyle::Arrow,
        }
    }

    pub fn title(&self) -> gpui::SharedString {
        self.page.label().into()
    }
    pub(crate) fn hide_toolbar(&mut self) {
        self.hide_toolbar = true;
    }

    pub fn set_remote(&mut self, remote: bool) {
        self.remote = remote;
    }
    pub fn set_shortcuts(&mut self, keymap: &crate::settings::KeymapConfig) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &self.native {
            native.set_shortcuts(forwarded_shortcuts(keymap));
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = keymap;
    }

    /// Return native OS keyboard focus from the embedded webview to GPUI.
    pub fn release_native_focus(&self) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &self.native {
            native.focus_chrome();
        }
    }

    pub fn focus_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.release_native_focus();
        window.focus(&self.address.focus_handle(cx), cx);
        window.dispatch_action(Box::new(crate::composer::SelectAll), cx);
    }

    /// Reserve the overlapping part of the shell divider for GPUI hit testing.
    #[cfg(target_os = "macos")]
    pub fn set_resize_inset(&mut self, inset: gpui::Pixels, cx: &mut Context<Self>) {
        if self.resize_inset != inset {
            self.resize_inset = inset;
            cx.notify();
        }
    }

    /// Crop a GPUI overlay out of both native painting and native hit testing.
    #[cfg(any(target_os = "macos", windows))]
    pub fn set_right_occlusion(&mut self, width: gpui::Pixels, cx: &mut Context<Self>) {
        if self.right_occlusion != width {
            self.right_occlusion = width;
            cx.notify();
        }
    }

    pub fn set_presentation(&mut self, presentation: Presentation, cx: &mut Context<Self>) {
        if self.presentation == presentation {
            return;
        }
        self.presentation = presentation;
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if presentation == Presentation::Hidden {
            self.cancel_selection();
        }
        self.apply_presentation();
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn presentation(&self) -> Presentation {
        self.presentation
    }

    /// What the native page shows: the markup editor hides it while open.
    fn shown(&self) -> Presentation {
        if self.markup.is_some() {
            Presentation::Hidden
        } else {
            self.presentation
        }
    }

    fn apply_presentation(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            let shown = self.shown();
            if let Some(native) = &mut self.native {
                native.present(shown);
            }
        }
    }

    #[cfg(feature = "browser-fixture")]
    pub fn fixture_previews(&self) -> zuse_protocol::PreviewSnapshot {
        self.previews.clone()
    }
    #[cfg(feature = "browser-fixture")]
    pub fn fixture_preview_open_position(&self) -> Option<gpui::Point<gpui::Pixels>> {
        self.fixture_preview_open.get()
    }

    /// The daemon resolves the session's current cwd for every update, so a
    /// checkout change cannot leave this tab discovering the previous project.
    pub fn watch_previews(
        &mut self,
        controller: crate::state::Controller,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        self.source = Some((controller.clone(), chat_id.clone()));
        self.previews_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let subscription = controller
                    .client()
                    .subscribe(
                        zuse_rpc::methods::WATCH_PREVIEWS,
                        serde_json::json!({"chatId": chat_id}),
                    )
                    .await;
                if let Ok(mut updates) = subscription {
                    while let Some(value) = updates.recv().await {
                        if let Ok(snapshot) =
                            serde_json::from_value::<zuse_protocol::PreviewSnapshot>(value)
                        {
                            if this
                                .update(cx, |this, cx| {
                                    #[cfg(target_os = "macos")]
                                    this.context.data.set_previews(&snapshot);
                                    this.previews = snapshot;
                                    this.previews_loading = false;
                                    cx.notify();
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                }
                if this
                    .update(cx, |this, cx| {
                        this.previews.services.clear();
                        this.previews.error = Some("Connecting to preview discovery…".into());
                        #[cfg(target_os = "macos")]
                        this.context.data.set_previews(&this.previews);
                        this.previews_loading = false;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
            }
        }));
    }

    pub fn navigate(&mut self, input: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = match model::normalize_address(input) {
            Ok(url) => url,
            Err(message) => {
                self.validation = Some(message.into());
                cx.notify();
                return;
            }
        };
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        self.cancel_selection();
        self.validation = None;
        self.address
            .update(cx, |input, cx| input.set_text(url.clone(), cx));
        self.address_edited = false;
        self.page.url = Some(url.clone());
        self.page.title.clear();
        self.page.error = None;
        self.clear_favicon(cx);
        self.forwarding = None;
        let local = self.source.clone().and_then(|(controller, chat)| {
            crate::port_forward::local_address(&controller, &chat, &url, cx)
        });
        let Some(local) = local else {
            return self.load(url, window, cx);
        };
        self.page.loading = true;
        self.ports.wait();
        self.forwarding = Some(cx.spawn_in(window, async move |this, cx| {
            let local = local.await;
            let _ = this.update_in(cx, |this, window, cx| match local {
                Ok(url) => {
                    this.address
                        .update(cx, |input, cx| input.set_text(url.clone(), cx));
                    this.page.url = Some(url.clone());
                    this.load(url, window, cx);
                }
                Err(error) => {
                    this.page.loading = false;
                    this.page.error = Some(error);
                    cx.notify();
                }
            });
        }));
        cx.emit(BrowserEvent::Changed);
        cx.notify();
    }

    /// The address a saved tab keeps, as its own computer names it.
    pub(crate) fn saved_url(&self) -> Option<String> {
        let url = self.page.url.as_deref()?;
        Some(self.ports.remote_address(url))
    }

    /// The other computer whose ports this tab opens, if it has one.
    fn forwards_from(&self) -> Option<crate::state::EngineHandle> {
        self.source
            .as_ref()
            .map(|(controller, _)| controller.engine())
            .filter(crate::port_forward::applies)
    }

    /// Edit the port `edit` has here, starting from `local`.
    fn edit_forward(
        &mut self,
        edit: ForwardEdit,
        local: Option<u16>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_forward(cx);
        self.forward_edit = Some(edit);
        let (remote, hint) = match edit {
            ForwardEdit::Port(port) => (port.to_string(), port.to_string()),
            ForwardEdit::New => (String::new(), "Same".into()),
        };
        let first = match edit {
            ForwardEdit::Port(_) => &self.forward_local,
            ForwardEdit::New => &self.forward_remote,
        };
        window.focus(&first.focus_handle(cx), cx);
        self.forward_remote
            .update(cx, |input, cx| input.set_text(remote, cx));
        self.forward_local.update(cx, |input, cx| {
            input.set_placeholder(hint, cx);
            input.set_text(local.map(|port| port.to_string()).unwrap_or_default(), cx);
        });
    }

    fn cancel_forward(&mut self, cx: &mut Context<Self>) {
        self.forward_edit = None;
        self.forward_error = None;
        self.forward_task = None;
        cx.notify();
    }

    /// Forward the port being edited.
    fn submit_forward(&mut self, cx: &mut Context<Self>) {
        if self.forward_task.is_some() {
            return;
        }
        let Some((controller, _)) = self
            .source
            .clone()
            .filter(|_| self.forwards_from().is_some())
        else {
            return;
        };
        let typed = |input: &gpui::Entity<ComposerInput>| input.read(cx).text().trim().to_owned();
        let (remote, local) = (typed(&self.forward_remote), typed(&self.forward_local));
        let port = crate::port_forward::typed_port;
        let ports = match (port(&remote), local.is_empty(), port(&local)) {
            (Some(remote), true, _) => Some((remote, None)),
            (Some(remote), false, Some(local)) => Some((remote, Some(local))),
            _ => None,
        };
        cx.notify();
        let Some((remote, local)) = ports else {
            self.forward_error = Some("Enter a port from 1 to 65535.".into());
            return;
        };
        self.forward_error = None;
        let work = crate::port_forward::forward_to(&controller, remote, local, cx);
        self.forward_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.forward_task = None;
                match result {
                    Ok(()) => this.forward_edit = None,
                    Err(error) => this.forward_error = Some(error),
                }
                cx.notify();
            });
        }));
    }

    fn load(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let forwards = self
            .forwards_from()
            .map(|engine| crate::port_forward::forwards_of(&engine, cx));
        self.ports.settle(forwards.unwrap_or_default());
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            #[cfg(any(target_os = "macos", windows))]
            {
                self.favicon_generation += 1;
                self.favicon_task = None;
            }
            #[cfg(any(target_os = "macos", windows))]
            let shown = self.shown();
            let result = if let Some(native) = &self.native {
                native.load(&url)
            } else {
                #[cfg(any(target_os = "macos", windows))]
                {
                    native::NativePage::new(window, &self.context.data, self.native_tx.clone())
                        .map(|mut native| {
                            native.present(shown);
                            self.native = Some(native);
                        })
                        .and_then(|_| self.native.as_ref().unwrap().load(&url))
                }
                #[cfg(target_os = "linux")]
                {
                    self.start_linux_page(window, cx)
                }
            };
            self.page.loading = result.is_ok();
            if let Err(error) = result {
                self.page.error = Some(format!("Could not open this page: {error}"));
            }
            window.focus(&self.focus, cx);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = window;
            cx.open_url(&url);
        }
        cx.emit(BrowserEvent::Changed);
        cx.notify();
    }

    /// An address from the address bar, as this tab's computer names it.
    fn typed(&self, url: String, cx: &App) -> String {
        let Some(engine) = self.forwards_from() else {
            return url;
        };
        // The bar shows the page's address here: edited or not, its port is
        // the page's.
        let page = self.page.url.as_deref().filter(|_| !self.ports.waiting());
        if page.is_some_and(|page| crate::port_forward::same_port(page, &url)) {
            return self.ports.linked(&url);
        }
        crate::port_forward::typed_address(&engine, &url, cx)
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.address.read(cx).text().to_owned();
        match model::address_bar_input(&input) {
            Ok(url) => {
                let url = self.typed(url, cx);
                self.navigate(&url, window, cx)
            }
            Err(message) => {
                self.validation = Some(message.into());
                cx.notify();
            }
        }
    }

    fn open_toolbar_menu(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            self.cancel_selection();
            self.screenshot = None;
        }
        self.toolbar_menu.open(());
        cx.notify();
    }

    fn close_toolbar_menu(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            self.appearance_menu_open = false;
            self.appearance_menu_bounds = None;
            self.appearance_hover.reset();
        }
        if self.toolbar_menu.begin_close() {
            crate::popover::reap_popup(cx, |this: &mut Self| &mut this.toolbar_menu);
            cx.notify();
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn cancel_selection(&mut self) {
        if self.selecting_element {
            self.selecting_element = false;
            self.selection_generation = self.selection_generation.wrapping_add(1);
            if let Some(native) = &self.native {
                native.cancel_selection();
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn toggle_select_element(&mut self, cx: &mut Context<Self>) {
        self.close_toolbar_menu(cx);
        self.screenshot = None;
        if self.selecting_element {
            self.cancel_selection();
        } else if let (Some(native), Some(url)) = (&self.native, &self.page.url) {
            self.selection_generation = self.selection_generation.wrapping_add(1);
            self.selecting_element = true;
            native.select_element(
                url.clone(),
                self.selection_generation,
                annotation_script(crate::theme::Theme::of(cx), self.selection_generation),
            );
        }
        cx.notify();
    }

    /// Save a new page zoom (percent) for every browser tab.
    #[cfg(target_os = "linux")]
    fn set_zoom(&mut self, percent: u16, cx: &mut Context<Self>) {
        let percent = crate::settings::browser_zoom_level(percent);
        if crate::settings::current(cx).browser_zoom != percent {
            crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |settings| {
                settings.browser_zoom = percent
            });
            cx.refresh_windows();
        }
    }

    #[cfg(target_os = "linux")]
    fn step_zoom(&mut self, step: i8, cx: &mut Context<Self>) {
        let current = crate::settings::current(cx).browser_zoom;
        self.set_zoom(crate::settings::browser_zoom_step(current, step), cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn toggle_devtools(&mut self, cx: &mut Context<Self>) {
        self.cancel_selection();
        self.close_toolbar_menu(cx);
        if let Some(native) = &self.native {
            if let Err(message) = native.toggle_devtools() {
                crate::toast::info(cx, message);
            }
        }
        cx.notify();
    }

    /// Freeze the page and open the markup editor over it.
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn take_screenshot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_selection();
        self.close_toolbar_menu(cx);
        // macOS captures asynchronously; `Captured` opens the editor.
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            let _ = window;
            native.capture(self.native_tx.clone());
        }
        #[cfg(windows)]
        if let Some(native) = &self.native {
            let _ = window;
            native.capture(self.native_tx.clone());
        }
        // Linux already composites WebKit's frames; freeze the current one.
        #[cfg(target_os = "linux")]
        match (self.native.as_ref())
            .and_then(|native| native.image.as_deref())
            .map(markup::freeze)
        {
            Some(Some(image)) => self.open_markup(image, window, cx),
            Some(None) => crate::toast::error(cx, "Could not capture the page"),
            None => crate::toast::error(cx, "The page has not finished drawing yet"),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn open_markup(
        &mut self,
        image: std::sync::Arc<gpui::RenderImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        self.cancel_selection();
        self.screenshot = None;
        if let Some(old) = self.markup.replace(markup::Markup::new(image)) {
            let _ = window.drop_image(old.image());
        }
        self.apply_presentation();
        // The page is hidden, so keys (Esc, Enter, undo) must reach the editor.
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close_markup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(markup) = self.markup.take() {
            let _ = window.drop_image(markup.image());
            self.apply_presentation();
            cx.notify();
        }
    }

    /// Export off the main thread; the notice card appears once it is on disk.
    fn save_markup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.markup.as_ref().map(markup::Markup::export_job) else {
            return;
        };
        self.close_markup(window, cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let bytes = job()?;
                    markup::write(&bytes).map(|path| (path, bytes))
                })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(screenshot) => {
                    this.screenshot = Some(screenshot);
                    cx.notify();
                }
                Err(error) => {
                    crate::toast::error(cx, format!("Could not save screenshot: {error}"))
                }
            });
        })
        .detach();
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn confirm_clear_data(&mut self, cookies: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.close_toolbar_menu(cx);
        let (title, detail) = if cookies {
            (
                "Clear cookies?",
                "This clears cookies for all tabs in this browser profile and may sign you out of websites.",
            )
        } else {
            (
                "Clear cache?",
                "This clears cached website files for all tabs in this browser profile.",
            )
        };
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            title,
            Some(detail),
            &["Clear", "Cancel"],
            cx,
        );
        let data = self.context.data.clone();
        let tx = self.native_tx.clone();
        cx.spawn(async move |_, _| {
            if matches!(answer.await, Ok(0)) {
                data.clear_data(cookies, tx);
            }
        })
        .detach();
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A page that never loaded may still need its port forwarded.
        if self.page.error.is_some() && self.forwards_from().is_some() {
            if let Some(url) = self.saved_url() {
                return self.navigate(&url, window, cx);
            }
        }
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            if self.page.error.is_some() {
                if let Some(url) = &self.page.url {
                    let _ = native.load(url);
                }
            } else {
                native.reload();
            }
            self.page.error = None;
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        self.open_external(cx);
        cx.notify();
    }

    fn open_external(&self, cx: &mut Context<Self>) {
        if let Some(url) = self
            .page
            .url
            .as_deref()
            .filter(|url| model::allowed_navigation(url))
        {
            // Not forwarded yet: it still names the other computer.
            if self.ports.waiting()
                && let Some((controller, chat)) = &self.source
                && crate::port_forward::open_in_system_browser(Some(controller), chat, url, cx)
            {
                return;
            }
            cx.open_url(url);
        }
    }

    fn history(&mut self, forward: bool) {
        // Back to the page that is there, whatever was being opened.
        self.forwarding = None;
        self.ports.settle(Vec::new());
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            native.history(forward);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = forward;
    }

    /// Explicitly close even if an async callback temporarily retains an entity.
    fn clear_favicon(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.favicon.take() {
            cx.defer(move |cx| gpui::ImageSource::Image(image).evict(None, cx));
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(markup) = self.markup.take() {
            let image = markup.image();
            cx.defer(move |cx| gpui::ImageSource::Render(image).evict(None, cx));
        }
        self.set_presentation(Presentation::Hidden, cx);
        self.clear_favicon(cx);
        #[cfg(target_os = "linux")]
        {
            // Cancels delivery; any helper still starting finishes/cleans up on
            // its startup thread and cannot reattach to this closed tab.
            self.native_startup = None;
        }
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            if let Some(native) = &mut self.native {
                native.present(Presentation::Hidden);
            }
            #[cfg(target_os = "linux")]
            if let Some(image) = self.native.as_mut().and_then(|native| native.image.take()) {
                cx.defer(move |cx| gpui::ImageSource::Render(image).evict(None, cx));
            }
            self.native = None;
            #[cfg(any(target_os = "macos", windows))]
            {
                self.favicon_task = None;
                self.favicon_generation += 1;
            }
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
impl BrowserSurface {
    fn on_native_event(
        &mut self,
        event: native::NativeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.shown();
        let Some(native) = &mut self.native else {
            return;
        };
        match event {
            // From the page before the one being opened.
            native::NativeEvent::Changed | native::NativeEvent::Finished
                if self.ports.waiting() => {}
            native::NativeEvent::Changed | native::NativeEvent::Finished => {
                let finished = matches!(event, native::NativeEvent::Finished);
                let mut page = native.state();
                // A failed provisional request has no committed WebKit URL.
                if page.url.is_none() {
                    page.url = self.page.url.clone();
                }
                if page.error.is_some() {
                    page.loading = false;
                }
                if page.url != self.page.url || (!self.page.loading && page.loading) {
                    if let Some(image) = self.favicon.take() {
                        cx.defer(move |cx| gpui::ImageSource::Image(image).evict(None, cx));
                    }
                    self.favicon_generation += 1;
                    self.favicon_task = None;
                }
                if !self.address.focus_handle(cx).is_focused(window) {
                    if let Some(url) = &page.url {
                        if self.address.read(cx).text() != url {
                            self.address
                                .update(cx, |input, cx| input.set_text(url.clone(), cx));
                        }
                    }
                    self.address_edited = false;
                }
                native.present(shown);
                if finished && let Some(url) = &page.url {
                    native.discover_favicon(url.clone());
                    if page.error.is_none() {
                        let url = self.ports.linked(url);
                        self.context.recent.borrow_mut().record(&url, &page.title);
                    }
                }
                if self.selecting_element
                    && (page.url != self.page.url || (!self.page.loading && page.loading))
                {
                    self.selecting_element = false;
                    self.selection_generation = self.selection_generation.wrapping_add(1);
                    native.cancel_selection();
                }
                if page != self.page {
                    self.page = page;
                    cx.emit(BrowserEvent::Changed);
                }
                cx.notify();
            }
            native::NativeEvent::ElementSelected {
                page,
                generation,
                result,
            } => {
                self.element_selected(page, generation, result, cx);
            }
            #[cfg(target_os = "macos")]
            native::NativeEvent::InspectorUnavailable => crate::toast::info(
                cx,
                "Make the browser panel wider or taller to open developer tools inside it.",
            ),
            native::NativeEvent::DataCleared(message) => crate::toast::success(cx, message),
            #[cfg(target_os = "macos")]
            native::NativeEvent::Captured(result) => match result {
                Ok(image) => self.open_markup(image, window, cx),
                Err(error) => {
                    crate::toast::error(cx, format!("Could not capture the page: {error}"))
                }
            },
            #[cfg(windows)]
            native::NativeEvent::Captured(result) => match result {
                Ok(bytes) => match markup::decode(&bytes) {
                    Ok(image) => self.open_markup(image, window, cx),
                    Err(error) => crate::toast::error(cx, error),
                },
                Err(error) => crate::toast::error(cx, error),
            },
            #[cfg(windows)]
            native::NativeEvent::ControlError(error) => crate::toast::error(cx, error),
            #[cfg(target_os = "macos")]
            native::NativeEvent::Focused => {
                if self.presentation == Presentation::Live && native.has_focus() {
                    window.focus(&self.focus, cx);
                }
            }
            native::NativeEvent::NewTab(url) => {
                if self.presentation == Presentation::Live {
                    cx.emit(BrowserEvent::NewTab(Some(self.ports.linked(&url))));
                }
            }
            native::NativeEvent::Key(key) => {
                if self.presentation == Presentation::Live {
                    window.focus(&self.focus, cx);
                    window.defer(cx, move |window, cx| {
                        window.dispatch_keystroke(key, cx);
                    });
                }
            }
            #[cfg(windows)]
            native::NativeEvent::Cursor(style) => {
                if self.page_cursor != style {
                    self.page_cursor = style;
                    cx.notify();
                }
            }
            native::NativeEvent::Favicon { page, url } => {
                if self.page.url.as_deref() != Some(&page) || !model::allowed_navigation(&url) {
                    return;
                }
                let generation = self.favicon_generation;
                // reqwest's system proxy has no loopback exemption; a local dev
                // server's favicon must be fetched directly.
                let direct = url::Url::parse(&url).is_ok_and(|parsed| model::loopback(&parsed));
                let download = gpui_tokio::Tokio::spawn(cx, async move {
                    // Keep separate pools so loopback requests never use a proxy.
                    static DIRECT: std::sync::OnceLock<Option<reqwest::Client>> =
                        std::sync::OnceLock::new();
                    static PROXIED: std::sync::OnceLock<Option<reqwest::Client>> =
                        std::sync::OnceLock::new();
                    let pool = if direct { &DIRECT } else { &PROXIED };
                    let client = pool
                        .get_or_init(|| {
                            let builder = reqwest::Client::builder()
                                .timeout(std::time::Duration::from_secs(5))
                                .redirect(reqwest::redirect::Policy::limited(3));
                            let builder = if direct { builder.no_proxy() } else { builder };
                            builder.build().ok()
                        })
                        .as_ref()?;
                    let mut response =
                        client.get(url).send().await.ok()?.error_for_status().ok()?;
                    if response.content_length().is_some_and(|n| n > 1024 * 1024) {
                        return None;
                    }
                    let mut bytes = Vec::new();
                    while let Some(chunk) = response.chunk().await.ok()? {
                        if bytes.len() + chunk.len() > 1024 * 1024 {
                            return None;
                        }
                        bytes.extend_from_slice(&chunk);
                    }
                    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
                        .with_guessed_format()
                        .ok()?;
                    let mut limits = image::Limits::default();
                    limits.max_image_width = Some(1024);
                    limits.max_image_height = Some(1024);
                    limits.max_alloc = Some(8 * 1024 * 1024);
                    reader.limits(limits);
                    let icon = reader.decode().ok()?.thumbnail(32, 32);
                    let mut png = std::io::Cursor::new(Vec::new());
                    icon.write_to(&mut png, image::ImageFormat::Png).ok()?;
                    Some(png.into_inner())
                });
                self.favicon_task = Some(cx.spawn(async move |this, cx| {
                    let Ok(Some(bytes)) = download.await else {
                        return;
                    };
                    let _ = this.update(cx, |this, cx| {
                        if this.favicon_generation == generation
                            && this.page.url.as_deref() == Some(&page)
                        {
                            let visit = this.ports.linked(&page);
                            this.context
                                .recent
                                .borrow_mut()
                                .set_icon(&visit, bytes.clone());
                            this.favicon = Some(std::sync::Arc::new(gpui::Image::from_bytes(
                                gpui::ImageFormat::Png,
                                bytes,
                            )));
                            cx.emit(BrowserEvent::Changed);
                            cx.notify();
                        }
                    });
                }));
            }
        }
    }
}

#[cfg(feature = "browser-fixture")]
impl BrowserContext {
    pub fn fixture_persistence_supported() -> bool {
        #[cfg(target_os = "macos")]
        {
            native::persistent_profiles_supported()
        }
        #[cfg(not(target_os = "macos"))]
        {
            cfg!(target_os = "linux")
        }
    }

    /// Named WK stores live outside the fixture's temporary data directory.
    /// Remove only the store derived from this fixture installation and identity.
    pub fn fixture_remove_profile(
        data_dir: &std::path::Path,
        device: &str,
        completion: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        #[cfg(target_os = "macos")]
        {
            use wry::WebViewExtDarwin;
            if native::persistent_profiles_supported() {
                let profile = profile::BrowserProfile::for_workspace(
                    data_dir,
                    Some(zuse_protocol::WorkspaceScope::Local),
                    None,
                    Some(device),
                )
                .unwrap();
                eprintln!(
                    "Storage cleanup: invoke; main_thread={}",
                    objc2::MainThreadMarker::new().is_some()
                );
                // A cleanup-only process has not constructed a WebKit store yet.
                // Initialize its main run loop before removal dispatches back from the
                // WebsiteDataStoreIO queue. An ephemeral store never opens user data.
                let mtm = objc2::MainThreadMarker::new()
                    .expect("profile cleanup requires the main thread");
                let initialization =
                    unsafe { objc2_web_kit::WKWebsiteDataStore::nonPersistentDataStore(mtm) };
                drop(initialization);
                wry::WebView::remove_data_store(&profile.data_store_identifier(), move |result| {
                    eprintln!(
                        "Storage cleanup: callback; main_thread={}; result={result:?}",
                        objc2::MainThreadMarker::new().is_some()
                    );
                    completion(result.map_err(|error| error.to_string()));
                });
                eprintln!("Storage cleanup: invocation returned");
            } else {
                completion(Ok(()));
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (data_dir, device);
            completion(Ok(()));
        }
    }
}

#[cfg(feature = "browser-fixture")]
impl BrowserSurface {
    pub fn fixture_annotate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_markup(window, cx);
        window.focus(&self.focus, cx);
        self.toggle_select_element(cx);
    }
    pub fn fixture_history(&mut self, forward: bool) {
        self.history(forward);
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_move_cursor(&self, x: f64, y: f64) {
        self.native.as_ref().unwrap().fixture_move_cursor(x, y);
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_origin(&self) -> (f32, f32) {
        self.native.as_ref().unwrap().fixture_origin()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_overlay_visible(&self) -> bool {
        self.native.as_ref().unwrap().fixture_overlay_visible()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_visibility_changes(&self) -> u64 {
        self.native.as_ref().unwrap().fixture_visibility_changes()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_focus(&self) {
        self.native.as_ref().unwrap().fixture_focus();
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_focused(&self) -> bool {
        self.native.as_ref().unwrap().fixture_focused()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_overlay_at(&self, x: f64, y: f64) -> bool {
        self.native.as_ref().unwrap().fixture_overlay_at(x, y)
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_click(&self, x: f64, y: f64) {
        self.native.as_ref().unwrap().fixture_click(x, y);
    }
    pub fn fixture_native_visible(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.native
                .as_ref()
                .is_some_and(|native| native.fixture_visible())
        }
        #[cfg(target_os = "linux")]
        {
            self.presentation != Presentation::Hidden
                && self.native.as_ref().is_some_and(|n| n.image.is_some())
        }
        #[cfg(windows)]
        {
            self.presentation != Presentation::Hidden && self.native.is_some()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            false
        }
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_backdrop_layers(&self) -> String {
        self.native.as_ref().unwrap().fixture_backdrop_layers()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_page_hit(&self, x: f64, y: f64) -> bool {
        self.native.as_ref().unwrap().fixture_page_hit(x, y)
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_backdrops(&self) -> Vec<(f64, f64, f64, f64)> {
        self.native.as_ref().unwrap().fixture_backdrops()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_geometry(&self) -> (f32, f32, f32) {
        self.native.as_ref().unwrap().fixture_geometry()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_cookies(&self, completion: impl FnOnce(Vec<String>) + 'static) {
        self.native
            .as_ref()
            .expect("storage page must be attached")
            .fixture_cookies(completion);
    }

    pub fn fixture_eval(&self, script: &str) {
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            native.fixture_eval(script);
        }
        #[cfg(target_os = "linux")]
        if let Some(native) = &self.native {
            native.evaluate(script);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let _ = script;
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
impl BrowserSurface {
    fn element_selected(
        &mut self,
        page: String,
        generation: u64,
        result: Result<Option<String>, String>,
        cx: &mut Context<Self>,
    ) {
        if !self.selecting_element || generation != self.selection_generation {
            return;
        }
        if self.page.url.as_deref() != Some(&page) {
            self.cancel_selection();
            cx.notify();
            return;
        }
        match result {
            Ok(Some(details)) => {
                if let Some(id) = serde_json::from_str::<serde_json::Value>(&details)
                    .ok()
                    .and_then(|value| value["remove_id"].as_str().map(str::to_owned))
                {
                    cx.emit(BrowserEvent::AnnotationRemoved(id));
                    if let Some(native) = &self.native {
                        native.select_element(
                            page,
                            generation,
                            annotation_script(crate::theme::Theme::of(cx), generation),
                        );
                    }
                    cx.notify();
                    return;
                }
                match crate::context_items::BrowserAnnotation::from_selection(&page, &details) {
                    Ok(annotation) => {
                        let keep_open = serde_json::from_str::<serde_json::Value>(&details)
                            .ok()
                            .and_then(|value| value["keep_open"].as_bool())
                            .unwrap_or(false);
                        #[cfg(any(target_os = "macos", windows))]
                        if let Some(native) = &self.native {
                            native.focus_chrome();
                        }
                        cx.emit(BrowserEvent::ElementSelected(
                            crate::context_items::ContextItem::from_browser_annotation(annotation),
                        ));
                        if keep_open {
                            if let Some(native) = &self.native {
                                native.select_element(
                                    page,
                                    generation,
                                    annotation_script(crate::theme::Theme::of(cx), generation),
                                );
                            }
                        } else {
                            self.cancel_selection();
                        }
                    }
                    Err(error) => {
                        self.cancel_selection();
                        crate::toast::error(cx, error);
                    }
                }
            }
            Ok(None) => self.selecting_element = false,
            Err(error) => {
                self.cancel_selection();
                crate::toast::error(cx, format!("Could not annotate page: {error}"));
            }
        }
        cx.notify();
    }
    fn screenshot_saved(
        &mut self,
        result: Result<(std::path::PathBuf, Vec<u8>), String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(screenshot) => {
                self.screenshot = Some(screenshot);
                cx.notify();
            }
            Err(error) => crate::toast::error(cx, format!("Could not save screenshot: {error}")),
        }
    }
}
