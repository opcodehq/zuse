//! Native validation for the shared desktop keybinding file.
pub use zuse_protocol::keybindings::{Command, Rule, evaluate_when, normalize_key};

/// Settings and native browser callbacks also parse shortcuts outside an App.
pub(crate) fn parse_keystroke(
    source: &str,
) -> Result<gpui::Keystroke, gpui::InvalidKeystrokeError> {
    #[cfg(feature = "gpui-fast")]
    {
        use gpui::OperatingSystem;
        let os = if cfg!(target_os = "macos") {
            OperatingSystem::Mac
        } else if cfg!(windows) {
            OperatingSystem::Windows
        } else if cfg!(target_os = "freebsd") {
            OperatingSystem::FreeBsd
        } else {
            OperatingSystem::Linux
        };
        gpui::Keystroke::parse_with_os(source, os)
    }
    #[cfg(not(feature = "gpui-fast"))]
    gpui::Keystroke::parse(source)
}

/// Fast reserves `new` for literals. Load validated runtime chords without
/// keeping their strings alive across keymap reloads.
pub(crate) fn key_binding(
    _cx: &gpui::App,
    chord: &str,
    action: impl gpui::Action,
    context: Option<&str>,
) -> gpui::KeyBinding {
    #[cfg(feature = "gpui-fast")]
    {
        let predicate = context.map(|s| gpui::KeyBindingContextPredicate::parse(s).unwrap().into());
        gpui::KeyBinding::load(chord, Box::new(action), predicate, false, None, _cx)
            .expect("validated shortcut")
    }
    #[cfg(not(feature = "gpui-fast"))]
    gpui::KeyBinding::new(chord, action, context)
}

pub fn import(value: &serde_json::Value) -> Result<Vec<Rule>, String> {
    let rules = zuse_protocol::keybindings::import(value)?;
    for rule in &rules {
        if !rule.key.is_empty() && parse_keystroke(&super::platform_combo(&rule.key)).is_err() {
            return Err("A keyboard shortcut has an unsupported key combination.".into());
        }
    }
    Ok(rules)
}
