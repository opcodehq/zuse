//! The details card a sidebar chat row opens when the pointer rests on it:
//! the full title, where the chat runs and its activity. It reads
//! only what the sidebar already holds (local chat rows, the cloud catalog),
//! so opening it never polls or calls the network.
use super::*;
use crate::state::Lifecycle;
use crate::tooltip::HoverCardExt;
use serde_json::Value;

/// Where a chat's agent runs.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum PeekPlace {
    /// This computer, or another of the account's computers by name.
    Local { device: Option<String> },
    /// A cloud computer and its machine state, when known. The
    /// infrastructure behind it is never shown.
    Cloud {
        machine: Option<&'static str>,
        online: bool,
    },
}

/// Everything a row's details card can show. Optional fields are absent
/// when the sidebar has no data for them, and the card leaves them out.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ChatPeek {
    pub title: String,
    pub project: Option<String>,
    pub place: PeekPlace,
    pub branch: Option<String>,
    pub agent: Option<zuse_protocol::HarnessId>,
    pub model: Option<String>,
    pub pull_request: Option<zuse_protocol::ChangeRequestSummary>,
    pub diff: Option<(u32, u32)>,
    /// Activity and age, e.g. "Working · 5m ago" or "Active 2h ago".
    pub status: Option<String>,
}

/// The lines a card shows, in order; tests read which are present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PeekLine {
    Project,
    Place,
    Branch,
    Agent,
    PullRequest,
    Diff,
    Status,
}

impl ChatPeek {
    pub(super) fn lines(&self) -> Vec<PeekLine> {
        let mut lines = Vec::new();
        if self.project.is_some() {
            lines.push(PeekLine::Project);
        }
        lines.push(PeekLine::Place);
        if self.branch.is_some() {
            lines.push(PeekLine::Branch);
        }
        if self.agent.is_some() || self.model.is_some() {
            lines.push(PeekLine::Agent);
        }
        if self.pull_request.is_some() {
            lines.push(PeekLine::PullRequest);
        }
        if self.diff.is_some() {
            lines.push(PeekLine::Diff);
        }
        if self.status.is_some() {
            lines.push(PeekLine::Status);
        }
        lines
    }

    /// The place line's words.
    pub(super) fn place_label(&self) -> String {
        match &self.place {
            PeekPlace::Local { device: None } => "Local · this computer".into(),
            PeekPlace::Local {
                device: Some(device),
            } => format!("Local · {device}"),
            PeekPlace::Cloud { machine, .. } => std::iter::once("Cloud")
                .chain(*machine)
                .collect::<Vec<_>>()
                .join(" · "),
        }
    }
}

/// A cloud computer's state as the sidebar words it.
fn machine_label(lifecycle: Lifecycle) -> Option<&'static str> {
    Some(match lifecycle {
        Lifecycle::Running | Lifecycle::Offline => "Running",
        Lifecycle::Asleep => "Sleeping",
        Lifecycle::Pausing => "Going to sleep",
        Lifecycle::Failed => "Needs attention",
        Lifecycle::Archived => "Archived",
        Lifecycle::Deleted => "Deleted",
        Lifecycle::Starting => "Starting",
        Lifecycle::Unknown => return None,
    })
}

