//! A running agent's own MCP servers, reachable for a tool's view.
//!
//! The agent holds the connections, so the host asks its driver: which tool a
//! call named, a resource, one more tool call. A driver whose agent can't do
//! this never serves, and its tools show their plain results.
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

/// A tool as its server lists it, with the server's real name. Agents may
/// report calls under a changed name.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundTool {
    pub server: String,
    pub definition: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpError {
    #[error("The agent's session has ended.")]
    Closed,
    /// The agent's own rules want the person asked. Nothing ran.
    #[error("This call needs approval.")]
    NeedsApproval,
    #[error("{0}")]
    Failed(String),
}

pub type McpReply<T> = oneshot::Sender<Result<T, McpError>>;

/// One request for a driver to answer.
pub enum McpJob {
    Find {
        server: String,
        tool: String,
        reply: McpReply<FoundTool>,
    },
    Read {
        server: String,
        uri: String,
        reply: McpReply<Value>,
    },
    Call {
        server: String,
        tool: String,
        arguments: Value,
        /// The person agreed to this call.
        approved: bool,
        reply: McpReply<Value>,
    },
}

/// Host side: the servers of one live agent.
#[derive(Clone)]
pub struct McpSession {
    jobs: mpsc::UnboundedSender<McpJob>,
    usage: std::sync::Arc<Usage>,
}

/// How much the tools' views need this agent.
#[derive(Default)]
struct Usage {
    open: std::sync::atomic::AtomicUsize,
    used_at: std::sync::Mutex<Option<std::time::Instant>>,
}

impl Usage {
    fn touch(&self) {
        *self.used_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
    }
}

/// Someone has a view open that this agent answers.
pub struct OpenView(std::sync::Arc<Usage>);

impl OpenView {
    /// Whether `session` is the one this view was opened with.
    pub fn is_with(&self, session: &McpSession) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &session.usage)
    }
}

impl Drop for OpenView {
    fn drop(&mut self) {
        self.0
            .open
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

impl McpSession {
    /// The tool an agent called as `server` and `tool`.
    pub async fn find(&self, server: &str, tool: &str) -> Result<FoundTool, McpError> {
        let (server, tool) = (server.to_owned(), tool.to_owned());
        self.ask(|reply| McpJob::Find {
            server,
            tool,
            reply,
        })
        .await
    }

    pub async fn read(&self, server: &str, uri: &str) -> Result<Value, McpError> {
        let (server, uri) = (server.to_owned(), uri.to_owned());
        self.ask(|reply| McpJob::Read { server, uri, reply }).await
    }

    pub async fn call(
        &self,
        server: &str,
        tool: &str,
        arguments: Value,
        approved: bool,
    ) -> Result<Value, McpError> {
        let (server, tool) = (server.to_owned(), tool.to_owned());
        self.ask(|reply| McpJob::Call {
            server,
            tool,
            arguments,
            approved,
            reply,
        })
        .await
    }

    /// Resolves once the agent's session has ended.
    pub async fn closed(&self) {
        self.jobs.closed().await;
    }

    /// Someone used a view.
    pub fn view_used(&self) {
        self.usage.touch();
    }

    /// Someone opened a view, until the returned guard drops.
    pub fn open_view(&self) -> OpenView {
        self.usage.touch();
        self.usage
            .open
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        OpenView(self.usage.clone())
    }

    /// The agent has nothing more to do. A view open now is only being looked
    /// at from here on.
    pub fn turn_ended(&self) {
        if self.usage.open.load(std::sync::atomic::Ordering::Relaxed) > 0 {
            self.usage.touch();
        }
    }

    /// Within the last `window` a view was opened, used, or was open when the
    /// agent finished: someone may still be using it.
    pub fn used_within(&self, window: std::time::Duration) -> bool {
        let used = *self.usage.used_at.lock().unwrap_or_else(|e| e.into_inner());
        used.is_some_and(|at| at.elapsed() < window)
    }

    async fn ask<T>(&self, job: impl FnOnce(McpReply<T>) -> McpJob) -> Result<T, McpError> {
        let (reply, answer) = oneshot::channel();
        self.jobs.send(job(reply)).map_err(|_| McpError::Closed)?;
        answer.await.unwrap_or(Err(McpError::Closed))
    }
}

/// Where a runtime's driver and its host meet.
#[derive(Clone, Default)]
pub(crate) struct McpSeam(std::sync::Arc<std::sync::Mutex<Option<McpSession>>>);

impl McpSeam {
    pub(crate) fn session(&self) -> Option<McpSession> {
        let session = self.0.lock().unwrap_or_else(|e| e.into_inner());
        session.clone().filter(|session| !session.jobs.is_closed())
    }

    pub(crate) fn serve(&self) -> mpsc::UnboundedReceiver<McpJob> {
        let (jobs, incoming) = mpsc::unbounded_channel();
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(McpSession {
            jobs,
            usage: Default::default(),
        });
        incoming
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_view_that_is_open_keeps_its_agent_for_a_while() {
        let seam = McpSeam::default();
        let _jobs = seam.serve();
        let session = seam.session().unwrap();
        let used = || session.used_within(Duration::from_millis(40));
        session.turn_ended();
        assert!(!used(), "nobody has opened a view");

        let view = session.open_view();
        assert!(used());
        std::thread::sleep(Duration::from_millis(60));
        assert!(!used());
        session.turn_ended();
        assert!(used(), "still open when the agent finished");

        drop(view);
        std::thread::sleep(Duration::from_millis(60));
        session.turn_ended();
        assert!(!used());
    }
}
