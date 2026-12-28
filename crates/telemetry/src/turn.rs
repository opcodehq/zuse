//! One turn of an agent as a trace: the turn is the root span, its tool calls
//! are the children, and a sub-agent's calls hang below the call that started
//! it. The same measurements go out as metrics.
//!
//! Names follow OpenTelemetry's conventions for generative AI; what they have
//! no name for starts with `zuse.`. A chat's id is on spans only: as a metric
//! label it would make one series per chat.
use crate::export::Export;
use opentelemetry::{
    Array, Context, KeyValue, StringValue, Value,
    trace::{SpanKind, Status, TraceContextExt, Tracer},
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use zuse_protocol::{AgentEvent, DoneStatus, HarnessId, ToolCall, failure_class::FailureClass};

/// What a turn is, when it starts.
pub struct Started<'a> {
    pub chat: &'a str,
    pub harness: HarnessId,
    pub model: Option<&'a str>,
    /// How long its message waited before this.
    pub queued: Option<Duration>,
    /// A side chat's turn, which another agent asked for.
    pub nested: bool,
}

/// Watches a turn. Does nothing when export is off.
#[derive(Default)]
pub struct Turn(Option<Box<Live>>);

struct Live {
    export: Arc<Export>,
    span: Context,
    harness: HarnessId,
    model: Option<String>,
    nested: bool,
    started: Instant,
    tools: HashMap<String, Tool>,
    /// The agent's own calls and questions that are open: the model waits for
    /// them.
    holding: HashSet<String>,
    /// Since when the model is the one at work, and for how long it was.
    thinking: Option<Instant>,
    thought: Duration,
}

struct Tool {
    span: Context,
    name: Cow<'static, str>,
    kind: Option<&'static str>,
    started: Instant,
    open: bool,
}

impl Turn {
    pub(crate) fn start(export: Option<Arc<Export>>, turn: Started) -> Self {
        let Some(export) = export else {
            return Self::default();
        };
        let agent = String::from(turn.harness);
        let mut attributes = vec![
            KeyValue::new("gen_ai.operation.name", "invoke_agent"),
            KeyValue::new("gen_ai.agent.name", agent.clone()),
            KeyValue::new("gen_ai.conversation.id", turn.chat.to_owned()),
        ];
        attributes.extend(root(turn.nested));
        if let Some(queued) = turn.queued {
            attributes.push(KeyValue::new(
                "zuse.turn.queue.duration",
                queued.as_secs_f64(),
            ));
            if let Some(instruments) = &export.instruments {
                instruments.queue.record(
                    queued.as_secs_f64(),
                    &[KeyValue::new("gen_ai.agent.name", agent.clone())],
                );
            }
        }
        let span = span(
            &export,
            format!("invoke_agent {agent}"),
            attributes,
            &Context::new(),
        );
        let now = Instant::now();
        Self(Some(Box::new(Live {
            export,
            span,
            harness: turn.harness,
            model: turn.model.map(str::to_owned),
            nested: turn.nested,
            started: now,
            tools: HashMap::new(),
            holding: HashSet::new(),
            thinking: Some(now),
            thought: Duration::ZERO,
        })))
    }

    pub fn observe(&mut self, event: &AgentEvent) {
        let Some(live) = &mut self.0 else { return };
        match event {
            AgentEvent::SessionStarted { model, .. } if !model.is_empty() => {
                live.model = Some(model.clone());
            }
            AgentEvent::ToolCall { id, call } => {
                live.open(None, id, call);
                live.hold(id);
            }
            AgentEvent::ToolResult { id, is_error, .. } => {
                live.close(id, *is_error);
                live.release(id);
            }
            AgentEvent::InputRequested { request_id, .. } => live.hold(request_id),
            AgentEvent::InputResolved { request_id, .. } => live.release(request_id),
            AgentEvent::Subagent {
                parent_tool_use_id: parent,
                event,
            } => match event.as_ref() {
                AgentEvent::ToolCall { id, call } => live.open(Some(parent), id, call),
                AgentEvent::ToolResult { id, is_error, .. } => live.close(id, *is_error),
                _ => {}
            },
            _ => {}
        }
    }

    /// Ends the turn. `error` is only sorted into a class; its text stays here.
    pub fn finish(&mut self, status: DoneStatus, error: Option<&str>) {
        let Some(live) = self.0.take() else { return };
        let failure = match status {
            DoneStatus::Completed => None,
            DoneStatus::Interrupted => Some("interrupted"),
            DoneStatus::Errored => Some(
                error
                    .map_or(FailureClass::Unknown, FailureClass::classify)
                    .as_str(),
            ),
        };
        live.finish(status, failure);
    }
}

impl Live {
    fn open(&mut self, parent: Option<&str>, id: &str, call: &ToolCall) {
        // Agents repeat a call to say more about it.
        if self.tools.contains_key(id) {
            return;
        }
        let name = tool_name(self.harness, call);
        let kind = match call {
            ToolCall::Mcp { .. } => Some("extension"),
            _ => None,
        };
        let mut attributes = vec![
            KeyValue::new("gen_ai.operation.name", "execute_tool"),
            KeyValue::new("gen_ai.agent.name", String::from(self.harness)),
            KeyValue::new("gen_ai.tool.name", name.clone()),
        ];
        attributes.extend(kind.map(|kind| KeyValue::new("gen_ai.tool.type", kind)));
        let parent = parent
            .and_then(|parent| self.tools.get(parent))
            .map_or(&self.span, |parent| &parent.span);
        let span = span(
            &self.export,
            format!("execute_tool {name}"),
            attributes,
            parent,
        );
        self.tools.insert(
            id.to_owned(),
            Tool {
                span,
                name,
                kind,
                started: Instant::now(),
                open: true,
            },
        );
    }