fn non_empty(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// "Working · 5m ago", "Active 2h ago", "Active just now".
fn status_line(label: Option<&str>, time_ago: &str) -> Option<String> {
    let age = match time_ago.trim() {
        "" => None,
        "now" => Some("just now".to_owned()),
        age => Some(format!("{age} ago")),
    };
    match (label, age) {
        (Some(label), Some(age)) => Some(format!("{label} · {age}")),
        (Some(label), None) => Some(label.to_owned()),
        (None, Some(age)) => Some(format!("Active {age}")),
        (None, None) => None,
    }
}

/// The card for a local chat row, from the chat list alone.
pub(super) fn local_peek(
    state: &AppState,
    chat_id: &str,
    status: Option<&str>,
    time_ago: &str,
) -> Option<ChatPeek> {
    let chat = state.chats.iter().find(|chat| chat.id == chat_id)?;
    let local = state.local_device_id.as_deref() == Some(chat.device_id.as_str());
    let device = (!local)
        .then(|| state.device_name(&chat.device_id).map(str::to_owned))
        .flatten();
    Some(ChatPeek {
        title: transcript::single_line(chat.title.as_deref().unwrap_or("New session")),
        project: state
            .space_for_chat(chat)
            .map(|space| space.display_name().to_owned()),
        place: PeekPlace::Local { device },
        branch: non_empty(crate::change_requests::conversation_branch(
            chat,
            &state.spaces,
        )),
        agent: chat.config.as_ref().map(crate::pickers::chat_provider),
        model: non_empty(chat.config.as_ref().and_then(|c| c.model.as_deref())),
        pull_request: state.change_request_for_chat(chat).cloned(),
        diff: state.diff_stat_for_chat(chat),
        status: status_line(status, time_ago),
    })
}

/// The card for a cloud task row, from its catalog entry alone.
pub(super) fn cloud_peek(
    row: &Value,
    project: Option<String>,
    status: Option<&str>,
    time_ago: &str,
) -> ChatPeek {
    let lifecycle = Lifecycle::of_row(row);
    let (machine, online) = (machine_label(lifecycle), lifecycle.online());
    ChatPeek {
        title: transcript::single_line(&zuse_protocol::file_mentions::mention_display_text(
            row["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or("New session"),
        )),
        project,
        place: PeekPlace::Cloud { machine, online },
        branch: non_empty(row["branch"].as_str()),
        agent: super::cloud_conversation::cloud_harness(row),
        model: non_empty(row["model"].as_str()),
        pull_request: None,
        diff: None,
        status: status_line(status, time_ago),
    }
}

impl Shell {
    /// The details card for the sidebar row `id` (a local chat id or a
    /// `cloud:<workspace>` row), from data the sidebar already holds.
    pub(super) fn chat_peek(
        &self,
        on: &RowComputer,
        id: &str,
        status: Option<&str>,
        time_ago: &str,
        cx: &App,
    ) -> Option<ChatPeek> {
        match RowId::parse(id) {
            RowId::Cloud(workspace) => {
                let row = self.cloud_sidebar_row(&workspace, cx)?;
                let project = Some(self.cloud_row_project_name(&row, cx));
                Some(cloud_peek(&row.raw, project, status, time_ago))
            }
            RowId::Launch(_) => None,
            RowId::Chat(_) => {
                let mut peek = local_peek(on.source.read(cx), id, status, time_ago)?;
                if !on.is_local() {
                    let state = on.source.read(cx);
                    let device = state
                        .local_device_id
                        .as_deref()
                        .and_then(|id| state.device_name(id))
                        .unwrap_or("Other computer")
                        .to_owned();
                    peek.place = PeekPlace::Local {
                        device: Some(device),
                    };
                }
                Some(peek)
            }
        }
    }

    /// Attach the details card to a sidebar chat row.
    pub(super) fn with_chat_peek(
        &self,
        on: &RowComputer,
        row: gpui::Stateful<gpui::Div>,
        id: String,
        status: Option<&'static str>,
        time_ago: SharedString,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let shell = cx.weak_entity();
        let computer = on.key.clone();
        row.hover_card(move |_, cx| {
            let peek = shell.upgrade().and_then(|shell| {
                let shell = shell.read(cx);
                let on = shell.row_computer(&computer, cx)?;
                shell.chat_peek(&on, &id, status, &time_ago, cx)
            });
            cx.new(|_| ChatPeekCard { peek }).into()
        })
    }
}

/// The card's view; renders nothing when the row has gone.
struct ChatPeekCard {
    peek: Option<ChatPeek>,
}

impl Render for ChatPeekCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(peek) = self.peek.as_ref() else {
            return div().into_any_element();
        };
        render_chat_peek(peek, Theme::of(cx))
    }
}

