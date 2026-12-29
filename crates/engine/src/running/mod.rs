//! What Zuse is running on this computer: agents, what they started,
//! terminals and dev servers, with what each uses, and a way to stop it.
//! It measures when asked and keeps one reading, so nobody looking costs
//! nothing.
mod plain;
mod processes;
mod sorted;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use zuse_protocol::running::{ChatName, Item, Kind, Running, Stopped};

pub(crate) use plain::plain_error;

use crate::terminals::Terminals;
use crate::workspace_host::WorkspaceHost;
use crate::{DocHost, EngineError, HarnessRegistry, SessionsEngine};
use sorted::{Known, Server};

/// How long a stopped program may take to end by itself.
const GRACE: Duration = Duration::from_secs(3);

/// An [`Item::id`], read back.
#[derive(Debug, PartialEq)]
enum Target<'a> {
    /// By its chat.
    Agent(&'a str),
    Terminal(&'a str),
    Process {
        pid: u32,
        started: u64,
    },
}

impl<'a> Target<'a> {
    fn read(id: &'a str) -> Option<Self> {
        let (kind, rest) = id.split_once(':')?;
        Some(match kind {
            "agent" => Self::Agent(rest),
            "terminal" => Self::Terminal(rest),
            "process" => {
                let (pid, started) = rest.split_once(':')?;
                Self::Process {
                    pid: pid.parse().ok()?,
                    started: started.parse().ok()?,
                }
            }
            _ => return None,
        })
    }
}

/// The parts of the engine that start something, asked together.
pub(crate) struct Monitor {
    pub sessions: SessionsEngine,
    pub docs: DocHost,
    pub terminals: Terminals,
    pub workspace: WorkspaceHost,
    pub registry: Arc<HarnessRegistry>,
    pub previews: Option<zuse_preview::PreviewService>,
}

impl Monitor {
    pub fn chat(&self, id: &str) -> Option<ChatName> {
        let chat = self.workspace.chat(id).ok().flatten()?;
        Some(ChatName {
            id: chat.id,
            title: chat.title,
        })
    }

    fn known(&self) -> Vec<Known> {
        let agents = self
            .sessions
            .agent_processes()
            .into_iter()
            .filter_map(|agent| {
                Some(Known {
                    pid: agent.pid,
                    kind: Kind::Agent,
                    id: format!("agent:{}", agent.chat),
                    agent: Some(agent.harness),
                    name: self
                        .registry
                        .resolve(agent.harness)
                        .ok()?
                        .display_name()
                        .into(),
                    chat: self.chat(&agent.chat),
                })
            });
        let shells = self.terminals.live().into_iter().filter_map(|shell| {
            Some(Known {
                pid: shell.pid?,
                kind: Kind::Terminal,
                id: format!("terminal:{}", shell.id),
                agent: None,
                name: shell.name,
                chat: shell.owner.and_then(|owner| self.chat(&owner)),
            })
        });
        agents.chain(shells).collect()
    }

    fn servers(&self) -> HashMap<u32, Server> {
        let Some(previews) = &self.previews else {
            return HashMap::new();
        };
        let catalog = previews.catalog();
        catalog
            .local_services()
            .into_iter()
            .filter_map(|service| {
                let listener = catalog.local_route(&service.id)?.listener;
                let (name, _) = zuse_preview::discovery::framework(&listener.args);
                let server = Server {
                    name: name.into(),
                    port: listener.address.port(),
                };
                Some((listener.pid, server))
            })
            .collect()
    }

    async fn measure(&self) -> Result<(Vec<Item>, HashSet<String>, u64), EngineError> {
        let reading = processes::now().await?;
        let (items, busy) = sorted::sorted(
            std::process::id(),
            &reading.processes,
            &self.known(),
            &self.servers(),
        );
        Ok((items, busy, reading.memory_total))
    }

    pub async fn now(&self) -> Result<Running, EngineError> {
        let (items, _, memory_total_bytes) = self.measure().await?;
        Ok(Running {
            measured_at: chrono::Utc::now(),
            processors: std::thread::available_parallelism().map_or(1, |n| n.get()),
            memory_total_bytes,
            items,
        })
    }

    /// Stop the item `id` with everything it started. Unless `confirmed`,
    /// nothing is stopped that would end an agent's run or a program somebody
    /// started in a terminal.
    pub async fn stop(&self, id: &str, confirmed: bool) -> Result<Stopped, EngineError> {
        let ended = |ended: bool| {
            if ended {
                Stopped::Stopped
            } else {
                Stopped::Gone
            }
        };
        match Target::read(id) {
            Some(Target::Agent(chat)) => {
                let works =
                    self.sessions.turn_in_flight(chat) || self.sessions.holds_background_work(chat);
                if works && !confirmed {
                    return Ok(Stopped::EndsRun);
                }
                self.docs.stop_agent(chat).await.map(ended)
            }
            Some(Target::Terminal(terminal)) => {
                if !self
                    .terminals
                    .live()
                    .iter()
                    .any(|shell| shell.id == terminal)
                {
                    return Ok(Stopped::Gone);
                }
                if !confirmed && self.measure().await?.1.contains(id) {
                    return Ok(Stopped::EndsProgram);
                }
                self.terminals.close(terminal).map(|()| Stopped::Stopped)
            }
            Some(Target::Process { pid, started }) => {
                // Only what Zuse shows: an id made up by a caller stops nothing.
                if !self.measure().await?.0.iter().any(|item| item.id == id) {
                    return Ok(Stopped::Gone);
                }
                processes::end(pid, started, GRACE).await.map(ended)
            }
            None => Err(EngineError::Other(
                "This cannot be stopped from here.".into(),
            )),
        }
    }
}
