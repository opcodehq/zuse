//! What backs up a finished turn, read from its own transcript: the commands
//! and tests it ran, how they ended, and the images it captured. The agent is
//! never asked, so an agent that says "all tests pass" without running any
//! still gets "No tests or commands ran".
//!
//! Nothing is stored. A turn's evidence is derived when a client shows it, so
//! turns from before this existed have it too.

use std::collections::BTreeSet;
use std::path::Path;

use zuse_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use zuse_protocol::ToolCall;
use zuse_protocol::review_order::FileGroup;
use zuse_protocol::turn_evidence::{
    EvidenceImage, EvidenceKind, EvidenceOutcome, EvidenceRun, EvidenceStatus,
    MAX_EVIDENCE_ENTRIES, RESULT_IMAGE, TestCounts, TurnEvidence, TurnEvidenceParams,
    generates_images,
};

use crate::EngineError;
use crate::doc_host::DocHost;

mod commands;
mod counts;

use commands::{Purpose, Shape, Verdict};

/// Output past this is not read; a run's summary may then be missed, and the
/// run keeps its status alone.
const MAX_OUTPUT_BYTES: usize = 512 * 1024;
const MAX_IMAGES: usize = 24;
const MAX_SUBAGENT_DEPTH: usize = 3;

/// Evidence for the named finished turns. Turns with nothing to show are left
/// out. `in_flight` is whether the chat's agent is still on a turn. Reads the
/// local store, so call it off the async runtime.
pub(crate) fn for_entries(
    host: &DocHost,
    params: &TurnEvidenceParams,
    cwd: Option<&str>,
    in_flight: bool,
) -> Result<Vec<TurnEvidence>, EngineError> {
    let handle = host.open(&params.chat_id)?;
    let entries = handle.watch_messages().borrow().entries.clone();
    let sources = Stored {
        host,
        chat_id: &params.chat_id,
        cwd: cwd.map(Path::new),
    };
    Ok(params
        .entry_ids
        .iter()
        .take(MAX_EVIDENCE_ENTRIES)
        .filter_map(|id| derive(&turn_ending_at(&entries, id, in_flight)?, &sources))
        .collect())
}

/// What a transcript refers to without holding it.
trait Sources {
    fn output(&self, reference: &str) -> Option<String>;
    /// A finished subagent's transcript.
    fn subagent(&self, id: &str) -> Option<Vec<SessionMessageEntry>>;
    /// An image file in the chat's folder last written between two times.
    fn image_written(&self, path: &str, from: i64, to: i64) -> Option<EvidenceImage>;
}

struct Stored<'a> {
    host: &'a DocHost,
    chat_id: &'a str,
    cwd: Option<&'a Path>,
}

impl Stored<'_> {
    fn read(&self, reference: &str, limit: usize) -> Option<String> {
        let mut text = String::new();
        while text.len() < limit {
            let page = self
                .host
                .read_local_tool_blob_page(reference, text.len(), 64 * 1024)
                .ok()??;
            text.push_str(&page.text);
            if page.done || page.text.is_empty() {
                break;
            }
        }
        Some(text)
    }
}

impl Sources for Stored<'_> {
    fn output(&self, reference: &str) -> Option<String> {
        self.read(reference, MAX_OUTPUT_BYTES)
    }

    fn subagent(&self, id: &str) -> Option<Vec<SessionMessageEntry>> {
        let text = self.read(&format!("{}/{id}", self.chat_id), usize::MAX)?;
        serde_json::from_str(&text).ok()
    }

    fn image_written(&self, path: &str, from: i64, to: i64) -> Option<EvidenceImage> {
        let mime_type = image_type(path)?;
        let cwd = self.cwd?;
        let full = cwd.join(path);
        // Only the chat's own folder is readable by clients.
        if !full.starts_with(cwd) || full.components().any(|c| c.as_os_str() == "..") {
            return None;
        }
        let written = std::fs::metadata(&full).ok()?.modified().ok()?;
        let written = chrono::DateTime::<chrono::Utc>::from(written).timestamp_millis();
        (from..=to).contains(&written).then(|| EvidenceImage {
            id: String::new(),
            name: full
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: full.to_string_lossy().into_owned(),
            mime_type: mime_type.into(),
            capture: true,
        })
    }
}

fn image_type(path: &str) -> Option<&'static str> {
    let extension = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => return None,
    })
}

