//! A selected account may have no optional display label.
pub(super) fn selected_label(label: Option<&str>, scope: Option<&str>, agent: &str) -> String {
    label
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "{} · {agent}",
                if scope == Some("organization") {
                    "Organization"
                } else {
                    "Personal"
                }
            )
        })
}