    fn close(&mut self, id: &str, failed: bool) {
        let Some(tool) = self.tools.get_mut(id).filter(|tool| tool.open) else {
            return;
        };
        tool.open = false;
        let failure = failed.then(|| KeyValue::new("error.type", "tool_error"));
        end(&tool.span, failure.clone());
        if let Some(instruments) = &self.export.instruments {
            let mut labels = vec![
                KeyValue::new("gen_ai.agent.name", String::from(self.harness)),
                KeyValue::new("gen_ai.tool.name", tool.name.clone()),
            ];
            labels.extend(
                tool.kind
                    .map(|kind| KeyValue::new("gen_ai.tool.type", kind)),
            );
            labels.extend(failure);
            instruments
                .tool
                .record(tool.started.elapsed().as_secs_f64(), &labels);
        }
    }

    fn hold(&mut self, id: &str) {
        self.holding.insert(id.to_owned());
        if let Some(since) = self.thinking.take() {
            self.thought += since.elapsed();
        }
    }

    fn release(&mut self, id: &str) {
        self.holding.remove(id);
        if self.holding.is_empty() && self.thinking.is_none() {
            self.thinking = Some(Instant::now());
        }
    }

    fn finish(mut self, status: DoneStatus, failure: Option<&'static str>) {
        if let Some(since) = self.thinking.take() {
            self.thought += since.elapsed();
        }
        let failure = failure.map(|failure| KeyValue::new("error.type", failure));
        // The turn ended under them, so nothing says how they went.
        for tool in self.tools.values().filter(|tool| tool.open) {
            end(&tool.span, None);
        }
        let model = self
            .model
            .take()
            .map(|model| KeyValue::new("gen_ai.request.model", model));
        let root_span = self.span.span();
        root_span.set_attribute(KeyValue::new(
            "zuse.turn.model.duration",
            self.thought.as_secs_f64(),
        ));
        root_span.set_attribute(KeyValue::new(
            "zuse.turn.tool_calls",
            self.tools.len() as i64,
        ));
        root_span.set_attributes(model.clone());
        if status != DoneStatus::Interrupted {
            let reason = if failure.is_some() { "error" } else { "stop" };
            root_span.set_attribute(KeyValue::new(
                "gen_ai.response.finish_reasons",
                Value::Array(Array::String(vec![StringValue::from(reason)])),
            ));
        }
        end(&self.span, failure.clone());
        let Some(instruments) = &self.export.instruments else {
            return;
        };
        let mut labels = vec![
            KeyValue::new("gen_ai.operation.name", "invoke_agent"),
            KeyValue::new("gen_ai.agent.name", String::from(self.harness)),
        ];
        labels.extend(root(self.nested));
        labels.extend(model);
        labels.extend(failure);
        instruments
            .turn
            .record(self.started.elapsed().as_secs_f64(), &labels);
        instruments
            .turn_tools
            .record(self.tools.len() as u64, &labels);
        instruments
            .model
            .record(self.thought.as_secs_f64(), &labels);
    }
}

fn root(nested: bool) -> Option<KeyValue> {
    (!nested).then(|| KeyValue::new("gen_ai.agent.invocation.root", true))
}

fn span(export: &Export, name: String, attributes: Vec<KeyValue>, parent: &Context) -> Context {
    match &export.tracer {
        Some(tracer) => parent.with_span(
            tracer
                .span_builder(name)
                .with_kind(SpanKind::Internal)
                .with_attributes(attributes)
                .start_with_context(tracer, parent),
        ),
        None => Context::new(),
    }
}

fn end(span: &Context, failure: Option<KeyValue>) {
    let span = span.span();
    if let Some(failure) = failure {
        span.set_status(Status::error(""));
        span.set_attribute(failure);
    }
    span.end();
}

/// The tool's name and nothing about the call. Some agents give a title
/// ("Read notes.md") where others give a name, so only the latter's is used.
fn tool_name(harness: HarnessId, call: &ToolCall) -> Cow<'static, str> {
    if call.is_subagent_spawn() {
        return "agent".into();
    }
    let given = match call {
        ToolCall::Exec { .. } => return "shell".into(),
        ToolCall::ReadFile { .. } => return "read_file".into(),
        ToolCall::WriteFile { .. } => return "write_file".into(),
        ToolCall::EditFile { .. } => return "edit_file".into(),
        ToolCall::ApplyPatch { .. } => return "apply_patch".into(),
        ToolCall::Search { .. } => return "search".into(),
        ToolCall::Glob { .. } => return "find_files".into(),
        ToolCall::WebFetch { .. } => return "web_fetch".into(),
        ToolCall::WebSearch { .. } => return "web_search".into(),
        ToolCall::Todo { .. } => return "todo".into(),
        ToolCall::Mcp { tool, .. } => tool,
        ToolCall::Unknown { name, .. }
            if matches!(
                harness,
                HarnessId::Zuse
                    | HarnessId::ClaudeCode
                    | HarnessId::Codex
                    | HarnessId::Opencode
                    | HarnessId::Pi
            ) =>
        {
            name
        }
        ToolCall::Unknown { .. } => return "other".into(),
    };
    let is_name = given.len() <= 64
        && given.starts_with(|first: char| first.is_ascii_alphabetic())
        && given
            .chars()
            .all(|next| next.is_ascii_alphanumeric() || matches!(next, '_' | '-'));
    if is_name {
        given.clone().into()
    } else {
        "other".into()
    }
}