/// The finished turn whose last reply is `id`. A message sent while the agent
/// works splits its reply in two; both halves are one turn, reported under
/// the second.
fn turn_ending_at<'a>(
    entries: &'a [SessionMessageEntry],
    id: &str,
    in_flight: bool,
) -> Option<Vec<&'a SessionMessageEntry>> {
    let end = entries.iter().rposition(|entry| entry.id == id)?;
    let last = &entries[end];
    if last.role != MessageRole::Assistant
        || matches!(last.status, None | Some(MessageStatus::Streaming))
    {
        return None;
    }
    if continues(entries, end, in_flight) {
        return None;
    }
    let mut turn = vec![last];
    let mut at = end;
    while let Some(previous) = entries[..at]
        .iter()
        .rposition(|entry| entry.role == MessageRole::Assistant)
    {
        if !continues(entries, previous, in_flight) {
            break;
        }
        turn.push(&entries[previous]);
        at = previous;
    }
    turn.reverse();
    Some(turn)
}

/// Whether the reply at `ix` went on, or is about to, after a message sent
/// while it ran. The second half has no entry until it says something.
fn continues(entries: &[SessionMessageEntry], ix: usize, in_flight: bool) -> bool {
    let reply = &entries[ix];
    let (Some(MessageStatus::Complete), Some(worked)) = (reply.status, reply.duration_ms) else {
        return false;
    };
    let rest = &entries[ix + 1..];
    rest.first().is_some_and(|next| {
        next.role == MessageRole::User
            && next.created_at < reply.created_at + worked
            // A message from another service is dated when it was queued.
            && !next
                .parts
                .iter()
                .any(|part| matches!(part, MessagePart::MessageSource { .. }))
    }) && rest
        .iter()
        .find(|entry| entry.role != MessageRole::User)
        .map_or(in_flight, |next| next.role == MessageRole::Assistant)
}

struct Run {
    shape: Shape,
    /// Where in the turn it ran.
    at: usize,
    run: EvidenceRun,
}

#[derive(Default)]
struct Collected {
    /// Tool calls seen so far, in order.
    clock: usize,
    runs: Vec<Run>,
    lookups: u32,
    changed: BTreeSet<String>,
    last_code_edit: Option<usize>,
    images: Vec<EvidenceImage>,
    /// Reading an earlier half of the turn.
    shown_above: bool,
    /// Something ran whose commands can't be read here.
    unread: bool,
}

fn derive(turn: &[&SessionMessageEntry], sources: &dyn Sources) -> Option<TurnEvidence> {
    let last = turn.last()?;
    let mut found = Collected::default();
    for entry in turn {
        // The first half of a turn keeps its own screenshots under it.
        found.shown_above = entry.id != last.id;
        found.collect(entry, sources, 0);
    }
    found.finish(&last.id)
}

impl Collected {
    fn collect(&mut self, entry: &SessionMessageEntry, sources: &dyn Sources, depth: usize) {
        for part in &entry.parts {
            match part {
                MessagePart::Tool { .. } => self.tool(entry, part, sources, depth),
                MessagePart::Image {
                    id,
                    path,
                    name,
                    mime_type,
                } => {
                    let tool = entry.parts.iter().find_map(|tool| match tool {
                        MessagePart::Tool { id: tool, call, .. }
                            if id
                                .strip_prefix(tool.as_str())
                                .is_some_and(|rest| rest.starts_with(":image")) =>
                        {
                            Some(call)
                        }
                        _ => None,
                    });
                    let result = id.contains(RESULT_IMAGE);
                    if result && depth == 0 && self.shown_above {
                        continue;
                    }
                    let capture = result || tool.is_some_and(|call| !generates_images(call));
                    self.image(EvidenceImage {
                        id: id.clone(),
                        path: path.clone(),
                        // A capture's stored name says nothing; clients call it a screenshot.
                        name: if capture { String::new() } else { name.clone() },
                        mime_type: mime_type.clone(),
                        capture,
                    });
                }
                _ => {}
            }
        }
    }

    fn image(&mut self, image: EvidenceImage) {
        if self.images.len() < MAX_IMAGES && !self.images.iter().any(|seen| seen.path == image.path)
        {
            self.images.push(image);
        }
    }

