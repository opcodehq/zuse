//! antigravity's localharness hands background-task wakeups to the model as
//! `<SYSTEM_MESSAGE>\n[Message] timestamp=… sender=… priority=… content=…\n</SYSTEM_MESSAGE>`
//! context. the acp bridge never forwards those steps, but the model sometimes
//! parrots the whole block back as its own reply text (verified against
//! agy_acp_server 1.1.1), which would otherwise land verbatim in the chat.

use futures::StreamExt;
use futures::stream::{self, BoxStream};
use zuse_protocol::AgentEvent;

use crate::HarnessError;

const OPEN_TAG: &str = "<SYSTEM_MESSAGE>";
const CLOSE_TAG: &str = "</SYSTEM_MESSAGE>";
// only wakeup-shaped blocks are stripped, so a reply that merely mentions the
// tag (e.g. explaining it inside backticks) streams through untouched.
const WAKEUP_MARKER: &str = "[Message]";

/// streaming stripper for one delta channel: blocks and their tags can be split
/// across arbitrary chunk boundaries, so a possible tag prefix is held back
/// until the next chunk decides it.
#[derive(Default)]
struct EchoStrip {
    pending: String,
    inside_block: bool,
}

impl EchoStrip {
    fn push(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        let mut visible = String::new();
        loop {
            if self.inside_block {
                match self.pending.find(CLOSE_TAG) {
                    Some(start) => {
                        self.pending.drain(..start + CLOSE_TAG.len());
                        self.inside_block = false;
                    }
                    None => {
                        let keep = partial_tag_suffix(&self.pending, CLOSE_TAG);
                        self.pending.drain(..self.pending.len() - keep);
                        return visible;
                    }
                }
                continue;
            }
            let Some(start) = self.pending.find(OPEN_TAG) else {
                let keep = partial_tag_suffix(&self.pending, OPEN_TAG);
                visible.extend(self.pending.drain(..self.pending.len() - keep));
                return visible;
            };
            visible.extend(self.pending.drain(..start));
            let body = self.pending[OPEN_TAG.len()..].trim_start();
            if body.starts_with(WAKEUP_MARKER) {
                self.inside_block = true;
                self.pending.drain(..OPEN_TAG.len());
            } else if WAKEUP_MARKER.starts_with(body) {
                return visible;
            } else {
                visible.extend(self.pending.drain(..OPEN_TAG.len()));
            }
        }
    }

    /// an unterminated block is dropped: its content is the echoed wakeup, not
    /// reply prose.
    fn finish(&mut self) -> String {
        let inside_block = std::mem::take(&mut self.inside_block);
        let pending = std::mem::take(&mut self.pending);
        if inside_block { String::new() } else { pending }
    }
}

/// length of the longest proper prefix of `tag` that `text` ends with. tags are
/// ascii, so the split point is always a char boundary.
fn partial_tag_suffix(text: &str, tag: &str) -> usize {
    (1..tag.len())
        .rev()
        .find(|&len| text.ends_with(&tag[..len]))
        .unwrap_or(0)
}

#[derive(Default)]
pub(crate) struct SystemMessageEchoFilter {
    text: EchoStrip,
    reasoning: EchoStrip,
}

impl SystemMessageEchoFilter {
    /// metadata and tool updates can interleave with chunks of the same
    /// message, so only message boundaries reset the filters.
    pub(crate) fn apply(&mut self, event: AgentEvent) -> Vec<AgentEvent> {
        match event {
            AgentEvent::TextDelta { text } => text_delta(self.text.push(&text)),
            AgentEvent::ReasoningDelta { text } => reasoning_delta(self.reasoning.push(&text)),
            boundary @ (AgentEvent::SessionStarted { .. }
            | AgentEvent::AssistantMessageCompleted { .. }
            | AgentEvent::Steered { .. }
            | AgentEvent::SteerBoundary { .. }
            | AgentEvent::UserMessage { .. }
            | AgentEvent::Done { .. }) => {
                let mut events = self.finish();
                events.push(boundary);
                events
            }
            event => vec![event],
        }
    }

    pub(crate) fn finish(&mut self) -> Vec<AgentEvent> {
        let mut events = reasoning_delta(self.reasoning.finish());
        events.extend(text_delta(self.text.finish()));
        events
    }
}

fn text_delta(text: String) -> Vec<AgentEvent> {
    if text.is_empty() {
        Vec::new()
    } else {
        vec![AgentEvent::TextDelta { text }]
    }
}

fn reasoning_delta(text: String) -> Vec<AgentEvent> {
    if text.is_empty() {
        Vec::new()
    } else {
        vec![AgentEvent::ReasoningDelta { text }]
    }
}

pub(crate) fn strip_system_message_echoes(
    events: BoxStream<'static, Result<AgentEvent, HarnessError>>,
) -> BoxStream<'static, Result<AgentEvent, HarnessError>> {
    let mut filter = SystemMessageEchoFilter::default();
    events
        .map(Some)
        .chain(stream::once(async { None }))
        .flat_map(move |item| {
            let filtered: Vec<Result<AgentEvent, HarnessError>> = match item {
                Some(Ok(event)) => filter.apply(event).into_iter().map(Ok).collect(),
                Some(Err(error)) => filter
                    .finish()
                    .into_iter()
                    .map(Ok)
                    .chain([Err(error)])
                    .collect(),
                None => filter.finish().into_iter().map(Ok).collect(),
            };
            stream::iter(filtered)
        })
        .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAKEUP: &str = "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-09-18T10:07:35Z \
        sender=1420b5b8/task-156 priority=MESSAGE_PRIORITY_HIGH content=Task id \
        \"1420b5b8/task-156\" finished with result:\n\nThe command exited with code 0. \
        Output: Compiling echo v0.1.0\n\nLog: file:///tmp/task-156.log\n</SYSTEM_MESSAGE>";

    fn stream_text(chunks: &[&str]) -> String {
        let mut strip = EchoStrip::default();
        let mut visible: String = chunks.iter().map(|chunk| strip.push(chunk)).collect();
        visible.push_str(&strip.finish());
        visible
    }

    fn every_split(text: &str) -> impl Iterator<Item = (&str, &str)> {
        (0..=text.len())
            .filter(|&at| text.is_char_boundary(at))
            .map(|at| text.split_at(at))
    }

    #[test]
    fn strips_a_block_split_at_every_position() {
        let reply = format!("before {WAKEUP} after");
        for (head, tail) in every_split(&reply) {
            assert_eq!(
                stream_text(&[head, tail]),
                "before  after",
                "split at {head:?}"
            );
        }
    }
}
