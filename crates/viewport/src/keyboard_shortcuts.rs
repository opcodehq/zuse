//! Browser shortcuts share command names/defaults with desktop, preserving input scopes.
use super::*;
use zuse_protocol::keybindings::{Command, Rule};
#[derive(Clone, PartialEq, Action)]
#[action(namespace=zuse_client,no_json)]
pub struct BrowserShortcut(pub Command);
pub const COMMANDS: [Command; 7] = [
    Command::NewChat,
    Command::OpenChatSwitcher,
    Command::SwitchWorkspace,
    Command::Settings,
    Command::ShowShortcuts,
    Command::ToggleLeftSidebar,
    Command::EditorSave,
];
fn keys(combo: &str) -> Vec<String> {
    if combo.starts_with("mod-") {
        vec![
            combo.replacen("mod-", "cmd-", 1),
            combo.replacen("mod-", "ctrl-", 1),
        ]
    } else {
        vec![combo.to_owned()]
    }
}
fn configured<'a>(rules: &'a [Rule], command: Command) -> &'a str {
    rules
        .iter()
        .rev()
        .find(|rule| rule.command == command)
        .map(|rule| rule.key.as_str())
        .unwrap_or_else(|| command.default_combo())
}
fn validate(rules: &[Rule], _cx: &gpui::App) -> Result<(), String> {
    let mut taken = std::collections::HashSet::new();
    for command in COMMANDS {
        let combo = configured(rules, command);
        if combo.is_empty() {
            continue;
        }
        if !combo.contains("ctrl-")
            && !combo.contains("cmd-")
            && !combo.contains("alt-")
            && !combo.contains("mod-")
        {
            return Err("Use Command, Control, or Alt with an application shortcut.".into());
        }
        for key in keys(combo) {
            #[cfg(feature = "gpui-fast")]
            let parsed = gpui::Keystroke::parse_with_os(&key, _cx.platform_info().os);
            #[cfg(not(feature = "gpui-fast"))]
            let parsed = gpui::Keystroke::parse(&key);
            parsed.map_err(|_| "This key combination is not supported.".to_owned())?;
            if !taken.insert(key) {
                return Err("That combination is already assigned to another action.".into());
            }
        }
    }
    Ok(())
}
impl WorkspaceView {
    pub(super) fn load_shortcut_preferences(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = validate(&self.preferences.keyboard_shortcuts, cx) {
            self.shortcut_error = Some(error);
            return;
        }
        for (command, input) in &self.shortcut_inputs {
            let value = configured(&self.preferences.keyboard_shortcuts, *command).to_owned();
            input.update(cx, |input, cx| input.set_value(value, cx));
        }
        self.install_browser_shortcuts(cx);
    }
    pub(super) fn set_browser_shortcut(
        &mut self,
        command: Command,
        key: String,
        cx: &mut Context<Self>,
    ) {
        let mut rules = self.preferences.keyboard_shortcuts.clone();
        rules.retain(|rule| rule.command != command);
        rules.push(Rule {
            command,
            key: key.trim().to_lowercase(),
            when: None,
        });
        if let Err(error) = validate(&rules, cx) {
            self.shortcut_error = Some(error);
            cx.notify();
            return;
        }
        self.preferences.keyboard_shortcuts = rules;
        self.shortcut_error = None;
        self.save_preferences();
        self.load_shortcut_preferences(cx);
        cx.notify();
    }
    fn install_browser_shortcuts(&mut self, cx: &mut Context<Self>) {
        // A native embedded viewport must not replace the desktop shell's keymap.
        #[cfg(target_arch = "wasm32")]
        {
            for (combo, action) in [
                ("cmd-k", SearchSessions.name()),
                ("ctrl-k", SearchSessions.name()),
                ("cmd-n", NewSession.name()),
                ("ctrl-n", NewSession.name()),
                ("cmd-s", SaveFile.name()),
                ("ctrl-s", SaveFile.name()),
                ("cmd-alt-w", SwitchWorkspace.name()),
                ("ctrl-alt-w", SwitchWorkspace.name()),
            ] {
                cx.bind_keys([KeyBinding::new(
                    combo,
                    gpui::Unbind(action.into()),
                    Some("Workspace"),
                )]);
            }
            fn intern_key(key: &str) -> &'static str {
                static KEYS: std::sync::OnceLock<
                    std::sync::Mutex<std::collections::HashSet<&'static str>>,
                > = std::sync::OnceLock::new();
                let mut guard = KEYS.get_or_init(Default::default).lock().unwrap();
                if let Some(&existing) = guard.get(key) {
                    return existing;
                }
                let leaked: &'static str = Box::leak(key.to_owned().into_boxed_str());
                guard.insert(leaked);
                leaked
            }
            let action = BrowserShortcut(Command::NewChat).name();
            for key in self.installed_shortcut_keys.drain(..) {
                cx.bind_keys([KeyBinding::new(
                    intern_key(&key),
                    gpui::Unbind(action.into()),
                    Some("Workspace"),
                )]);
            }
            for command in COMMANDS {
                let combo = configured(&self.preferences.keyboard_shortcuts, command);
                if combo.is_empty() {
                    continue;
                }
                for key in keys(combo) {
                    cx.bind_keys([KeyBinding::new(
                        intern_key(&key),
                        BrowserShortcut(command),
                        Some("Workspace"),
                    )]);
                    self.installed_shortcut_keys.push(key);
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = cx;
    }
    pub(super) fn browser_shortcut(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.thread_dialog.is_some() {
            return;
        }
        match command {
            Command::NewChat => self.start_new_session(window, cx),
            Command::OpenChatSwitcher => self.toggle_search(window, cx),
            Command::SwitchWorkspace => {
                self.sidebar_open = true;
                self.team_card.update(cx, |card, cx| {
                    card.toggle_switcher(cx);
                    card.focus_switcher(window, cx);
                });
            }
            Command::Settings => {
                self.settings = !self.settings;
            }
            Command::ShowShortcuts => {
                self.settings = true;
                self.select_settings_section(settings_view::Section::Shortcuts, cx);
            }
            Command::ToggleLeftSidebar => {
                self.sidebar_open = !self.sidebar_open;
            }
            Command::EditorSave => {
                window.dispatch_action(Box::new(SaveFile), cx);
            }
            _ => return,
        }
        cx.notify();
    }
}
