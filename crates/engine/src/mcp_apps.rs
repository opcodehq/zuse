//! Interactive views from MCP servers (`zuse-mcp-apps`).
//!
//! [`Captures`] watches a run's events: when a tool with a view finishes, it
//! reads the page from the tool's server and keeps it with the result, so the
//! view opens again after the agent's session is gone. [`act`] runs what an
//! open view asks for: only on its own server, only while the agent that
//! called the tool is still running, and only within the chat's access.
use crate::{EngineError, new_id};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead as _, BufReader, Write as _},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use zuse_mcp_apps::{Resource, Snapshot, Tool};
use zuse_protocol::{
    AgentEvent, HarnessId, ToolCall,
    mcp_app::{Action, Consent, Reply},
};
use zuse_providers::{
    TurnControl,
    mcp::{McpError, McpSession},
};

/// A server that takes longer to hand over a page shows its plain result.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(20);
const CALL_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The views of one chat kept on this computer, one file each.
#[derive(Clone)]
pub(crate) struct Store(PathBuf);

/// Where a kept view came from: the agent whose servers it may call, and the
/// one server it belongs to. The first line of its file; the view follows.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Origin {
    pub agent: HarnessId,
    pub server: String,
}

impl Store {
    pub fn new(uploads: &Path, chat_id: &str) -> Self {
        let chat = format!("{:x}", Sha256::digest(chat_id));
        Self(uploads.join("views").join(chat))
    }

    /// The file for a view id this module made. Any other id has none.
    fn path(&self, id: &str) -> Result<PathBuf, EngineError> {
        let id = id
            .strip_prefix("app:")
            .and_then(|id| uuid::Uuid::parse_str(id).ok())
            .ok_or_else(|| EngineError::Other("Unknown view.".into()))?;
        Ok(self.0.join(format!("{id}.json")))
    }

