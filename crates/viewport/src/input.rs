//! Zuse presentation over Zkit's mature shared text-editing engine.
use crate::palette::rgb;
use crate::privacy;
use gpui::{prelude::*, *};
use gpui_base::input::{EditorState, InputEditorStyle, InputEvent, InputState, TextareaState};
pub(crate) mod edit_menu;

pub struct Submitted {
    pub secondary: bool,
}
impl EventEmitter<Submitted> for TextInput {}

/// Shift+Enter in a single-line field, e.g. "previous match" in a find bar.
pub struct ShiftSubmitted;
impl EventEmitter<ShiftSubmitted> for TextInput {}

pub struct FocusChanged;
impl EventEmitter<FocusChanged> for TextInput {}
pub struct Changed;
impl EventEmitter<Changed> for TextInput {}

pub const CLIPBOARD_PASTE_ERROR: &str =
    "Clipboard access is unavailable. Use the keyboard paste shortcut.";
pub const CLIPBOARD_COPY_ERROR: &str =
    "Clipboard write failed. Your text was kept. Check clipboard permissions.";

#[derive(Clone)]
enum Editor {
    Single(Entity<InputState>),
    Multi(Entity<TextareaState>),
    Code(Entity<EditorState>),
}

pub struct TextInput {
    placeholder: String,
    editor: Editor,
    window: AnyWindowHandle,
    light_style: bool,
    /// Text and placeholder colors that ignore the app theme, for surfaces
    /// that keep their own palette (the bedtime lock screen is always dark).
    fixed_colors: Option<(Hsla, Hsla)>,
    single_line_metrics: (f32, f32),
    /// Shell scripts: monospace, and Enter inserts a newline.
    mono: bool,
    sensitive_text: bool,
    clipboard_error: Option<&'static str>,
    menu: Option<edit_menu::EditMenu>,
    _events: Subscription,
}

impl TextInput {
    pub fn new(placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::single(placeholder, false, window, cx)
    }

    pub fn password(placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::single(placeholder, true, window, cx)
    }

    fn single(
        placeholder: &str,
        masked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let owner = cx.weak_entity();
        let editor = cx.new(|cx| {
            let mut state = InputState::new(window, cx)
                .placeholder(placeholder.to_owned())
                .masked(masked);
            state.set_editor_style(editor_style());
            state.on_context_menu(edit_menu::handler(owner, state.focus_handle(cx)));
            state
        });
        let events = cx.subscribe(&editor, |this, _, event, cx| this.on_input_event(event, cx));
        Self {
            placeholder: placeholder.to_owned(),
            editor: Editor::Single(editor),
            window: window.window_handle(),
            light_style: crate::palette::is_light(),
            single_line_metrics: (12., 16.),
            fixed_colors: None,
            mono: false,
            sensitive_text: false,
            clipboard_error: None,
            menu: None,
            _events: events,
        }
    }

