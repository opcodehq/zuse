//! How far each chat's run has come, for the phones that follow it
//! (`crate::phone_progress`): the agent's plan and the files it changed.
use super::*;
use std::collections::HashSet;
use zuse_protocol::phone_progress::{Doing, NamedRun};

/// The latest run of every chat that had one since the engine started.
pub type Runs = HashMap<String, NamedRun>;

pub(super) struct RunProgress {
    runs: watch::Sender<Runs>,
    touched: Mutex<HashMap<String, Touched>>,
}

/// The files of a chat's run.
#[derive(Default)]
struct Touched {
    changed: HashSet<String>,
    /// Those of edits without a result yet, by call.
    pending: HashMap<String, String>,
}

impl SessionsEngine {
    pub fn watch_runs(&self) -> watch::Receiver<Runs> {
        self.inner.run_progress.runs.subscribe()
    }
}

impl RunProgress {
    pub(super) fn new() -> Self {
        Self {
            runs: watch::channel(Runs::new()).0,
            touched: Mutex::default(),
        }
    }

    /// A run of `chat` begins, with nothing done yet.
    pub(super) fn begin(&self, chat: &str, now: i64) {
        lock(&self.touched).remove(chat);
        self.change(chat, |run| {
            *run = NamedRun::default();
            run.run.began = now;
        });
    }

    fn change(&self, chat: &str, change: impl FnOnce(&mut NamedRun)) {
        self.runs.send_if_modified(|runs| {
            let run = runs.entry(chat.to_owned()).or_default();
            let before = run.clone();
            change(run);
            *run != before
        });
    }

    /// Takes in what the agent of `chat` did.
    pub(super) fn note(&self, chat: &str, agent: HarnessId, event: &AgentEvent) {
        match event {
            AgentEvent::ToolCall { id, call } => {
                if let ToolCall::WriteFile { path, .. }
                | ToolCall::EditFile { path, .. }
                | ToolCall::ApplyPatch { path: Some(path) } = call
                {
                    let mut touched = lock(&self.touched);
                    let touched = touched.entry(chat.to_owned()).or_default();
                    touched.pending.insert(id.clone(), path.clone());
                }
                self.change(chat, |run| {
                    run.run.agent = agent.into();
                    match call {
                        ToolCall::Todo { items } => run.plan(items),
                        call => run.run.doing = Doing::from(call),
                    }
                });
            }
            AgentEvent::ToolResult {
                id, is_error, diff, ..
            } => {
                let stat = diff.as_ref().map(zuse_model::diff_stat);
                let mut touched = lock(&self.touched);
                let touched = touched.entry(chat.to_owned()).or_default();
                let pending = touched.pending.remove(id);
                let file = stat.as_ref().map(|stat| stat.path.clone()).or(pending);
                let Some(file) = file.filter(|_| !is_error) else {
                    return;
                };
                touched.changed.insert(file);
                let files = saturating(touched.changed.len() as u64);
                let (added, removed) =
                    stat.map_or((0, 0), |stat| (stat.additions, stat.deletions));
                self.change(chat, |run| {
                    run.run.files = files;
                    run.run.added = run.run.added.saturating_add(saturating(added));
                    run.run.removed = run.run.removed.saturating_add(saturating(removed));
                });
            }
            AgentEvent::SessionStarted { .. } => {
                self.change(chat, |run| run.run.agent = agent.into());
            }
            _ => {}
        }
    }
}

fn saturating(count: u64) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::{TodoItem, TodoStatus, ToolDiff};

    fn call(id: &str, call: ToolCall) -> AgentEvent {
        AgentEvent::ToolCall {
            id: id.into(),
            call,
        }
    }

    fn edit(id: &str, path: &str) -> AgentEvent {
        call(
            id,
            ToolCall::EditFile {
                path: path.into(),
                old_string: None,
                new_string: None,
            },
        )
    }

    fn result(id: &str, is_error: bool, diff: Option<(&str, &str, &str)>) -> AgentEvent {
        AgentEvent::ToolResult {
            id: id.into(),
            is_error,
            output: None,
            diff: diff.map(|(path, old, new)| ToolDiff {
                path: path.into(),
                old_text: Some(old.into()),
                new_text: new.into(),
            }),
        }
    }

    #[test]
    fn a_run_counts_its_steps_files_and_lines_and_starts_over_with_the_next() {
        let progress = RunProgress::new();
        let runs = progress.runs.subscribe();
        let now = || runs.borrow()["chat"].clone();
        progress.begin("chat", 5);
        let agent = HarnessId::Codex;
        for event in [
            call(
                "plan",
                ToolCall::Todo {
                    items: vec![
                        TodoItem::new("Read the code", TodoStatus::Completed),
                        TodoItem::new("Fix the login", TodoStatus::InProgress),
                    ],
                },
            ),
            edit("1", "a.rs"),
            result("1", false, Some(("a.rs", "one\ntwo\n", "one\n2\n3\n"))),
            edit("2", "a.rs"),
            result("2", false, Some(("a.rs", "one\n", ""))),
            // An agent that shows no diff still changed the file.
            edit("3", "b.rs"),
            result("3", false, None),
            // An edit that failed changed nothing, a command is no edit.
            edit("4", "c.rs"),
            result("4", true, None),
            call(
                "5",
                ToolCall::Exec {
                    command: "test".into(),
                },
            ),
            result("5", false, None),
        ] {
            progress.note("chat", agent, &event);
        }
        let run = now().run;
        assert_eq!((run.began, run.agent.as_str()), (5, "codex"));
        assert_eq!((run.done, run.steps, run.doing), (1, 2, Doing::Running));
        assert_eq!((run.files, run.added, run.removed), (2, 2, 2));
        assert_eq!(now().steps, ["Read the code", "Fix the login"]);

        progress.begin("chat", 9);
        assert_eq!(now().run.began, 9);
        assert_eq!((now().run.steps, now().run.files), (0, 0));
    }
}
