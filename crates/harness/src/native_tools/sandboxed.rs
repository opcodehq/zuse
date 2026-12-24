//! Runs shell commands inside the sandbox, and asks when it gets in the way.
//!
//! The access level picks the rules: planning may write nothing, asking first
//! may write the checkout, full access has no sandbox. A blocked command comes
//! back with the reason, and runs again only once the user allows that one
//! thing.
use super::*;
use crate::processes::{SandboxGrant, SandboxPolicy, SandboxReport, sandbox::RUN_AGAIN};
use std::collections::HashMap;

/// The approval's tool name; `zuse:sandbox` once the host names its harness.
pub const TOOL: &str = "sandbox";
/// How often one call may ask and start over. Each run can reveal one more
/// thing, and a command that keeps finding new ones should return to the agent.
const ROUNDS: usize = 3;
/// How much of a stopped run's output its rerun repeats to the agent.
const EARLIER_OUTPUT: usize = 4000;

/// What a host decided for commands in this chat. Hosts return `None` to run
/// without the sandbox: it is off, or this computer has none.
#[derive(Debug, Clone, Default)]
pub struct CommandSandbox {
    pub roots: Vec<PathBuf>,
    /// Permissions the user saved earlier for this chat or project.
    pub allowed: Vec<SavedGrant>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedGrant {
    #[serde(flatten)]
    pub grant: SandboxGrant,
    /// The one command an [`SandboxGrant::Unsandboxed`] permission is for.
    #[serde(default)]
    pub command: Option<String>,
}

pub(super) struct Command {
    pub text: String,
    pub cwd: PathBuf,
    pub label: String,
    pub timeout_ms: u64,
    pub yield_ms: u64,
    pub notify_on_output: Option<String>,
}

/// Commands that outlived their tool call, so a later refusal can still be
/// asked about when the agent runs the same command again.
#[derive(Default)]
pub(super) struct Unfinished(std::sync::Mutex<HashMap<String, (String, PathBuf)>>);
impl Unfinished {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (String, PathBuf)>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl NativeTools {
    /// The rules for the next command, before any one-time permission.
    pub(super) fn command_policy(&self, context: &ToolContext, command: &str) -> SandboxPolicy {
        let planning = context.read_only || context.permission_mode == PermissionMode::Plan;
        if !planning && (self.runtime_mode)() == RuntimeMode::FullAccess {
            return SandboxPolicy::default();
        }
        let Some(sandbox) = (self.sandbox)() else {
            return SandboxPolicy::default();
        };
        if planning {
            return SandboxPolicy::read_only();
        }
        let mut policy = SandboxPolicy::with_roots(sandbox.roots);
        for saved in &sandbox.allowed {
            if saved.grant != SandboxGrant::Unsandboxed || saved.command.as_deref() == Some(command)
            {
                policy.allow(&saved.grant);
            }
        }
        policy
    }

