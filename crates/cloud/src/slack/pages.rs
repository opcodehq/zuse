//! Slack OAuth browser pages shared by the handlers and screenshot example.
pub fn connect(account: &str, workspace: &str, repository: &str, state: &str) -> String {
    zuse_browser_page::card(&zuse_browser_page::Card {
        facts: vec![
            ("Zuse account", account.to_owned()),
            ("Workspace", workspace.to_owned()),
            ("Repository", repository.to_owned()),
        ],
        actions: vec![zuse_browser_page::Action::Form {
            label: "Choose Slack workspace",
            action: "/slack/oauth/authorize",
            fields: vec![("state", state.to_owned())],
            pending: "Opening Slack…",
        }],
        hint: Some("Close this page to cancel."),
        ..zuse_browser_page::Card::notice(
            "Slack",
            "Connect",
            zuse_browser_page::Tone::Waiting,
            "Connect Slack to Zuse",
            "Tasks from your Slack member will use this account’s repository access and cloud usage.",
        )
    })
}
pub fn confirm() -> String {
    zuse_browser_page::card(&zuse_browser_page::Card {
        hint: Some("Nothing runs from Slack until you confirm. You can close this tab."),
        ..zuse_browser_page::Card::notice(
            "Slack",
            "Confirm in Zuse",
            zuse_browser_page::Tone::Waiting,
            "One more step",
            "Return to Zuse and open Settings → Cloud. Confirm this Slack user and workspace there to finish connecting.",
        )
    })
}