    pub fn multiline(placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let owner = cx.weak_entity();
        let editor = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx)
                .placeholder(placeholder.to_owned())
                .auto_grow(1, 13)
                .submit_on_enter(true);
            state.set_editor_paddings(Edges {
                top: px(crate::composer_style::CONTENT_PAD_Y),
                bottom: px(crate::composer_style::CONTENT_PAD_Y),
                left: px(4.),
                right: px(4.),
            });
            state.set_editor_style(editor_style());
            state.on_context_menu(edit_menu::handler(owner, state.focus_handle(cx)));
            state
        });
        let events = cx.subscribe(&editor, |this, _, event, cx| this.on_input_event(event, cx));
        Self {
            placeholder: placeholder.to_owned(),
            editor: Editor::Multi(editor),
            window: window.window_handle(),
            light_style: crate::palette::is_light(),
            single_line_metrics: (12., 16.),
            fixed_colors: None,
            mono: false,
            sensitive_text: false,
            clipboard_error: None,
            menu: None,
            _events: events,
        }
    }

    /// A multi-line shell script: monospace, grows with its content, and
    /// Enter inserts a newline instead of submitting.
    pub fn script(placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let owner = cx.weak_entity();
        let editor = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx)
                .placeholder(placeholder.to_owned())
                .auto_grow(3, 18)
                .submit_on_enter(false);
            state.set_editor_paddings(Edges {
                top: px(2.),
                bottom: px(2.),
                left: px(0.),
                right: px(0.),
            });
            state.set_editor_style(editor_style());
            state.on_context_menu(edit_menu::handler(owner, state.focus_handle(cx)));
            state
        });
        let events = cx.subscribe(&editor, |this, _, event, cx| this.on_input_event(event, cx));
        Self {
            editor: Editor::Multi(editor),
            placeholder: placeholder.to_owned(),
            window: window.window_handle(),
            light_style: crate::palette::is_light(),
            single_line_metrics: (12., 16.),
            fixed_colors: None,
            mono: true,
            sensitive_text: false,
            clipboard_error: None,
            menu: None,
            _events: events,
        }
    }

    pub fn code(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let owner = cx.weak_entity();
        let editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .line_number(true)
                .folding(false)
                .soft_wrap(false);
            state.set_editor_style(editor_style());
            state.on_context_menu(edit_menu::handler(owner, state.focus_handle(cx)));
            state
        });
        let events = cx.subscribe(&editor, |this, _, event, cx| this.on_input_event(event, cx));
        Self {
            placeholder: String::new(),
            editor: Editor::Code(editor),
            window: window.window_handle(),
            light_style: crate::palette::is_light(),
            single_line_metrics: (12., 16.),
            fixed_colors: None,
            mono: false,
            sensitive_text: false,
            clipboard_error: None,
            menu: None,
            _events: events,
        }
    }

    /// A [`Self::script`] for prose: same editing, proportional type.
    pub fn proportional(mut self) -> Self {
        self.mono = false;
        self
    }

    /// Keep these text and placeholder colors whatever the app theme.
    pub fn with_fixed_colors(mut self, text: Hsla, muted: Hsla, cx: &mut Context<Self>) -> Self {
        self.fixed_colors = Some((text, muted));
        self.apply_style(cx);
        self
    }

    fn style(&self) -> InputEditorStyle {
        let mut style = editor_style();
        if let Some((text, muted)) = self.fixed_colors {
            style.foreground = text;
            style.caret = text;
            style.muted_foreground = muted;
        }
        style
    }

    fn apply_style(&self, cx: &mut Context<Self>) {
        let style = self.style();
        match &self.editor {
            Editor::Single(state) => state.update(cx, |state, _| state.set_editor_style(style)),
            Editor::Multi(state) => state.update(cx, |state, _| state.set_editor_style(style)),
            Editor::Code(state) => state.update(cx, |state, _| state.set_editor_style(style)),
        }
    }

    /// For a field that takes something sensitive, such as a one-time code or
    /// an amount of money, whatever it looks like.
    pub fn with_sensitive_text(mut self) -> Self {
        self.sensitive_text = true;
        self
    }

    pub fn with_single_line_metrics(mut self, size: f32, line_height: f32) -> Self {
        self.single_line_metrics = (size, line_height);
        self
    }

    pub fn set_readonly(&mut self, readonly: bool, cx: &mut Context<Self>) {
        let was_readonly = match &self.editor {
            Editor::Single(state) => state.read(cx).context_menu_capabilities().is_readonly(),
            Editor::Multi(state) => state.read(cx).context_menu_capabilities().is_readonly(),
            Editor::Code(state) => state.read(cx).context_menu_capabilities().is_readonly(),
        };
        if was_readonly != readonly {
            self.close_edit_menu(cx);
        }
        match &self.editor {
            Editor::Single(state) => state.update(cx, |state, cx| state.set_readonly(readonly, cx)),
            Editor::Multi(state) => state.update(cx, |state, cx| state.set_readonly(readonly, cx)),
            Editor::Code(state) => state.update(cx, |state, cx| state.set_readonly(readonly, cx)),
        }
    }

    pub fn clipboard_error(&self) -> Option<&'static str> {
        self.clipboard_error
    }

    fn on_input_event(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        // Focus can move to a cached editor after its initial paint. Repaint
        // that editor so the platform installs its text-input handler.
        if matches!(event, InputEvent::Focus) {
            match &self.editor {
                Editor::Single(editor) => editor.update(cx, |_, cx| cx.notify()),
                Editor::Multi(editor) => editor.update(cx, |_, cx| cx.notify()),
                Editor::Code(editor) => editor.update(cx, |_, cx| cx.notify()),
            }
        }
        if matches!(event, InputEvent::Focus | InputEvent::Blur) {
            cx.emit(FocusChanged);
        }
        if matches!(event, InputEvent::Change) {
            cx.emit(Changed);
            self.close_edit_menu(cx);
        }
        match event {
            InputEvent::ClipboardReadFailed => self.clipboard_error = Some(CLIPBOARD_PASTE_ERROR),
            InputEvent::ClipboardWriteFailed => self.clipboard_error = Some(CLIPBOARD_COPY_ERROR),
            InputEvent::Change | InputEvent::ClipboardWriteSucceeded => self.clipboard_error = None,
            _ => {}
        }
        if !matches!(self.editor, Editor::Code(_)) {
            if let InputEvent::PressEnter {
                secondary,
                shift: false,
            } = event
            {
                cx.emit(Submitted {
                    secondary: *secondary,
                });
            }
            if matches!(self.editor, Editor::Single(_))
                && matches!(event, InputEvent::PressEnter { shift: true, .. })
            {
                cx.emit(ShiftSubmitted);
            }
        }
        cx.notify();
    }

    fn close_edit_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            self.focus(cx);
            cx.notify();
        }
    }

    pub fn value(&self, cx: &App) -> String {
        match &self.editor {
            Editor::Single(state) => state.read(cx).value().to_string(),
            Editor::Multi(state) => state.read(cx).value().to_string(),
            Editor::Code(state) => state.read(cx).value().to_string(),
        }
    }

    pub fn focus(&mut self, cx: &mut Context<Self>) {
        let focus = self.focus_handle(cx);
        let window = self.window;
        cx.defer(move |cx| {
            let _ = cx.update_window(window, move |_, window, cx| window.focus(&focus, cx));
        });
    }
    pub fn set_value(&mut self, value: String, cx: &mut Context<Self>) {
        self.close_edit_menu(cx);
        self.clipboard_error = None;
        let editor = self.editor.clone();
        let window = self.window;
        cx.defer(move |cx| {
            let _ = cx.update_window(window, move |_, window, cx| match editor {
                Editor::Single(state) => {
                    state.update(cx, |state, cx| state.set_value(value, window, cx))
                }
                Editor::Multi(state) => {
                    state.update(cx, |state, cx| state.set_value(value, window, cx))
                }
                Editor::Code(state) => {
                    state.update(cx, |state, cx| state.set_value(value, window, cx))
                }
            });
        });
        cx.notify();
    }
    pub fn set_placeholder(&mut self, value: String, cx: &mut Context<Self>) {
        if self.placeholder == value {
            return;
        }
        self.placeholder = value.clone();
        let window = self.window;
        macro_rules! update {
            ($editor:expr) => {{
                let editor = $editor;
                cx.defer(move |cx| {
                    let _ = cx.update_window(window, move |_, window, cx| {
                        editor.update(cx, |editor, cx| editor.set_placeholder(value, window, cx));
                    });
                });
            }};
        }
        match self.editor.clone() {
            Editor::Single(editor) => update!(editor),
            Editor::Multi(editor) => update!(editor),
            Editor::Code(editor) => update!(editor),
        }
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.editor {
            Editor::Single(state) => state.read(cx).focus_handle(cx),
            Editor::Multi(state) => state.read(cx).focus_handle(cx),
            Editor::Code(state) => state.read(cx).focus_handle(cx),
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let light = crate::palette::is_light();
        if self.light_style != light {
            self.light_style = light;
            self.apply_style(cx);
        }
        let whole = self.sensitive_text;
        div()
            .w_full()
            .when(matches!(self.editor, Editor::Code(_)), |d| d.h_full())
            .when(
                matches!(self.editor, Editor::Code(_)) && self.clipboard_error.is_some(),
                |d| d.pb(px(18.)),
            )
            .when(self.mono, |d| d.font_family("Geist Mono"))
            .text_size(px(match self.editor {
                Editor::Multi(_) if self.mono => 12.,
                Editor::Single(_) => self.single_line_metrics.0,
                Editor::Multi(_) => crate::composer_style::TEXT_SIZE,
                Editor::Code(_) => 13.,
            }))
            .line_height(px(match self.editor {
                Editor::Multi(_) if self.mono => 19.,
                Editor::Single(_) => self.single_line_metrics.1,
                Editor::Multi(_) => crate::composer_style::LINE_HEIGHT,
                Editor::Code(_) => 22.,
            }))
            .text_color(
                self.fixed_colors
                    .map_or_else(|| rgb(crate::shell::TEXT).into(), |(text, _)| text),
            )
            .child(match &self.editor {
                Editor::Single(state) => privacy::covered_editor(state, whole).into_any_element(),
                Editor::Multi(state) => privacy::covered_editor(state, whole).into_any_element(),
                Editor::Code(state) => privacy::covered_editor(state, whole).into_any_element(),
            })
            .when_some(self.clipboard_error, |d, error| {
                d.child(
                    div()
                        .id("clipboard-error")
                        .role(gpui::Role::Alert)
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .text_color(rgb(0xf87171))
                        .child(error),
                )
            })
            .when_some(self.menu.as_ref(), |d, menu| {
                d.child(edit_menu::render(menu, cx))
            })
    }
}