    fn tool(
        &mut self,
        entry: &SessionMessageEntry,
        part: &MessagePart,
        sources: &dyn Sources,
        depth: usize,
    ) {
        let MessagePart::Tool {
            id,
            call,
            is_error,
            resolved,
            output,
            output_ref,
            output_bytes,
            diff,
            diff_stats,
            subagent_ref,
            ..
        } = part
        else {
            return;
        };
        self.clock += 1;
        let worked = *resolved && !*is_error;
        if worked {
            let edited = match call {
                ToolCall::WriteFile { path, .. } | ToolCall::EditFile { path, .. } => Some(path),
                ToolCall::ApplyPatch { path } => path.as_ref(),
                _ => None,
            };
            let paths = edited
                .into_iter()
                .chain(diff.iter().map(|diff| &diff.path))
                .chain(diff_stats.iter().flatten().map(|stat| &stat.path));
            for path in paths {
                if crate::review_order::group_of(path) != FileGroup::Documentation {
                    self.last_code_edit = Some(self.clock);
                }
                self.changed.insert(path.clone());
            }
        }
        match call {
            ToolCall::Exec { command } => {
                let shape = commands::shape(command);
                if shape.purpose == Purpose::Lookup {
                    self.lookups += 1;
                    return;
                }
                let text = output_ref
                    .as_deref()
                    .and_then(|reference| sources.output(reference))
                    .or_else(|| output.clone())
                    .unwrap_or_default();
                let result = Outcome::read(&text);
                let tests = result
                    .tests
                    .filter(|tests| shape.purpose == Purpose::Tests || !tests.is_empty());
                let kind = if shape.purpose == Purpose::Tests || tests.is_some() {
                    EvidenceKind::Tests
                } else {
                    EvidenceKind::Command
                };
                let status = if !resolved {
                    EvidenceStatus::Unfinished
                } else if result.background {
                    EvidenceStatus::Background
                } else if *is_error
                    || result.exit_code.is_some_and(|code| code != 0)
                    // A pipe hides the runner's own exit status.
                    || tests.is_some_and(|tests| tests.failed > 0)
                {
                    EvidenceStatus::Failed
                } else if match shape.verdict {
                    Verdict::Shown => false,
                    Verdict::Printed => tests.is_none() || counts::reports_failure(&text),
                    Verdict::Cut => true,
                } {
                    EvidenceStatus::Unknown
                } else {
                    EvidenceStatus::Passed
                };
                self.runs.push(Run {
                    shape,
                    at: self.clock,
                    run: EvidenceRun {
                        id: id.clone(),
                        command: command.clone(),
                        kind,
                        status,
                        exit_code: result.exit_code,
                        tests,
                        attempts: 1,
                        output: output.clone(),
                        output_ref: output_ref.clone(),
                        output_bytes: *output_bytes,
                    },
                });
            }
            ToolCall::ReadFile { path } if worked => {
                // The agent took a screenshot to a file and looked at it.
                let end = entry
                    .duration_ms
                    .map_or(entry.created_at, |worked| entry.created_at + worked);
                if let Some(mut image) = sources.image_written(path, entry.created_at, end) {
                    image.id = format!("{id}:file");
                    self.image(image);
                }
            }
            _ if call.is_subagent_spawn() => {
                let entries = subagent_ref
                    .as_deref()
                    .filter(|_| depth < MAX_SUBAGENT_DEPTH)
                    .and_then(|id| sources.subagent(id));
                match entries {
                    Some(entries) => {
                        for entry in &entries {
                            self.collect(entry, sources, depth + 1);
                        }
                    }
                    None => self.unread = true,
                }
            }
            _ if runs_elsewhere(call) => self.unread = true,
            _ => {}
        }
    }

