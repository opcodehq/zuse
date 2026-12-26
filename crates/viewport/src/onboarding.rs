//! First-run onboarding, shared by the desktop app and the browser: sign in,
//! join or name a workspace, then connect what you need — agents on this
//! computer, GitHub and repositories, AI subscriptions for cloud computers,
//! Slack and Linear — and give an agent its first task. Only naming the
//! workspace is required, and there is no payment step: plans are chosen in
//! Settings → Billing.
//!
//! The order and skip rules live in [`flow`]. The view drives entities the
//! host already has (the workspace card, the cloud setup panel, Slack) and
//! asks the host, through [`Event`], for what only it can do: start the
//! browser sign-in, switch a local agent, pick a folder, connect Linear.
mod art;
mod flow;
pub mod look;
mod view;

pub use flow::{Facts, Flow, GithubIdentity, Path, Step};
pub use view::{Account, Event, LocalAgent, Onboarding, STARTER_TASKS, StarterTask, T3Threads};

/// The browser link from a `CLOUD_ACCOUNT_SIGN_IN` reply; only secure links
/// are opened. Every host opens sign-in through this.
pub fn sign_in_url(reply: &serde_json::Value) -> Option<&str> {
    reply["url"]
        .as_str()
        .filter(|url| url.starts_with("https://"))
}

#[cfg(test)]
mod tests;
