//! zuse-mcp — a Model Context Protocol server over the running engine.
//!
//! `zuse mcp` speaks MCP (JSON-RPC 2.0, newline-delimited) on stdin/stdout
//! and proxies every tool into the engine's localhost IPC — the same
//! `zuse_rpc` WebSocket the headed app and `zuse sync` dial. Nothing here
//! talks to the edge or touches the filesystem: the engine stays the single
//! authority for chats, devices, projects, and the command plane.
//!
//! The server is hand-rolled rather than an SDK: the MCP surface a stdio
//! tool server needs is five methods (`initialize`, `ping`, `tools/list`,
//! `tools/call`, and the `initialized` notification), and the repo already
//! owns JSON-RPC framing for the Codex and ACP drivers. Zero new crates.
//! The one exception to "nothing here touches the filesystem" is a setup
//! chat's `test_setup_script`, which runs a script on its own computer.
//!
//! When the engine launches a harness it can inject this server into the
//! agent's MCP config with `ZUSE_CHAT_ID` / `ZUSE_DEVICE_ID` in the
//! environment. Every send from such an agent is then attributed to its
//! originating chat, and a chat can never message itself.

pub mod automation_cli;
mod cloud_agent;
mod computer_wait;
mod jsonrpc;
mod machine_setup;
mod publications;
mod tools;
mod transcript;
mod zuse;

pub use jsonrpc::handle_request;
pub use jsonrpc::serve_stdio;
pub use tools::{EXTERNAL_READ_TOOLS, EXTERNAL_WRITE_TOOLS};
pub use tools::{ToolDef, Tools};
pub use transcript::{RenderOptions, RenderedMessage, render_entries};
pub use zuse::{Origin, Zuse};

/// How `zuse mcp` finds the engine and who it speaks for.
#[derive(Debug, Clone)]
pub struct McpConfig {
    /// The host's Settings switch (`ZUSE_COMPUTER_USE=1`). Execution rechecks it.
    pub computer_use: bool,
    /// Loopback IPC port of the engine to proxy (`ZUSE_IPC_PORT`, default 27654).
    pub ipc_port: u16,
    /// The chat whose agent spawned this server, when injected by the engine.
    pub origin: Origin,
    /// A cloud chat that can run commands on the owner's computers
    /// (`ZUSE_CLOUD_COMPUTERS=1`): those tools are loaded up front.
    pub cloud_computers: bool,
    /// A setup chat that configures the account's machine image
    /// (`ZUSE_MACHINE_SETUP=1`): the image tools are listed.
    pub machine_setup: bool,
}

impl McpConfig {
    /// Resolve from the process environment: `ZUSE_IPC_PORT` for the engine,
    /// `ZUSE_CHAT_ID` / `ZUSE_DEVICE_ID` for the originating chat.
    pub fn from_env() -> Self {
        let ipc_port = std::env::var("ZUSE_IPC_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(27654);
        Self {
            ipc_port,
            computer_use: std::env::var(zuse_protocol::desktop::MCP_ENV).as_deref() == Ok("1"),
            origin: Origin::from_env(),
            cloud_computers: std::env::var("ZUSE_CLOUD_COMPUTERS").as_deref() == Ok("1"),
            machine_setup: std::env::var(zuse_protocol::machine_setup::MCP_ENV).as_deref()
                == Ok("1"),
        }
    }
}

/// Run the MCP server on this process's stdin/stdout until stdin closes.
pub async fn run(config: McpConfig) -> anyhow::Result<()> {
    let zuse = Zuse::new(format!("ws://127.0.0.1:{}", config.ipc_port), config.origin);
    let tools = Tools::new(std::sync::Arc::new(zuse))
        .with_computer_use(config.computer_use)
        .with_cloud_computers(config.cloud_computers)
        .with_machine_setup(config.machine_setup);
    serve_stdio(std::sync::Arc::new(tools)).await
}

#[cfg(unix)]
pub mod desktop;
pub mod simulators;