struct InputBindings;
impl Global for InputBindings {}

pub fn bind_keys(cx: &mut App) {
    if cx.has_global::<InputBindings>() {
        return;
    }
    cx.set_global(InputBindings);
    gpui_base::init(cx);
    // The toolkit already binds the platform's secondary modifier. Register
    // only its complement: duplicate bindings can emit submission twice.
    #[cfg(target_os = "macos")]
    let alternate = "ctrl-enter";
    #[cfg(not(target_os = "macos"))]
    let alternate = "cmd-enter";
    cx.bind_keys([KeyBinding::new(
        alternate,
        gpui_base::input::Enter {
            secondary: true,
            shift: false,
        },
        Some("Input"),
    )]);
}

impl edit_menu::Host for TextInput {
    fn edit_menu(&mut self) -> &mut Option<edit_menu::EditMenu> {
        &mut self.menu
    }
}

fn editor_style() -> InputEditorStyle {
    InputEditorStyle {
        foreground: rgb(crate::shell::TEXT).into(),
        muted_foreground: rgb(crate::shell::MUTED).into(),
        background: rgb(0x121413).into(),
        border: rgb(crate::shell::BORDER).into(),
        caret: rgb(crate::shell::TEXT).into(),
        selection: rgba(0xaabbee44).into(),
        editor_active_line: Some(rgba(0xffffff08).into()),
        editor_gutter_background: Some(rgb(0x101010).into()),
        ..Default::default()
    }
}
