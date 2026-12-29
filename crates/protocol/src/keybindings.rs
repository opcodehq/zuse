//! Keyboard command contract shared with the Electron desktop app.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Command {
    #[serde(rename = "switch-workspace")]
    SwitchWorkspace,
    #[serde(rename = "switch-workspace-1")]
    SwitchWorkspace1,
    #[serde(rename = "switch-workspace-2")]
    SwitchWorkspace2,
    #[serde(rename = "switch-workspace-3")]
    SwitchWorkspace3,
    #[serde(rename = "switch-workspace-4")]
    SwitchWorkspace4,
    #[serde(rename = "switch-workspace-5")]
    SwitchWorkspace5,
    #[serde(rename = "switch-workspace-6")]
    SwitchWorkspace6,
    #[serde(rename = "switch-workspace-7")]
    SwitchWorkspace7,
    #[serde(rename = "switch-workspace-8")]
    SwitchWorkspace8,
    #[serde(rename = "switch-workspace-9")]
    SwitchWorkspace9,
    #[serde(rename = "next-workspace")]
    NextWorkspace,
    #[serde(rename = "prev-workspace")]
    PrevWorkspace,
    #[serde(rename = "new-chat")]
    NewChat,
    #[serde(rename = "new-chat-without-project")]
    NewChatWithoutProject,
    #[serde(rename = "open-project")]
    OpenProject,
    #[serde(rename = "settings")]
    Settings,
    #[serde(rename = "close-tab")]
    CloseTab,
    #[serde(rename = "toggle-left-sidebar")]
    ToggleLeftSidebar,
    #[serde(rename = "toggle-right-sidebar")]
    ToggleRightSidebar,
    #[serde(rename = "toggle-terminal")]
    ToggleTerminal,
    #[serde(rename = "focus-composer")]
    FocusComposer,
    #[serde(rename = "next-tab")]
    NextTab,
    #[serde(rename = "prev-tab")]
    PrevTab,
    #[serde(rename = "select-tab-1")]
    SelectTab1,
    #[serde(rename = "select-tab-2")]
    SelectTab2,
    #[serde(rename = "select-tab-3")]
    SelectTab3,
    #[serde(rename = "select-tab-4")]
    SelectTab4,
    #[serde(rename = "select-tab-5")]
    SelectTab5,
    #[serde(rename = "select-tab-6")]
    SelectTab6,
    #[serde(rename = "select-tab-7")]
    SelectTab7,
    #[serde(rename = "select-tab-8")]
    SelectTab8,
    #[serde(rename = "select-last-tab")]
    SelectLastTab,
    #[serde(rename = "new-tab")]
    NewTab,
    #[serde(rename = "next-chat")]
    NextChat,
    #[serde(rename = "prev-chat")]
    PrevChat,
    #[serde(rename = "next-panel")]
    NextPanel,
    #[serde(rename = "prev-panel")]
    PrevPanel,
    #[serde(rename = "focus-next-pane")]
    FocusNextPane,
    #[serde(rename = "focus-prev-pane")]
    FocusPrevPane,
    #[serde(rename = "open-chat-switcher")]
    OpenChatSwitcher,
    #[serde(rename = "search-files")]
    SearchFiles,
    #[serde(rename = "show-shortcuts")]
    ShowShortcuts,
    #[serde(rename = "toggle-sensitive-text")]
    ToggleSensitiveText,
    #[serde(rename = "find-in-chat")]
    FindInChat,
    #[serde(rename = "open-model-picker")]
    OpenModelPicker,
    #[serde(rename = "cycle-reasoning-effort")]
    CycleReasoningEffort,
    #[serde(rename = "toggle-fast-mode")]
    ToggleFastMode,
    #[serde(rename = "toggle-tool-details")]
    ToggleToolDetails,
    #[serde(rename = "toggle-task-list")]
    ToggleTaskList,
    #[serde(rename = "stop-background-tasks")]
    StopBackgroundTasks,
    #[serde(rename = "composer.submit")]
    ComposerSubmit,
    #[serde(rename = "composer.newline")]
    ComposerNewline,
    #[serde(rename = "composer.forceSubmit")]
    ComposerForceSubmit,
    #[serde(rename = "composer.togglePlanMode")]
    ComposerTogglePlanMode,
    #[serde(rename = "composer.previousMessage")]
    ComposerPreviousMessage,
    #[serde(rename = "composer.nextMessage")]
    ComposerNextMessage,
    #[serde(rename = "composer.queueSubmit")]
    ComposerQueueSubmit,
    #[serde(rename = "composer.deleteToStart")]
    ComposerDeleteToStart,
    #[serde(rename = "composer.deleteToEnd")]
    ComposerDeleteToEnd,
    #[serde(rename = "composer.deleteWord")]
    ComposerDeleteWord,
    #[serde(rename = "composer.interrupt")]
    ComposerInterrupt,
    #[serde(rename = "composer.yank")]
    ComposerYank,
    #[serde(rename = "composer.yankPop")]
    ComposerYankPop,
    #[serde(rename = "composer.stash")]
    ComposerStash,
    #[serde(rename = "composer.searchHistory")]
    ComposerSearchHistory,
    #[serde(rename = "editor.save")]
    EditorSave,
    #[serde(rename = "editor.annotate")]
    EditorAnnotate,
}
impl Command {
    pub const ALL: [Self; 67] = [
        Self::SwitchWorkspace,
        Self::SwitchWorkspace1,
        Self::SwitchWorkspace2,
        Self::SwitchWorkspace3,
        Self::SwitchWorkspace4,
        Self::SwitchWorkspace5,
        Self::SwitchWorkspace6,
        Self::SwitchWorkspace7,
        Self::SwitchWorkspace8,
        Self::SwitchWorkspace9,
        Self::NextWorkspace,
        Self::PrevWorkspace,
        Self::NewChat,
        Self::NewChatWithoutProject,
        Self::OpenProject,
        Self::Settings,
        Self::CloseTab,
        Self::ToggleLeftSidebar,
        Self::ToggleRightSidebar,
        Self::ToggleTerminal,
        Self::FocusComposer,
        Self::NextTab,
        Self::PrevTab,
        Self::SelectTab1,
        Self::SelectTab2,
        Self::SelectTab3,
        Self::SelectTab4,
        Self::SelectTab5,
        Self::SelectTab6,
        Self::SelectTab7,
        Self::SelectTab8,
        Self::SelectLastTab,
        Self::NewTab,
        Self::NextChat,
        Self::PrevChat,
        Self::NextPanel,
        Self::PrevPanel,
        Self::FocusNextPane,
        Self::FocusPrevPane,
        Self::OpenChatSwitcher,
        Self::SearchFiles,
        Self::ShowShortcuts,
        Self::ToggleSensitiveText,
        Self::FindInChat,
        Self::OpenModelPicker,
        Self::CycleReasoningEffort,
        Self::ToggleFastMode,
        Self::ToggleToolDetails,
        Self::ToggleTaskList,
        Self::StopBackgroundTasks,
        Self::ComposerSubmit,
        Self::ComposerNewline,
        Self::ComposerForceSubmit,
        Self::ComposerTogglePlanMode,
        Self::ComposerPreviousMessage,
        Self::ComposerNextMessage,
        Self::ComposerQueueSubmit,
        Self::ComposerDeleteToStart,
        Self::ComposerDeleteToEnd,
        Self::ComposerDeleteWord,
        Self::ComposerInterrupt,
        Self::ComposerYank,
        Self::ComposerYankPop,
        Self::ComposerStash,
        Self::ComposerSearchHistory,
        Self::EditorSave,
        Self::EditorAnnotate,
    ];
    /// The commands that switch to the first nine workspaces, in list order.
    pub const WORKSPACES: [Self; 9] = [
        Self::SwitchWorkspace1,
        Self::SwitchWorkspace2,
        Self::SwitchWorkspace3,
        Self::SwitchWorkspace4,
        Self::SwitchWorkspace5,
        Self::SwitchWorkspace6,
        Self::SwitchWorkspace7,
        Self::SwitchWorkspace8,
        Self::SwitchWorkspace9,
    ];
    /// The place in the workspace list a "Switch to workspace N" opens.
    pub fn workspace_slot(self) -> Option<usize> {
        Self::WORKSPACES.iter().position(|command| *command == self)
    }
    pub fn default_combo(self) -> &'static str {
        self.default_combo_on(cfg!(target_os = "macos"))
    }
    /// The default for an explicit platform. Control+letter is free on macOS,
    /// where Cmd is the primary modifier; elsewhere it would collide with the
    /// Ctrl-as-primary shortcuts, so those defaults add Shift.
    pub fn default_combo_on(self, mac: bool) -> &'static str {
        match self {
            Self::ToggleToolDetails if mac => "ctrl-o",
            Self::ToggleToolDetails => "mod-shift-o",
            Self::ToggleTaskList if mac => "ctrl-t",
            Self::ToggleTaskList => "mod-shift-t",
            Self::SwitchWorkspace => "mod-alt-w",
            // Cmd+Option on macOS; elsewhere Alt alone, because Ctrl+Alt is
            // AltGr and types characters on many layouts.
            Self::SwitchWorkspace1 if mac => "mod-alt-1",
            Self::SwitchWorkspace1 => "alt-1",
            Self::SwitchWorkspace2 if mac => "mod-alt-2",
            Self::SwitchWorkspace2 => "alt-2",
            Self::SwitchWorkspace3 if mac => "mod-alt-3",
            Self::SwitchWorkspace3 => "alt-3",
            Self::SwitchWorkspace4 if mac => "mod-alt-4",
            Self::SwitchWorkspace4 => "alt-4",
            Self::SwitchWorkspace5 if mac => "mod-alt-5",
            Self::SwitchWorkspace5 => "alt-5",
            Self::SwitchWorkspace6 if mac => "mod-alt-6",
            Self::SwitchWorkspace6 => "alt-6",
            Self::SwitchWorkspace7 if mac => "mod-alt-7",
            Self::SwitchWorkspace7 => "alt-7",
            Self::SwitchWorkspace8 if mac => "mod-alt-8",
            Self::SwitchWorkspace8 => "alt-8",
            Self::SwitchWorkspace9 if mac => "mod-alt-9",
            Self::SwitchWorkspace9 => "alt-9",
            Self::NextWorkspace if mac => "mod-alt-down",
            Self::NextWorkspace => "alt-down",
            Self::PrevWorkspace if mac => "mod-alt-up",
            Self::PrevWorkspace => "alt-up",
            Self::NewChat => "mod-n",
            Self::NewChatWithoutProject => "mod-alt-n",
            Self::OpenProject => "mod-o",
            Self::Settings => "mod-,",
            Self::CloseTab => "mod-w",
            Self::ToggleLeftSidebar => "mod-b",
            Self::ToggleRightSidebar => "mod-alt-b",
            Self::ToggleTerminal => "mod-j",
            Self::FocusComposer => "mod-l",
            Self::NextTab => "mod-shift-]",
            Self::PrevTab => "mod-shift-[",
            Self::SelectTab1 => "mod-1",
            Self::SelectTab2 => "mod-2",
            Self::SelectTab3 => "mod-3",
            Self::SelectTab4 => "mod-4",
            Self::SelectTab5 => "mod-5",
            Self::SelectTab6 => "mod-6",
            Self::SelectTab7 => "mod-7",
            Self::SelectTab8 => "mod-8",
            Self::SelectLastTab => "mod-9",
            Self::NewTab => "mod-t",
            Self::NextChat => "ctrl-tab",
            Self::PrevChat => "ctrl-shift-tab",
            Self::NextPanel => "mod-alt-]",
            Self::PrevPanel => "mod-alt-[",
            Self::FocusNextPane => "ctrl-`",
            Self::FocusPrevPane => "ctrl-shift-`",
            Self::OpenChatSwitcher => "mod-k",
            Self::SearchFiles => "mod-p",
            Self::ShowShortcuts => "mod-/",
            Self::ToggleSensitiveText => "mod-shift-h",
            Self::FindInChat => "mod-f",
            Self::OpenModelPicker => "alt-p",
            Self::CycleReasoningEffort => "alt-t",
            Self::ToggleFastMode => "alt-o",
            Self::StopBackgroundTasks => "mod-shift-k",
            Self::ComposerSubmit => "enter",
            Self::ComposerNewline => "shift-enter",
            Self::ComposerForceSubmit => "mod-enter",
            Self::ComposerTogglePlanMode => "shift-tab",
            Self::ComposerPreviousMessage => "up",
            Self::ComposerNextMessage => "down",
            Self::ComposerQueueSubmit => "alt-enter",
            Self::ComposerDeleteToStart => "ctrl-u",
            Self::ComposerDeleteToEnd => "ctrl-k",
            Self::ComposerDeleteWord => "ctrl-backspace",
            Self::ComposerInterrupt => "escape",
            Self::ComposerYank => "ctrl-y",
            Self::ComposerYankPop => "alt-y",
            Self::ComposerStash => "ctrl-s",
            Self::ComposerSearchHistory => "ctrl-r",
            Self::EditorSave => "mod-s",
            Self::EditorAnnotate => "mod-shift-a",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::SwitchWorkspace => "Switch workspace",
            Self::SwitchWorkspace1 => "Switch to workspace 1",
            Self::SwitchWorkspace2 => "Switch to workspace 2",
            Self::SwitchWorkspace3 => "Switch to workspace 3",
            Self::SwitchWorkspace4 => "Switch to workspace 4",
            Self::SwitchWorkspace5 => "Switch to workspace 5",
            Self::SwitchWorkspace6 => "Switch to workspace 6",
            Self::SwitchWorkspace7 => "Switch to workspace 7",
            Self::SwitchWorkspace8 => "Switch to workspace 8",
            Self::SwitchWorkspace9 => "Switch to workspace 9",
            Self::NextWorkspace => "Next workspace",
            Self::PrevWorkspace => "Previous workspace",
            Self::NewChat => "New chat",
            Self::NewChatWithoutProject => "New chat without a project",
            Self::OpenProject => "Open project",
            Self::Settings => "Settings",
            Self::CloseTab => "Close tab",
            Self::ToggleLeftSidebar => "Toggle projects panel",
            Self::ToggleRightSidebar => "Toggle files sidebar",
            Self::ToggleTerminal => "Toggle terminal",
            Self::FocusComposer => "Focus composer",
            Self::NextTab => "Next tab",
            Self::PrevTab => "Previous tab",
            Self::SelectTab1 => "Go to tab 1",
            Self::SelectTab2 => "Go to tab 2",
            Self::SelectTab3 => "Go to tab 3",
            Self::SelectTab4 => "Go to tab 4",
            Self::SelectTab5 => "Go to tab 5",
            Self::SelectTab6 => "Go to tab 6",
            Self::SelectTab7 => "Go to tab 7",
            Self::SelectTab8 => "Go to tab 8",
            Self::SelectLastTab => "Go to last tab",
            Self::NewTab => "New tab",
            Self::NextChat => "Next chat",
            Self::PrevChat => "Previous chat",
            Self::NextPanel => "Next panel",
            Self::PrevPanel => "Previous panel",
            Self::FocusNextPane => "Focus next pane",
            Self::FocusPrevPane => "Focus previous pane",
            Self::OpenChatSwitcher => "Open chat switcher",
            Self::SearchFiles => "Search files",
            Self::ShowShortcuts => "Show keyboard shortcuts",
            Self::ToggleSensitiveText => "Show or hide sensitive text",
            Self::FindInChat => "Find in chat",
            Self::OpenModelPicker => "Switch model",
            Self::CycleReasoningEffort => "Change reasoning effort",
            Self::ToggleFastMode => "Toggle fast mode",
            Self::ToggleToolDetails => "Expand or collapse tool details",
            Self::ToggleTaskList => "Show or hide task list",
            Self::StopBackgroundTasks => "Stop background tasks",
            Self::ComposerSubmit => "Send message",
            Self::ComposerNewline => "Insert newline",
            Self::ComposerForceSubmit => "Send message now",
            Self::ComposerTogglePlanMode => "Toggle plan mode",
            Self::ComposerPreviousMessage => "Previous sent message",
            Self::ComposerNextMessage => "Next sent message",
            Self::ComposerQueueSubmit => "Queue message",
            Self::ComposerDeleteToStart => "Delete to line start",
            Self::ComposerDeleteToEnd => "Delete to line end",
            Self::ComposerDeleteWord => "Delete previous word",
            Self::ComposerInterrupt => "Stop agent (press twice)",
            Self::ComposerYank => "Paste deleted text",
            Self::ComposerYankPop => "Cycle deleted text",
            Self::ComposerStash => "Stash draft",
            Self::ComposerSearchHistory => "Search sent messages",
            Self::EditorSave => "Save file",
            Self::EditorAnnotate => "Annotate selection",
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            Self::ComposerSubmit
            | Self::ComposerNewline
            | Self::ComposerForceSubmit
            | Self::ComposerTogglePlanMode
            | Self::ComposerPreviousMessage
            | Self::ComposerNextMessage
            | Self::ComposerQueueSubmit
            | Self::ComposerDeleteToStart
            | Self::ComposerDeleteToEnd
            | Self::ComposerDeleteWord
            | Self::ComposerInterrupt
            | Self::ComposerYank
            | Self::ComposerYankPop
            | Self::ComposerStash
            | Self::ComposerSearchHistory => "Composer",
            Self::EditorSave | Self::EditorAnnotate | Self::SearchFiles => "Files",
            Self::NextTab
            | Self::PrevTab
            | Self::SelectTab1
            | Self::SelectTab2
            | Self::SelectTab3
            | Self::SelectTab4
            | Self::SelectTab5
            | Self::SelectTab6
            | Self::SelectTab7
            | Self::SelectTab8
            | Self::SelectLastTab
            | Self::NextChat
            | Self::PrevChat
            | Self::NextPanel
            | Self::PrevPanel
            | Self::FocusNextPane
            | Self::FocusPrevPane => "Navigation",
            _ => "Application",
        }
    }
    pub fn context(self) -> Option<&'static str> {
        match self {
            Self::ComposerSubmit
            | Self::ComposerNewline
            | Self::ComposerForceSubmit
            | Self::ComposerTogglePlanMode
            | Self::ComposerPreviousMessage
            | Self::ComposerNextMessage
            | Self::ComposerQueueSubmit
            | Self::ComposerDeleteToStart
            | Self::ComposerDeleteToEnd
            | Self::ComposerDeleteWord
            | Self::ComposerInterrupt
            | Self::ComposerYank
            | Self::ComposerYankPop
            | Self::ComposerStash
            | Self::ComposerSearchHistory => Some("MessageComposer"),
            Self::EditorSave | Self::EditorAnnotate => Some("Input"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub key: String,
    pub command: Command,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
}

/// Convert the Electron key vocabulary without losing literal modifiers or punctuation.
pub fn normalize_key(input: &str) -> Option<String> {
    let input = input.trim().to_lowercase();
    if input.is_empty() {
        return Some(String::new());
    }
    if input == "+" {
        return Some("+".into());
    }
    let mut parts: Vec<&str> = input.split('+').collect();
    if input.ends_with("++") {
        parts.pop();
        parts.pop();
        parts.push("+");
    }
    let mut modifiers = [false; 5];
    let mut base = None;
    for token in parts {
        match token {
            "mod" => modifiers[0] = true,
            "cmd" | "meta" | "command" => modifiers[1] = true,
            "ctrl" | "control" => modifiers[2] = true,
            "alt" | "option" | "opt" => modifiers[3] = true,
            "shift" => modifiers[4] = true,
            "" => return None,
            token if base.is_none() => {
                base = Some(match token {
                    "esc" => "escape",
                    "return" => "enter",
                    "ins" => "insert",
                    "del" => "delete",
                    "pgup" => "pageup",
                    "pgdn" | "pagedn" => "pagedown",
                    "spc" | " " => "space",
                    "plus" => "+",
                    other => other,
                })
            }
            _ => return None,
        }
    }
    let base = base?;
    let mut out = Vec::new();
    for (index, token) in ["mod", "cmd", "ctrl", "alt", "shift"]
        .into_iter()
        .enumerate()
    {
        if modifiers[index] {
            out.push(token);
        }
    }
    out.push(base);
    Some(out.join("-"))
}

pub fn import(value: &serde_json::Value) -> Result<Vec<Rule>, String> {
    if value["schemaVersion"] != 1 {
        return Err("This keyboard shortcuts file uses an unsupported version.".into());
    }
    let raw = value["rules"]
        .as_array()
        .ok_or("Keyboard shortcut rules are missing.")?;
    if raw.len() > 256 {
        return Err("The keyboard shortcuts file exceeds 256 rules.".into());
    }
    raw.iter()
        .map(|value| {
            let mut rule: Rule = serde_json::from_value(value.clone())
                .map_err(|_| "A keyboard shortcut has an unknown command or invalid rule.")?;
            rule.key = normalize_key(&rule.key)
                .ok_or("A keyboard shortcut has an invalid key combination.")?;
            // Application when clauses use an empty context in Electron as well.
            if let Some(when) = &rule.when {
                evaluate_when(when)?;
            }
            Ok(rule)
        })
        .collect()
}

/// Electron's application dispatcher evaluates when clauses against an empty context.
pub fn evaluate_when(input: &str) -> Result<bool, String> {
    struct Parser<'a> {
        rest: &'a str,
        depth: usize,
    }
    impl Parser<'_> {
        fn take(&mut self, text: &str) -> bool {
            self.rest = self.rest.trim_start();
            if let Some(rest) = self.rest.strip_prefix(text) {
                self.rest = rest;
                true
            } else {
                false
            }
        }
        fn atom(&mut self) -> Result<bool, String> {
            self.depth += 1;
            if self.depth > 64 {
                return Err("Keyboard shortcut condition is too deeply nested.".into());
            }
            let value = if self.take("!") {
                !self.atom()?
            } else if self.take("(") {
                let v = self.or()?;
                if !self.take(")") {
                    return Err(
                        "Keyboard shortcut condition is missing a closing parenthesis.".into(),
                    );
                }
                v
            } else {
                self.rest = self.rest.trim_start();
                let len = self
                    .rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .count();
                if len == 0 || self.rest.starts_with(|c: char| c.is_ascii_digit()) {
                    return Err("Keyboard shortcut condition is invalid.".into());
                }
                self.rest = &self.rest[len..];
                false
            };
            self.depth -= 1;
            Ok(value)
        }
        fn and(&mut self) -> Result<bool, String> {
            let mut v = self.atom()?;
            while self.take("&&") {
                let right = self.atom()?;
                v &= right;
            }
            Ok(v)
        }
        fn or(&mut self) -> Result<bool, String> {
            let mut v = self.and()?;
            while self.take("||") {
                let right = self.and()?;
                v |= right;
            }
            Ok(v)
        }
    }
    if input.len() > 4096 {
        return Err("Keyboard shortcut condition is too long.".into());
    }
    if input.trim().is_empty() {
        return Ok(true);
    }
    let mut parser = Parser {
        rest: input,
        depth: 0,
    };
    let value = parser.or()?;
    if !parser.rest.trim().is_empty() {
        return Err("Keyboard shortcut condition contains unexpected input.".into());
    }
    Ok(value)
}
