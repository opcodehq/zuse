//! Native validation for the shared desktop keybinding file.
pub use zuse_protocol::keybindings::{Command, Rule, evaluate_when, normalize_key};
pub fn import(value: &serde_json::Value) -> Result<Vec<Rule>, String> {
    let rules = zuse_protocol::keybindings::import(value)?;
    for rule in &rules {
        if !rule.key.is_empty()
            && gpui::Keystroke::parse(&super::platform_combo(&rule.key)).is_err()
        {
            return Err("A keyboard shortcut has an unsupported key combination.".into());
        }
    }
    Ok(rules)
}