fn render_chat_peek(peek: &ChatPeek, theme: &Theme) -> AnyElement {
    let muted = theme.text_muted;
    let glyph = |path: &'static str, color: gpui::Hsla| {
        icon(path).size(px(14.0)).flex_none().text_color(color)
    };
    let mut card = crate::tooltip::card(theme).child(
        div()
            .mb(px(2.0))
            .w_full()
            .min_w_0()
            .truncate()
            .text_size(px(13.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_strong)
            .child(peek.title.clone()),
    );
    for line in peek.lines() {
        card = card.child(match line {
            PeekLine::Project => crate::tooltip::card_line(
                glyph(icons::FOLDER, muted),
                peek.project.clone().unwrap_or_default(),
                theme,
            ),
            PeekLine::Place => {
                let place = match &peek.place {
                    PeekPlace::Local { device: None } => glyph(icons::LAPTOP, muted),
                    PeekPlace::Local { device: Some(_) } => glyph(icons::REMOTE_SERVER, muted),
                    PeekPlace::Cloud { online, .. } => glyph(
                        icons::DITHER_CLOUD,
                        super::cloud_conversation::header_status_color(*online, theme),
                    ),
                };
                crate::tooltip::card_line(place, peek.place_label(), theme)
            }
            PeekLine::Branch => crate::tooltip::card_line(
                glyph(icons::GIT_BRANCH, muted),
                peek.branch.clone().unwrap_or_default(),
                theme,
            ),
            PeekLine::Agent
                if peek.agent == Some(zuse_protocol::HarnessId::Zuse) && peek.model.is_some() =>
            {
                // The Zuse agent's chats read as their model, and say when
                // that model runs on credits.
                let model = peek.model.as_deref().unwrap_or_default();
                let label =
                    crate::pickers::known_model_label(model).unwrap_or_else(|| model.to_owned());
                let text = if crate::pickers::is_billed_by_zuse(model) {
                    format!("{label} · Zuse credits")
                } else {
                    label
                };
                let (path, tint) =
                    crate::pickers::agent_brand_icon(zuse_protocol::HarnessId::Zuse, Some(model));
                crate::tooltip::card_line(
                    icons::brand_icon(path, 14.0, tint.unwrap_or(muted)),
                    text,
                    theme,
                )
            }
            PeekLine::Agent => {
                let name = peek.agent.map(crate::pickers::harness_display_name);
                let text = match (name, peek.model.as_deref()) {
                    (Some(name), Some(model)) => format!("{name} · {model}"),
                    (Some(name), None) => name.to_owned(),
                    (None, Some(model)) => model.to_owned(),
                    (None, None) => String::new(),
                };
                let mark = match peek.agent {
                    Some(agent) => {
                        let (path, tint) = crate::pickers::harness_brand_icon(agent);
                        icons::brand_icon(path, 14.0, tint.unwrap_or(muted))
                    }
                    None => glyph(icons::TERMINAL, muted).into_any_element(),
                };
                crate::tooltip::card_line(mark, text, theme)
            }
            PeekLine::PullRequest => {
                let summary = peek.pull_request.clone().expect("listed only when present");
                let (path, tone) =
                    crate::change_requests::branch_state_glyph(Some(&summary), theme);
                crate::tooltip::card_line(
                    glyph(path, tone),
                    format!("#{} {}", summary.number, summary.title),
                    theme,
                )
            }
            PeekLine::Diff => {
                let (added, removed) = peek.diff.unwrap_or_default();
                crate::tooltip::card_line(
                    glyph(icons::GIT_COMPARE, muted),
                    sidebar_diff_stat(added, removed, 1.0, theme),
                    theme,
                )
            }
            PeekLine::Status => div()
                .pt(px(2.0))
                .text_size(px(11.0))
                .text_color(muted.opacity(0.8))
                .child(peek.status.clone().unwrap_or_default()),
        });
    }
    crate::tooltip::frost(
        card.id("chat-peek-card")
            .debug_selector(|| "chat-peek-card".into()),
    )
}
