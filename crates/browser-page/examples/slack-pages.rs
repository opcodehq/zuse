//! Render the exact server OAuth page builders without a database or account.
#[path = "../../cloud/src/slack/pages.rs"]
mod pages;
fn main() -> std::io::Result<()> {
    let out = std::env::args().nth(1).expect("output directory");
    std::fs::create_dir_all(&out)?;
    std::fs::write(
        format!("{out}/oauth-connect.html"),
        pages::connect("raj@example.com", "Zuse", "opcodehq/zuse", "fixture-state"),
    )?;
    std::fs::write(format!("{out}/oauth-confirm.html"), pages::confirm())?;
    Ok(())
}
