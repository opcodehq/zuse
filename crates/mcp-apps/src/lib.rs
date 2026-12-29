//! MCP Apps: interactive views an MCP server ships with its tools.
//!
//! The open standard (`io.modelcontextprotocol/ui`, revision 2026-01-26) links
//! a tool to a `ui://` HTML page and describes the messages between that page
//! and its host. This crate holds what every Zuse client and the engine share:
//!
//! - [`Tool`]: which page a tool opens, who may call it, whether it only reads.
//! - [`Resource`]: the page itself and the [`Domains`] it declared.
//! - [`Snapshot`]: one finished call with its page, so the view opens again
//!   after the agent's session is gone.
//! - [`SHELL`] and [`shell_headers`]: the trusted page around the untrusted
//!   one. It confines the page, speaks the standard to it, and asks the person
//!   before anything leaves the view. Desktop and web both load this file.
//!
//! The page is untrusted code. `internal-docs/mcp-apps.md` lists each rule and
//! what enforces it.

mod domains;
mod resource;
mod result;
mod snapshot;
mod tool;

pub use domains::{Domains, shell_headers};
pub use resource::Resource;
pub use result::standard as standard_result;
pub use snapshot::{MAX_SNAPSHOT_BYTES, Snapshot};
pub use tool::Tool;

/// Media type of a page this host can show.
pub const MIME_TYPE: &str = "text/html;profile=mcp-app";

/// The extension name agents and servers negotiate the standard with.
pub const EXTENSION: &str = "io.modelcontextprotocol/ui";

/// The trusted page that confines a view and talks to it.
pub const SHELL: &str = include_str!("shell.html");

/// Why a tool's view can't be shown. The plain result shows instead.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the server returned no {MIME_TYPE} page")]
    NoPage,
    #[error("the page is too large")]
    TooLarge,
    #[error("the saved view can't be read")]
    Unreadable,
}