    fn keep(&self, id: &str, agent: HarnessId, view: &Snapshot) -> Result<(), EngineError> {
        let other = |error: String| EngineError::Other(error);
        let text = view.encode().map_err(|error| other(error.to_string()))?;
        let server = view.server.clone();
        let origin =
            serde_json::to_string(&Origin { agent, server }).map_err(|e| other(e.to_string()))?;
        std::fs::create_dir_all(&self.0)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.0)?;
        write!(file, "{origin}\n{text}")?;
        file.persist(self.path(id)?)
            .map_err(|error| other(error.to_string()))?;
        Ok(())
    }

    fn remove(&self, id: &str) {
        if let Ok(path) = self.path(id) {
            let _ = std::fs::remove_file(path);
            // Goes with its last view.
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    /// Give another chat, a copy of this one, the view as well.
    pub fn share(&self, id: &str, copy: &Store) -> Result<(), EngineError> {
        let (from, to) = (self.path(id)?, copy.path(id)?);
        if to.exists() {
            return Ok(());
        }
        std::fs::create_dir_all(&copy.0)?;
        // A kept view never changes, so both chats can share its bytes.
        std::fs::hard_link(&from, &to).or_else(|_| std::fs::copy(&from, &to).map(drop))?;
        Ok(())
    }

    /// The chat is gone.
    pub fn remove_all(&self) -> Result<(), EngineError> {
        match std::fs::remove_dir_all(&self.0) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    pub fn origin(&self, id: &str) -> Result<Origin, EngineError> {
        let mut line = String::new();
        BufReader::new(File::open(self.path(id)?)?).read_line(&mut line)?;
        serde_json::from_str(&line).map_err(|error| EngineError::Other(error.to_string()))
    }

    pub fn load(&self, id: &str) -> Result<Snapshot, EngineError> {
        let kept = std::fs::read_to_string(self.path(id)?)?;
        let (_, view) = kept.split_once('\n').unwrap_or_default();
        Snapshot::decode(view).map_err(|error| EngineError::Other(error.to_string()))
    }
}

type Page = (String, Tool, Value, Resource);
/// Hands an event to the run it belongs to. False when the run is over or its
/// chat was deleted.
type Publish = Arc<dyn Fn(AgentEvent) -> bool + Send + Sync>;

/// The views of one run's tools while the tools run.
pub(crate) struct Captures {
    store: Option<Store>,
    agent: HarnessId,
    turn: TurnControl,
    publish: Publish,
    running: HashMap<String, Running>,
}

struct Running {
    arguments: Option<Value>,
    page: tokio::task::JoinHandle<Option<Page>>,
}

impl Captures {
    pub fn new(
        store: Option<Store>,
        agent: HarnessId,
        turn: TurnControl,
        publish: Publish,
    ) -> Self {
        Self {
            store,
            agent,
            turn,
            publish,
            running: HashMap::new(),
        }
    }

    /// Follow one event of the run. The full reply of a tool ends here: every
    /// other event is handed back.
    pub fn follow(&mut self, event: AgentEvent) -> Option<AgentEvent> {
        match event {
            AgentEvent::McpToolReply { id, reply } => {
                self.finish(&id, reply);
                return None;
            }
            AgentEvent::ToolCall {
                ref id,
                call:
                    ToolCall::Mcp {
                        ref server,
                        ref tool,
                        ref input,
                    },
            } => self.start(id, server, tool, input.clone()),
            // Its plain error shows.
            AgentEvent::ToolResult {
                ref id,
                is_error: true,
                ..
            } => self.forget(id),
            AgentEvent::Done { .. } => {
                for (_, running) in self.running.drain() {
                    running.page.abort();
                }
            }
            _ => {}
        }
        Some(event)
    }

    /// Read the page while the tool runs, so the view is there with the result.
    fn start(&mut self, id: &str, server: &str, tool: &str, arguments: Option<Value>) {
        // An agent may report a call again once it knows all its arguments.
        if let Some(running) = self.running.get_mut(id) {
            running.arguments = arguments;
            return;
        }
        let (Some(_), Some(session)) = (&self.store, self.turn.mcp_session()) else {
            return;
        };
        let (server, tool) = (server.to_owned(), tool.to_owned());
        let page = tokio::spawn(async move {
            let read = tokio::time::timeout(CAPTURE_TIMEOUT, page(&session, &server, &tool));
            match read.await {
                Ok(page) => page,
                Err(_) => {
                    tracing::warn!(%server, %tool, "a tool's view took too long to load");
                    None
                }
            }
        });
        self.running
            .insert(id.to_owned(), Running { arguments, page });
    }

    fn finish(&mut self, tool_id: &str, reply: Value) {
        let (Some(running), Some(store)) = (self.running.remove(tool_id), self.store.clone())
        else {
            return;
        };
        let (agent, publish, tool_id) = (self.agent, self.publish.clone(), tool_id.to_owned());
        tokio::spawn(async move {
            let Ok(Some((server, tool, definition, page))) = running.page.await else {
                return;
            };
            let view = Snapshot::new(server, &tool, definition, running.arguments, &reply, page);
            let id = format!("app:{}", new_id());
            let event = AgentEvent::McpApp {
                id: id.clone(),
                tool_id,
                title: view.title.clone(),
                server: view.server.clone(),
            };
            let kept = tokio::task::spawn_blocking({
                let (store, id) = (store.clone(), id.clone());
                move || store.keep(&id, agent, &view)
            })
            .await;
            match kept {
                Ok(Ok(())) if publish(event) => {}
                Ok(Ok(())) => store.remove(&id),
                Ok(Err(error)) => tracing::warn!(%error, "a tool's view was not kept"),
                Err(error) => tracing::warn!(%error, "a tool's view was not kept"),
            }
        });
    }

    /// The chat has no place for this view any more.
    pub fn discard(&self, id: &str) {
        if let Some(store) = &self.store {
            store.remove(id);
        }
    }

    fn forget(&mut self, id: &str) {
        if let Some(running) = self.running.remove(id) {
            running.page.abort();
        }
    }
}

impl Drop for Captures {
    fn drop(&mut self) {
        for (_, running) in self.running.drain() {
            running.page.abort();
        }
    }
}

/// The view of the tool an agent called, if it has one.
async fn page(session: &McpSession, server: &str, tool: &str) -> Option<Page> {
    let found = session.find(server, tool).await.ok()?;
    let tool = Tool::from_definition(&found.definition)?;
    let uri = tool.view.clone()?;
    let read = match session.read(&found.server, &uri).await {
        Ok(reply) => Resource::from_contents(&uri, &reply).map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    match read {
        Ok(page) => Some((found.server, tool, found.definition, page)),
        Err(error) => {
            tracing::warn!(server = %found.server, tool = %tool.name, %error, "a tool's view can't be shown");
            None
        }
    }
}

/// The agent behind an open view: the one that called its tool, still running.
pub(crate) struct Live {
    pub session: McpSession,
    /// The chat is in plan mode, where nothing may change.
    pub plan: bool,
}

/// Run what a view asked of its own `server`.
pub(crate) async fn act(
    server: &str,
    live: Live,
    action: Action,
    consent: Consent,
) -> Result<Reply, McpError> {
    let run = async {
        let session = &live.session;
        session.view_used();
        match action {
            Action::Read { uri } => session.read(server, &uri).await.map(Reply::Result),
            Action::Call { tool, arguments } => {
                call(server, &live, &tool, arguments, consent).await
            }
        }
    };
    tokio::time::timeout(CALL_TIMEOUT, run)
        .await
        .unwrap_or_else(|_| Err(McpError::Failed("The server took too long.".into())))
}

async fn call(
    server: &str,
    live: &Live,
    name: &str,
    arguments: Value,
    consent: Consent,
) -> Result<Reply, McpError> {
    let refuse = |message: &str| Err(McpError::Failed(message.into()));
    if !arguments.is_object() {
        return refuse("The arguments must be an object.");
    }
    let found = live.session.find(server, name).await?;
    let tool = Tool::from_definition(&found.definition)
        .filter(|tool| tool.callable_by_view && found.server == server);
    let Some(tool) = tool else {
        return refuse("The server doesn't let its views call this tool.");
    };
    if !tool.read_only && live.plan {
        return refuse("This chat is in plan mode, where tools may only read.");
    }
    let approval = |repeat| {
        Ok(Reply::Approval {
            title: tool.title.clone(),
            arguments: arguments.clone(),
            repeat,
        })
    };
    let given = consent == Consent::Given;
    let standing = consent == Consent::Standing && !tool.destructive;
    if !(tool.read_only || given || standing) {
        return approval(!tool.destructive);
    }
    let called = live
        .session
        .call(server, &tool.name, arguments.clone(), given);
    match called.await {
        Ok(result) => Ok(Reply::Result(zuse_mcp_apps::standard_result(&result))),
        // The person's own rule for the agent asks each time.
        Err(McpError::NeedsApproval) if !given => approval(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests;
