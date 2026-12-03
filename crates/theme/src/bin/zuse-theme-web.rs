//! Export the desktop palette roles used by the browser, without a second color table.
use serde_json::json;
use std::{collections::BTreeMap, io};
use zuse_theme::ThemeRegistry;

fn main() -> anyhow::Result<()> {
    let themes: BTreeMap<_, _> = ["zuse-dark", "zuse-light"]
        .into_iter()
        .map(|id| {
            let theme = ThemeRegistry::builtin()
                .variant(id)
                .expect("built-in theme");
            (
                id,
                json!({
                    "colors": theme.colors,
                    "accent": theme.accent,
                    "terminal": theme.terminal,
                    "syntax": theme.syntax,
                }),
            )
        })
        .collect();
    serde_json::to_writer_pretty(io::stdout(), &themes)?;
    Ok(())
}
