//! Views from MCP servers in the conversation. A page runs while its row is
//! near the viewport, or while it fills the window.
use super::*;
use crate::mcp_app::{McpApp, McpAppEvent, Part};
use gpui::App;

/// The view's row, below its tool call.
pub(super) fn row(entry: &SessionMessageEntry, part: &MessagePart) -> Option<Row> {
    let MessagePart::McpApp {
        id,
        tool_id,
        title,
        server,
    } = part
    else {
        return None;
    };
    let result = entry.parts.iter().find_map(|part| match part {
        MessagePart::Tool {
            id,
            output,
            output_ref,
            ..
        } if id == tool_id => Some((output.as_deref(), output_ref.clone())),
        _ => None,
    });
    let (output, output_ref) = result.unwrap_or_default();
    let (lines, truncated_by) = match tool_detail(output, None, None) {
        Some(ToolDetail::Output {
            lines,
            truncated_by,
        }) => (lines, truncated_by),
        _ => Default::default(),
    };
    let part = Part {
        id: id.clone(),
        title: single_line(title).into(),
        server: single_line(server).into(),
        output: lines,
        truncated_by,
        output_ref: output_ref.map(SharedString::from),
    };
    Some(Row {
        id: format!("{}#{id}", entry.id).into(),
        version: fnv1a(format!("{part:?}").as_bytes()),
        turn_start: false,
        entry_id: entry.id.clone().into(),
        timestamp: None,
        copy_text: None,
        compact_fold: None,
        kind: RowKind::McpApp(part),
    })
}

#[derive(Default)]
pub(super) struct McpApps {
    views: HashMap<SharedString, Entity<McpApp>>,
    /// Kept for views that were let go, so they come back at the same height.
    heights: HashMap<SharedString, f32>,
}

impl McpApps {
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.views.len()
    }

    pub fn set_hidden(&self, hidden: bool, cx: &mut App) {
        for view in self.views.values() {
            view.update(cx, |view, cx| view.set_hidden(hidden, cx));
        }
    }

    pub fn clear(&mut self, cx: &mut App) {
        for (_, view) in self.views.drain() {
            view.update(cx, |view, cx| view.close(cx));
        }
    }

    /// Let go of the views whose rows are far away.
    pub fn retain(&mut self, near: &HashSet<SharedString>, cx: &mut App) {
        self.views.retain(|id, view| {
            let keep = near.contains(id) || view.read(cx).is_full_screen();
            if !keep {
                view.update(cx, |view, cx| view.close(cx));
            }
            keep
        });
    }

    /// Answers a view that asked for a message; `false` when `row` isn't one.
    pub fn message_sent(&self, row: &SharedString, sent: bool, cx: &mut App) -> bool {
        let Some(view) = self.views.get(row) else {
            return false;
        };
        view.update(cx, |view, _| view.message_sent(sent));
        true
    }

    pub fn render_full_screen(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let view = self
            .views
            .values()
            .find(|view| view.read(cx).is_full_screen())?;
        Some(view.update(cx, |view, cx| view.render_full_screen(window, cx)))
    }
}

impl Transcript {
    pub(super) fn render_mcp_app(
        &mut self,
        row: &SharedString,
        part: &Part,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(chat) = self.chat_id.clone() else {
            return gpui::Empty.into_any_element();
        };
        if self.embedded_pages_hidden {
            let height = self
                .mcp_apps
                .views
                .get(row)
                .map(|view| view.read(cx).height())
                .or_else(|| self.mcp_apps.heights.get(row).copied())
                .unwrap_or(crate::mcp_app::DEFAULT_HEIGHT);
            return div().w_full().h(px(height)).into_any_element();
        }
        let view = match self.mcp_apps.views.get(row) {
            Some(view) => view.clone(),
            None => {
                let (state, height) = (self.state.clone(), self.mcp_apps.heights.get(row).copied());
                let view = cx.new(|cx| McpApp::new(part.clone(), chat, height, state, cx));
                let id = row.clone();
                cx.subscribe(&view, move |this, view, event, cx| {
                    this.on_mcp_app(&id, &view, event, cx)
                })
                .detach();
                self.mcp_apps.views.insert(row.clone(), view.clone());
                view
            }
        };
        let mut part = part.clone();
        if let Some(whole) = part
            .output_ref
            .clone()
            .filter(|_| view.read(cx).has_failed())
        {
            match self.blob_details.get(&whole) {
                Some(BlobFetch::Ready(detail)) => {
                    if let ToolDetail::Output {
                        lines,
                        truncated_by,
                    } = &**detail
                    {
                        (part.output, part.truncated_by) = (lines.clone(), *truncated_by);
                    }
                }
                None => self.spawn_blob_fetch(whole, cx),
                Some(BlobFetch::Loading(_) | BlobFetch::Failed) => {}
            }
        }
        view.update(cx, |view, cx| view.set_part(&part, cx));
        div().w_full().child(view).into_any_element()
    }

    fn on_mcp_app(
        &mut self,
        row: &SharedString,
        view: &Entity<McpApp>,
        event: &McpAppEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            McpAppEvent::Layout => {
                let height = view.read(cx).height();
                self.mcp_apps.heights.insert(row.clone(), height);
                self.diagram_layout_changed(std::slice::from_ref(row), cx);
            }
            McpAppEvent::FullScreen => cx.notify(),
            McpAppEvent::Send(text) => cx.emit(TranscriptEvent::SendUiBlockReply {
                row_id: row.clone(),
                text: text.clone(),
            }),
            McpAppEvent::Wheel(delta) => {
                self.list.scroll_by(px(*delta));
                self.handle_scroll(cx);
            }
        }
    }
}