    fn finish(self, entry_id: &str) -> Option<TurnEvidence> {
        let Self {
            runs: collected,
            lookups,
            changed,
            last_code_edit,
            images,
            unread,
            ..
        } = self;
        let mut current: Vec<Run> = Vec::new();
        for mut run in collected {
            let finished = matches!(
                run.run.status,
                EvidenceStatus::Passed | EvidenceStatus::Failed
            );
            // A run that says nothing can't take back an earlier failure.
            let says_nothing = run.run.status == EvidenceStatus::Unknown || ran_nothing(&run.run);
            if finished || says_nothing {
                current.retain(|earlier| {
                    let covered = run.shape.covers(&earlier.shape)
                        && !(says_nothing && earlier.run.status == EvidenceStatus::Failed);
                    if covered {
                        run.run.attempts += earlier.run.attempts;
                    }
                    !covered
                });
            }
            current.push(run);
        }
        // Tests first; the sort keeps each kind in the order it ran.
        current.sort_by_key(|run| run.run.kind != EvidenceKind::Tests);

        let tests = || {
            current
                .iter()
                .filter(|run| run.run.kind == EvidenceKind::Tests)
        };
        let has = |status| tests().any(|run| run.run.status == status);
        let outcome = if has(EvidenceStatus::Failed) {
            EvidenceOutcome::TestsFailed
        } else if has(EvidenceStatus::Unfinished) || has(EvidenceStatus::Background) {
            EvidenceOutcome::TestsUnfinished
        } else if has(EvidenceStatus::Unknown) {
            EvidenceOutcome::TestsUnknown
        } else if tests().any(|run| !ran_nothing(&run.run)) {
            EvidenceOutcome::TestsPassed
        } else if tests().next().is_some() {
            EvidenceOutcome::NoTests
        } else if unread {
            EvidenceOutcome::Unknown
        } else if changed.is_empty() {
            if current.is_empty() {
                EvidenceOutcome::ImagesOnly
            } else {
                EvidenceOutcome::CommandsOnly
            }
        } else if current.is_empty() && lookups == 0 {
            EvidenceOutcome::NothingRan
        } else {
            EvidenceOutcome::NoTests
        };
        // Pictures the agent was asked for already show in its reply, so on
        // their own they need no evidence.
        let nothing_to_say = matches!(
            outcome,
            EvidenceOutcome::ImagesOnly | EvidenceOutcome::Unknown
        ) && current.is_empty()
            && !images.iter().any(|image| image.capture);
        if nothing_to_say {
            return None;
        }

        let mut counted = TestCounts::default();
        for counts in tests().filter_map(|run| run.run.tests) {
            counted.add(counts);
        }
        let last_test = tests()
            .filter(|run| !ran_nothing(&run.run))
            .map(|run| run.at)
            .max();
        let edited_after_tests = last_code_edit
            .zip(last_test)
            .is_some_and(|(edit, test)| edit > test);
        Some(TurnEvidence {
            entry_id: entry_id.to_owned(),
            outcome,
            tests: (!counted.is_empty()).then_some(counted),
            edited_after_tests,
            runs: current.into_iter().map(|run| run.run).collect(),
            lookups,
            changed_files: changed.len() as u32,
            images,
        })
    }
}

/// Tools that run commands this transcript doesn't record as commands. A turn
/// that used one can't be said to have run nothing.
fn runs_elsewhere(call: &ToolCall) -> bool {
    let name = match call {
        _ if call.is_workflow_run() => return true,
        ToolCall::Mcp { tool, .. } => tool,
        ToolCall::Unknown { name, .. } => name,
        _ => return false,
    };
    let name = name.to_ascii_lowercase();
    [
        "run_", "exec", "shell", "bash", "terminal", "command", "test",
    ]
    .iter()
    .any(|word| name.contains(word))
        && !name.contains("intern_")
}

/// A test command that reported no test passing or failing.
fn ran_nothing(run: &EvidenceRun) -> bool {
    run.status == EvidenceStatus::Passed
        && run
            .tests
            .is_some_and(|tests| tests.passed == 0 && tests.failed == 0)
}

/// What a command's output says about how it ended.
struct Outcome {
    exit_code: Option<i32>,
    background: bool,
    tests: Option<TestCounts>,
}

impl Outcome {
    fn read(text: &str) -> Self {
        // The native harness reports a process as JSON.
        if text.starts_with('{')
            && let Ok(serde_json::Value::Object(value)) = serde_json::from_str(text)
        {
            let nested = value.get("process").and_then(|process| process.as_object());
            let find = |keys: [&str; 2]| {
                keys.iter()
                    .find_map(|key| value.get(*key).or_else(|| nested?.get(*key)))
            };
            let exit_code = find(["exitCode", "exit_code"])
                .and_then(serde_json::Value::as_i64)
                .and_then(|code| code.try_into().ok());
            let output = ["output", "text", "stdout"]
                .iter()
                .find_map(|key| value.get(*key)?.as_str())
                .unwrap_or_default();
            return Self {
                exit_code,
                background: find(["status", "state"])
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|status| matches!(status, "running" | "starting")),
                tests: counts::read(output),
            };
        }
        Self {
            exit_code: exit_code(text),
            background: text.starts_with("Command running in background with ID")
                || text.starts_with("Command was manually backgrounded"),
            tests: counts::read(text),
        }
    }
}

/// The exit code an agent CLI writes around a command's output, on the first
/// or last line. Codes inside the output belong to other programs.
fn exit_code(text: &str) -> Option<i32> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next()?;
    let last = lines.next_back();
    let after = |line: &str, prefix: &str| {
        let lower = line.to_ascii_lowercase();
        lower
            .strip_prefix(prefix)?
            .trim_end_matches([']', '.'])
            .trim()
            .parse()
            .ok()
    };
    after(first, "exit code ")
        .or_else(|| after(first, "exit code: "))
        .or_else(|| {
            [first].into_iter().chain(last).find_map(|line| {
                [
                    "command exited with code ",
                    "process exited with code ",
                    "[exit code: ",
                ]
                .iter()
                .find_map(|prefix| after(line, prefix))
            })
        })
}

#[cfg(test)]
mod tests;