    pub(super) async fn run_command(
        &self,
        command: Command,
        context: &ToolContext,
    ) -> Result<ToolOutput, Error> {
        let mut once = Vec::new();
        let mut earlier = None;
        if let Some(report) = self.blocked_before(&command, context) {
            match self.ask(&command, &report, context).await? {
                Some(grants) => once = grants,
                None => {
                    return Err(Error::Tool(format!(
                        "{} It was not allowed, so the command was not run again.",
                        report.message
                    )));
                }
            }
        }
        for round in 0.. {
            let mut policy = self.command_policy(context, &command.text);
            once.iter().for_each(|grant| policy.allow(grant));
            let process = self
                .processes
                .start(
                    ProcessStart {
                        file: "/bin/bash".into(),
                        args: vec!["-lc".into(), command.text.clone()],
                        cwd: command.cwd.clone(),
                        label: command.label.clone(),
                        timeout_ms: command.timeout_ms,
                        notify_on_output: command.notify_on_output.clone(),
                        notify: true,
                        sandbox: policy,
                    },
                    context,
                )
                .await?;
            let id = process.id;
            let record = self
                .processes
                .wait(&id, &context.agent_id, command.yield_ms, &context.cancel)
                .await?;
            let mut declined = false;
            if let Some(report) = record.stopped_by_sandbox()
                && round < ROUNDS
            {
                match self.ask(&command, report, context).await? {
                    // Nothing new to allow means asking again cannot help.
                    Some(grants) if grants.iter().any(|grant| !once.contains(grant)) => {
                        once.extend(grants);
                        let printed = self
                            .processes
                            .output(&id, &context.agent_id, 0, EARLIER_OUTPUT)
                            .await?;
                        earlier = Some(format!(
                            "This command already ran, and the sandbox stopped it: {} The user allowed that, and the command ran again from the start, so anything it did before that point happened twice. The earlier run ended with exit code {} and printed:\n{}",
                            report.message,
                            record
                                .exit_code
                                .map_or("none".into(), |code| code.to_string()),
                            printed.text.trim_end()
                        ));
                        continue;
                    }
                    Some(_) => {}
                    None => declined = true,
                }
            }
            if record.status == crate::processes::ProcessStatus::Running {
                self.processes.leave_unanswered(&id, &context.agent_id)?;
                self.unfinished
                    .lock()
                    .insert(id.clone(), (command.text.clone(), command.cwd.clone()));
            }
            let output = self
                .process_output_with(&id, &context.agent_id, 0, 16000, declined, earlier)
                .await?;
            self.processes
                .handoff(&id, &context.agent_id, &context.cancel)?;
            return Ok(output);
        }
        unreachable!("every round returns or starts another")
    }

    /// The refusal an earlier run of this exact command ended with after its
    /// tool call had returned.
    fn blocked_before(&self, command: &Command, context: &ToolContext) -> Option<SandboxReport> {
        if !self.command_policy(context, &command.text).is_enabled() {
            return None;
        }
        let records = self.processes.list(&context.agent_id);
        let mut unfinished = self.unfinished.lock();
        let mut found = None;
        for record in records {
            if record.status == crate::processes::ProcessStatus::Running {
                continue;
            }
            let Some((text, cwd)) = unfinished.remove(&record.id) else {
                continue;
            };
            if text == command.text && cwd == command.cwd {
                found = record.stopped_by_sandbox().cloned();
            } else if record.stopped_by_sandbox().is_some() {
                unfinished.insert(record.id, (text, cwd));
            }
        }
        found
    }

    /// Ask for everything `report` names. `None` when the user said no, or
    /// nobody can be asked.
    async fn ask(
        &self,
        command: &Command,
        report: &SandboxReport,
        context: &ToolContext,
    ) -> Result<Option<Vec<SandboxGrant>>, Error> {
        let Some(callbacks) = self.callbacks.as_ref().filter(|c| c.approvals()) else {
            return Ok(None);
        };
        let mut grants = Vec::new();
        for blocked in &report.blocked {
            let grant = blocked.grant(self.home.as_deref());
            if grants.contains(&grant) {
                continue;
            }
            let mut input = serde_json::to_value(&grant).map_err(|_| Error::Storage)?;
            input["command"] = json!(command.text);
            input["reason"] = json!(blocked.summary());
            let path = match &grant {
                SandboxGrant::Write { path } => Some(path.clone()),
                _ => None,
            };
            let _approval = self.approval_gate.lock().await;
            check(&context.cancel)?;
            let request = ApprovalRequest {
                tool: TOOL.into(),
                input,
                path,
            };
            if !callbacks.approve(request, context.clone()).await? {
                return Ok(None);
            }
            grants.push(grant);
        }
        Ok(Some(grants))
    }

    pub(super) async fn process_output_with(
        &self,
        id: &str,
        agent: &str,
        cursor: u64,
        max: usize,
        declined: bool,
        earlier_run: Option<String>,
    ) -> Result<ToolOutput, Error> {
        let mut output = self.processes.output(id, agent, cursor, max).await?;
        output.earlier_run = earlier_run;
        let failed = output.process.stopped_by_sandbox().is_some();
        if let Some(report) = output.process.sandbox.as_mut().filter(|_| failed) {
            let next = if declined {
                "It was not allowed."
            } else {
                RUN_AGAIN
            };
            report.message = format!("{} {next}", report.message);
        }
        Ok(ToolOutput::Text(
            serde_json::to_string(&output).map_err(|_| error("Could not encode process output"))?,
        ))
    }
}
