//! The pending-message queue, docked above the composer.
//!
//! Everything you typed while the agent was busy, in the order it will be sent.
//! The rows live on the session doc ([`zuse_doc::QueuedMessage`]), so the phone
//! shows the same queue and either device can reorder it.
//!
//! Text rows steer the live agent; attachment rows offer an explicit interrupt.
//! Editing moves the message into the composer while its leased row reserves
//! its position.

use crate::tooltip::TooltipExt as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled, Window, div, prelude::*, px,
};

use zuse_doc::QueuedMessage;
use zuse_protocol::chat_queue::QueueDeliveryGate;
use zuse_rpc::methods;

use crate::composer::Composer;
use crate::icons::{self, icon};
use crate::motion::{self, AnimationExt as _, TAB_SLIDE};
use crate::settings::shortcuts::modifier_send_label;
use crate::terminal::panel::{drop_index, slide_offset};
use crate::theme::Theme;

/// Queue rows are replicated CRDT state, so ordinary mutations deliberately
/// land on the local engine. Delivery and cancellation must execute on the
/// chat's owning device because they race over the same row.
fn queue_action_needs_host(method: &str) -> bool {
    matches!(
        method,
        methods::SEND_QUEUED_MESSAGE_NOW
            | methods::STEER_QUEUED_MESSAGE_NOW
            | methods::REMOVE_QUEUED_MESSAGE
            | methods::BEGIN_QUEUED_MESSAGE_EDIT
            | methods::RENEW_QUEUED_MESSAGE_EDIT
            | methods::FINISH_QUEUED_MESSAGE_EDIT
    )
}

/// Queue mutation replies are deliberately explicit. A false or malformed
/// acknowledgement means an optimistic local edit may not match the document
/// (for example, another device removed the same row first).
fn queue_mutation_acknowledged(method: &str, reply: &serde_json::Value) -> bool {
    let field = match method {
        methods::UPDATE_QUEUED_MESSAGE | methods::MOVE_QUEUED_MESSAGE => "changed",
        methods::REMOVE_QUEUED_MESSAGE => "removed",
        methods::SEND_QUEUED_MESSAGE_NOW | methods::STEER_QUEUED_MESSAGE_NOW => "sent",
        _ => return true,
    };
    reply.get(field).and_then(serde_json::Value::as_bool) == Some(true)
}

/// The server kept a message queued rather than steer it into the running
/// turn, because it chose other agent settings than that turn.
fn steer_kept_queued(error: &str) -> bool {
    error.contains("This queued message uses different agent settings")
}

/// Whether the "sends after this turn" note still describes `hint`: its chat
/// is in front, its turn is still running and the message is still queued.
fn queued_after_turn_visible<'a>(
    hint: Option<&(String, String)>,
    selected_chat: Option<&str>,
    live: bool,
    mut queued: impl Iterator<Item = &'a str>,
) -> bool {
    hint.is_some_and(|(chat, id)| {
        live && selected_chat == Some(chat.as_str()) && queued.any(|row| row == id)
    })
}

impl Composer {
    /// A quiet tray note for a message the running turn could not take: it
    /// stays queued and sends after this turn.
    pub(crate) fn queued_after_turn_row(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<crate::composer::tray::TrayPill> {
        let state = self.state.read(cx);
        if !queued_after_turn_visible(
            self.queued_after_turn.as_ref(),
            state.selected_chat.as_deref(),
            self.run_live(cx),
            // A row being edited or reviewed does not send by itself.
            state
                .queue
                .iter()
                .filter(|row| {
                    row.delivery_gate.is_none()
                        && self.editing_queued.as_deref() != Some(row.id.as_str())
                })
                .map(|row| row.id.as_str()),
        ) {
            return None;
        }
        Some(
            crate::composer::tray::TrayPill::new("queued-after-turn", "Sends after this turn")
                .subtitle("It uses other agent settings than the running turn.")
                .glyph(icons::CLOCK_CIRCLE),
        )
    }
}

fn queue_action_failure_message(error: &str, fallback: &str) -> String {
    if error.contains("This queued message uses different agent settings") {
        "This message is still queued. Stop the current turn and use Send now to change its agent or model, or let it run afterward.".into()
    } else {
        fallback.into()
    }
}

struct QueueActionTooltip {
    label: SharedString,
}

impl Render for QueueActionTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::tooltip::chip(self.label.clone(), Theme::of(cx))
    }
}

/// Compact, borderless rows inside the queue's single glass surface. Rows
/// keep the tray's inset between them, so neighbouring hover and editing
/// washes never touch; each slot stays 36px.
const ROW_HEIGHT: f32 = 32.0;
const QUEUE_TEXT_SIZE: f32 = 12.5;
const ROW_GAP: f32 = PANEL_PAD_X;
const ROW_SLOT: f32 = ROW_HEIGHT + ROW_GAP;
const ROW_PAD_X: f32 = 8.0;
pub(crate) const PANEL_RADIUS: f32 = 16.0;
const PANEL_BORDER: f32 = 1.0;
/// One inset on every visible side of the rows: left, right, top, and above
/// the composer that overlaps the tray's bottom.
const PANEL_PAD_X: f32 = 4.0;
const PANEL_PAD_TOP: f32 = 4.0;
/// Concentric with the tray: its radius less the border and the inset, so a
/// row's hover and editing wash follow the tray's corner exactly.
pub(crate) const ROW_RADIUS: f32 = PANEL_RADIUS - PANEL_BORDER - PANEL_PAD_X;
/// Row buttons sit the same distance from the row's top, bottom and trailing
/// edge (its horizontal padding), so their corners are concentric with the
/// row's: the row radius less that inset.
const ROW_CONTROL_INSET: f32 = ROW_PAD_X - PANEL_PAD_X;
const ROW_CONTROL_SIZE: f32 = ROW_HEIGHT - 2.0 * ROW_CONTROL_INSET;
const ROW_CONTROL_RADIUS: f32 = ROW_RADIUS - ROW_CONTROL_INSET;
/// The custom 24px queue glyphs have quieter geometry than the legacy set, so
/// render them slightly larger to preserve the previous optical weight.
const QUEUE_ICON_SIZE: f32 = 13.0;

use zuse_protocol::presentation::{
    QueuePrimaryAction, queue_primary_action as available_queue_primary_action,
};

fn queue_latest_shortcut_visible(
    index: usize,
    count: usize,
    reveal_requested: bool,
    action_available: bool,
) -> bool {
    index.checked_add(1) == Some(count) && reveal_requested && action_available
}

fn latest_queued_message(items: &[QueuedMessage]) -> Option<&QueuedMessage> {
    items.last()
}

/// Translate a pointer inside the whole panel into a row slot. The top pad
/// belongs to slot zero; the bottom pad clamps to the final row.
fn queue_drop_index(panel_y: f32, count: usize) -> usize {
    drop_index(panel_y - PANEL_PAD_TOP, ROW_SLOT, count)
}

/// Paint-only start and target positions for the PR #90 reorder treatment.
/// The dragged row travels to the hovered slot while every row in its path
/// slides into the space it leaves behind.
fn queue_drag_offsets(ix: usize, from: usize, prev_over: usize, over: usize) -> (f32, f32) {
    if ix == from {
        (
            (prev_over as f32 - from as f32) * ROW_SLOT,
            (over as f32 - from as f32) * ROW_SLOT,
        )
    } else {
        (
            slide_offset(ix, from, prev_over) * ROW_SLOT,
            slide_offset(ix, from, over) * ROW_SLOT,
        )
    }
}

/// A queue row being dragged (gpui drag-and-drop). Scoped to its chat so a
/// drag can't land in a queue it didn't come from.
pub struct QueueDragPayload {
    chat: String,
    from: usize,
}

/// Where the dragged row would land, including the previous slot needed to
/// restart the short PR #90-style slide from its current visual position.
pub struct QueueDragState {
    pub from: usize,
    pub over: usize,
    pub prev_over: usize,
    pub epoch: usize,
    /// The pointer's height in the rows' content, and where it grabbed the
    /// row, so the lifted copy stays under the cursor (the sidebar's drag).
    pub pointer: f32,
    pub grab: f32,
}

/// Top of the lifted copy of a dragged row: under the pointer where it was
/// grabbed, kept within the list.
fn queue_lifted_top(pointer: f32, grab: f32, count: usize) -> f32 {
    (pointer - grab).clamp(0.0, count.saturating_sub(1) as f32 * ROW_SLOT)
}

/// Invisible cursor ghost: the real row stays in the queue and moves between
/// slots, instead of following the pointer as a detached tooltip.
struct QueueGhost;

impl Render for QueueGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// One line of a queued message: the newlines that make it a paragraph in the
/// composer make it three rows here, and the row is one line tall.
fn one_line(text: &str) -> SharedString {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    SharedString::from(flat)
}

/// New queue rows contain only editable user text. During a rolling upgrade,
/// an older client may still have stored the attachment trailer in `text`.
/// Hide it only when the parsed paths exactly match the row's attachment field.
fn queue_visible_text(text: &str, attachments: &[String]) -> String {
    let text = crate::appshots::strip_context_for_display(text);
    if text.trim().is_empty() && !attachments.is_empty() {
        return crate::attachments::attachment_only_text(attachments).to_string();
    }
    if attachments.is_empty() {
        return text.to_string();
    }
    let parsed = crate::attachments::parse_user_message_images(text);
    let paths_match = parsed.attachments.len() == attachments.len()
        && parsed
            .attachments
            .iter()
            .zip(attachments)
            .all(|(parsed, stored)| parsed.path == *stored);
    if !paths_match {
        return text.to_string();
    }
    if parsed.text.trim().is_empty() {
        crate::attachments::attachment_only_text(attachments).to_string()
    } else {
        parsed.text
    }
}

/// The row's one-line label and the chips to paint over it. Commands, skills,
/// files and attachments show the same chips as the transcript; editing and
/// delivery still read the stored text, which keeps their canonical links.
fn queue_row_text(
    text: &str,
    attachments: &[String],
) -> (SharedString, Vec<crate::composer::SentMentionSpan>) {
    let visible = queue_visible_text(text, attachments);
    match crate::composer::sent_mention_display(&visible) {
        // Line breaks become spaces of the same size, so the chips' spans
        // still line up with the text.
        Some((display, spans)) => (display.replace(['\r', '\n'], " ").into(), spans),
        None => (one_line(&visible), Vec::new()),
    }
}

/// Presentation-only metadata. Never expose the observed accessibility payload.
/// Rows show thumbnails only; these names surface as tooltips and labels.
fn queue_attachment_labels(text: &str, paths: &[String]) -> Vec<String> {
    let presentations = crate::appshots::presentations(text);
    paths
        .iter()
        .map(|path| match presentations.get(path) {
            Some(appshot) => format!("{} Appshot", appshot.app_name),
            None => std::path::Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Image")
                .to_owned(),
        })
        .collect()
}

/// A cloud chat's edit being saved behind the composer: its lease and what
/// the user wrote, so a failed save can bring it back.
pub(crate) struct CloudQueueEdit {
    id: String,
    lease_id: String,
    base_text_hash: Option<String>,
    revision: Option<i64>,
    chat_id: String,
    host_device_id: String,
    text: String,
    files: Vec<crate::attachments::StagedAttachment>,
    appshots: Vec<crate::appshots::CapturedAppshot>,
}

/// Names the attachments folded into the "+N" chip, so they stay discoverable.
fn queue_hidden_attachments_label(labels: &[String], shown: usize) -> Option<String> {
    let hidden = labels.get(shown..).filter(|hidden| !hidden.is_empty())?;
    Some(format!("{} more: {}", hidden.len(), hidden.join(" · ")))
}

/// `dragging`: a drag is in flight. The tray stops occluding then, so files,
/// workspace paths and chats dropped on it reach the conversation's drop zone
/// beneath (and land in this composer); otherwise it keeps clicks and hover
/// from falling through to the transcript behind it. The composer's shared
/// tray surface with the queue's row inset — what the queue looks like alone.
#[cfg(test)]
pub(crate) fn queue_panel_surface(theme: &Theme, dragging: bool) -> gpui::Div {
    crate::composer::tray::tray_surface(theme, dragging)
        // GPUI clips children to rectangles, so inset the rows to keep their
        // hover and editing backgrounds inside the tray's rounded corners.
        .px(px(PANEL_PAD_X))
        .pt(px(PANEL_PAD_TOP))
        .pb(px(crate::composer::QUEUE_COMPOSER_OVERLAP + PANEL_PAD_TOP))
}

fn queue_rows(
    scroll: &gpui::ScrollHandle,
    max_height: gpui::Pixels,
    rows: impl IntoIterator<Item = AnyElement>,
    lifted: Option<AnyElement>,
) -> crate::edge_fade::EdgeFaded {
    crate::edge_fade::edge_faded(
        Theme::TRANSCRIPT_FADE_BAND,
        true,
        true,
        div()
            .id("message-queue-rows")
            .relative()
            .max_h(max_height)
            .overflow_y_scroll()
            .track_scroll(scroll)
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .children(rows)
            // Last, so it paints over the rows sliding beneath it.
            .children(lifted),
    )
    // Glyphs fade per pixel, so the ramp ends exactly at the list's clip
    // edge; extending it past the edge leaves a hard cut there.
    .fade_overflow_y(scroll)
}

fn preview_load_gate() -> &'static futures::lock::Mutex<()> {
    static GATE: std::sync::OnceLock<futures::lock::Mutex<()>> = std::sync::OnceLock::new();
    GATE.get_or_init(|| futures::lock::Mutex::new(()))
}

pub(crate) struct QueuePreview {
    image: Option<crate::attachments::CachedAttachmentImage>,
    finished: bool,
    // Keeping the task here cancels offscreen transfers on eviction.
    _task: gpui::Task<()>,
}

fn visible_queue_rows(offset: f32, height: f32, count: usize) -> std::ops::Range<usize> {
    let first = ((-offset).max(0.0) / ROW_SLOT).floor() as usize;
    let last = first.saturating_add((height.max(0.0) / ROW_SLOT).ceil() as usize + 1);
    first.min(count)..last.min(count)
}

impl Composer {
    /// The queue section of the composer's tray, or `None` when nothing is
    /// waiting: a small "Queued" header over the rows, which use spacing and
    /// hover wash rather than nesting raised cards inside the tray.
    pub(crate) fn render_queue_panel(
        &mut self,
        show_latest_shortcut: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // A drop outside the panel ends GPUI's active drag without invoking our
        // `on_drop`. Never leave the source row replaced by a stale gap.
        if self.queue_drag.is_some() && !cx.has_active_drag() {
            self.queue_drag = None;
        }
        let (items, chat_id, host_supports_actions) = {
            let state = self.state.read(cx);
            let chat_id = state.selected_chat.clone()?;
            let host_supports_actions = state.chat_host_supports(
                &chat_id,
                zuse_protocol::capabilities::MESSAGE_QUEUE_ACTIONS_V1,
            );
            (state.queue.clone(), chat_id, host_supports_actions)
        };
        self.prepare_queue_previews(&items, window, cx);
        if items.is_empty() {
            return None;
        }
        let theme = Theme::of(cx).clone();
        let count = items.len();
        let drag = self
            .queue_drag
            .as_ref()
            .map(|d| (d.from, d.over, d.prev_over, d.epoch));
        let editing = self.editing_queued.clone();

        let list_chat = chat_id.clone();
        let drop_chat = chat_id.clone();
        // The dragged row, lifted: it follows the pointer above the list like
        // a dragged sidebar session, while its own slot stays open beneath.
        let lifted = self.queue_drag.as_ref().and_then(|drag| {
            let item = items.get(drag.from)?;
            let top = queue_lifted_top(drag.pointer, drag.grab, count);
            let row = self.queue_row(
                &chat_id,
                drag.from,
                count,
                item,
                None,
                &editing,
                host_supports_actions,
                show_latest_shortcut,
                true,
                &theme,
                cx,
            );
            // Frosted like a menu: the rows sliding beneath read as blurred
            // glass rather than showing through the lifted row's text.
            // A faint wash over the menu tint lifts it a level above the tray.
            let card = div()
                .rounded(px(ROW_RADIUS))
                .bg(crate::popover::surface_bg(&theme))
                .shadow_md()
                .child(
                    div()
                        .rounded(px(ROW_RADIUS))
                        .bg(crate::theme::wash(0.06))
                        .child(row),
                );
            Some(
                div()
                    .id("message-queue-lifted-row")
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(top))
                    .child(crate::frost::frosted(
                        ROW_RADIUS,
                        crate::frost::MENU_BLUR,
                        card,
                    ))
                    .into_any_element(),
            )
        });
        let rows = queue_rows(
            &self.queue_scroll,
            window.viewport_size().height * 0.3,
            items.iter().enumerate().map(|(ix, item)| {
                self.queue_row(
                    &chat_id,
                    ix,
                    count,
                    item,
                    drag,
                    &editing,
                    host_supports_actions,
                    show_latest_shortcut,
                    false,
                    &theme,
                    cx,
                )
            }),
            lifted,
        );

        // The tray's own header: what the rows are waiting for. Stop holds
        // the queue until the next message or Resume, and says so.
        let waiting = self.state.read(cx).chat_delivery_degraded(&chat_id);
        let paused = self.state.read(cx).selected_queue_paused();
        // The server holds a cloud queue for a reason the rows can't show
        // (an earlier message needs Retry or Discard, the computer sleeps).
        let held = self
            .state
            .read(cx)
            .selected_cloud_queue_error()
            .and_then(zuse_engine::cloud::task_commands::queue_hold_message);
        let header = div()
            .px(px(12.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(theme.border.opacity(0.4))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .text_size(px(11.0))
            .line_height(px(14.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .child(if waiting {
                crate::localization::text("chat-queue_tray_waiting_for_connection", cx)
            } else if paused {
                crate::localization::text("chat-queue_tray_queue_paused", cx)
            } else if let Some(held) = held {
                held.into()
            } else {
                crate::localization::text("chat-queue_tray_queued", cx)
            })
            .when(paused && !waiting, |el| {
                el.child(
                    div()
                        .id("message-queue-resume")
                        .role(gpui::Role::Button)
                        .aria_label(crate::localization::text(
                            "chat-queue_tray_resume_queued_messages",
                            cx,
                        ))
                        .px(px(6.0))
                        .rounded(px(ROW_CONTROL_RADIUS))
                        .cursor_pointer()
                        .text_color(theme.accent)
                        .hover(|s| s.bg(crate::theme::ink(0.07)))
                        .on_click(cx.listener(|this, _, _, cx| this.resume_queue(cx)))
                        .child(crate::localization::text("chat-queue_tray_resume", cx)),
                )
            });
        // The rows section is the drop target, including its padding.
        let panel = div()
            .flex()
            .flex_col()
            .px(px(PANEL_PAD_X))
            .py(px(PANEL_PAD_TOP))
            .debug_selector(|| "message-queue-panel".into())
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
            // The complete glass surface is a drop target, including its
            // padding.
            .on_drag_move::<QueueDragPayload>(cx.listener(
                move |this, event: &gpui::DragMoveEvent<QueueDragPayload>, _, cx| {
                    let payload = event.drag(cx);
                    if payload.chat != list_chat {
                        return;
                    }
                    let from = payload.from;
                    let rel_y = f32::from(event.event.position.y)
                        - f32::from(event.bounds.top())
                        - f32::from(this.queue_scroll.offset().y);
                    let over = queue_drop_index(rel_y, count);
                    this.update_queue_drag_over(from, over, rel_y - PANEL_PAD_TOP, cx);
                },
            ))
            .on_drop::<QueueDragPayload>(cx.listener(
                move |this, payload: &QueueDragPayload, _, cx| {
                    if payload.chat != drop_chat {
                        this.queue_drag = None;
                        cx.notify();
                        return;
                    }
                    let to = this
                        .queue_drag
                        .as_ref()
                        .map(|d| d.over)
                        .unwrap_or(payload.from);
                    this.queue_drag = None;
                    this.move_queued(payload.from, to, cx);
                },
            ))
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel_queue_drag(cx)),
            )
            .child(rows);
        Some(div().child(header).child(panel).into_any_element())
    }

    /// One queued message: a quiet queue marker, the text, edit controls, and
    /// one explicit primary delivery action.
    #[allow(clippy::too_many_arguments)]
    fn queue_row(
        &self,
        chat_id: &str,
        ix: usize,
        count: usize,
        item: &QueuedMessage,
        drag: Option<(usize, usize, usize, usize)>,
        editing: &Option<String>,
        host_supports_actions: bool,
        show_latest_shortcut: bool,
        lifted: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The lifted copy is a separate element from the row left in place.
        let key = SharedString::from(if lifted {
            format!("queue-lifted-{}", item.id)
        } else {
            format!("queue-{}", item.id)
        });
        let being_edited = editing.as_deref() == Some(item.id.as_str());
        let being_removed = self.queue_removing.contains(&item.id);
        let delivery_blocked = item.delivery_gate.is_some();
        // A cloud message this app just queued: inert until the server has
        // it, or not sent, with Retry and Remove.
        let optimistic = self
            .state
            .read(cx)
            .optimistic_queued(&item.id)
            .map(|row| row.state.clone());
        let sending = optimistic == Some(crate::state::OptimisticState::Sending);
        let not_sent = matches!(optimistic, Some(crate::state::OptimisticState::Failed(_)));
        if not_sent && !lifted {
            return self.not_sent_queue_row(&key, item, theme, cx);
        }
        let interaction_blocked = delivery_blocked || being_removed || sending;
        let (text, chips) = match &item.delivery_gate {
            Some(QueueDeliveryGate::Editing {
                owner_device_id, ..
            }) if !being_edited => (
                SharedString::from(format!("Editing on {owner_device_id}")),
                Vec::new(),
            ),
            Some(QueueDeliveryGate::ReviewRequired { .. }) if !being_edited => {
                (SharedString::from("Needs review"), Vec::new())
            }
            _ => queue_row_text(&item.text, &item.attachments),
        };

        let edit_id = item.id.clone();
        let edit = self.queue_action(
            &key,
            "edit",
            "Edit",
            icons::PEN,
            !being_removed && !sending,
            theme,
            cx.listener(move |this, _, _, cx| {
                this.begin_queue_edit(edit_id.clone(), cx);
            }),
        );
        let drop_id = item.id.clone();
        let discard = self.queue_action(
            &key,
            "drop",
            if being_removed {
                "Removing…"
            } else {
                "Remove"
            },
            icons::TRASH_BIN_MINIMALISTIC,
            !being_removed && !sending,
            theme,
            cx.listener(move |this, _, _, cx| {
                this.remove_queued(drop_id.clone(), cx);
            }),
        );
        let resolved_primary = available_queue_primary_action(
            interaction_blocked,
            host_supports_actions && self.pickers().read(cx).steering_capability(cx).is_some(),
            !item.attachments.is_empty(),
            self.pickers().read(cx).steers_mid_turn(cx),
        );
        let primary_action = resolved_primary.unwrap_or(QueuePrimaryAction::SendNow);
        let primary_id = item.id.clone();
        let primary = self.queue_primary_action_button(
            &key,
            primary_action,
            resolved_primary.is_some(),
            queue_latest_shortcut_visible(
                ix,
                count,
                show_latest_shortcut,
                resolved_primary.is_some() && !being_removed,
            ),
            theme,
            cx.listener(move |this, _, _, cx| {
                this.activate_queued_primary(primary_id.clone(), primary_action, cx);
            }),
        );
        let save = self.queue_action(
            &key,
            "save",
            "Save to queue",
            icons::QUEUE_CHECK,
            !self.queue_edit_finishing,
            theme,
            cx.listener(|this, _, _, cx| {
                this.commit_queue_edit(cx);
            }),
        );
        let cancel = self.queue_action(
            &key,
            "cancel",
            "Cancel",
            icons::QUEUE_CLOSE,
            !self.queue_edit_finishing,
            theme,
            cx.listener(|this, _, _, cx| {
                this.cancel_queue_edit(cx);
            }),
        );

        let drag_chat = chat_id.to_string();
        let queue_marker = div()
            .id(SharedString::from(format!("{key}-drag")))
            .w(px(14.0))
            .h(px(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .cursor_pointer()
            .when(interaction_blocked, |el| {
                el.cursor(gpui::CursorStyle::Arrow).opacity(0.35)
            })
            .child(
                icon(icons::QUEUE_DRAG_HANDLE)
                    .size(px(QUEUE_ICON_SIZE))
                    .text_color(theme.text_muted.opacity(0.5)),
            );

        let row = div()
            .id(SharedString::from(format!("{key}-row")))
            .h(px(ROW_HEIGHT))
            .flex_none()
            .px(px(ROW_PAD_X - PANEL_PAD_X))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(if self.queue_preview_limit() == 1 {
                4.0
            } else {
                8.0
            }))
            .rounded(px(ROW_RADIUS))
            .when(being_edited, |el| el.bg(crate::theme::ink(0.06)))
            .when(!being_edited && !being_removed, |el| {
                el.hover(|s| s.bg(crate::theme::ink(0.04)))
            })
            .when(being_removed, |el| el.opacity(0.55))
            .cursor(gpui::CursorStyle::Arrow)
            // The marker hints that the row belongs to the queue, while the
            // proven full-row drag hitbox keeps reordering easy. Editing
            // disables it so selection cannot become a reorder gesture.
            .when(!lifted && !being_edited && !interaction_blocked, |el| {
                el.on_drag(
                    QueueDragPayload {
                        chat: drag_chat,
                        from: ix,
                    },
                    move |_payload, _point, _, cx| {
                        cx.stop_propagation();
                        cx.new(|_| QueueGhost)
                    },
                )
            })
            .when(!being_edited, |el| el.child(queue_marker))
            // Preserve text alignment while removing the disabled drag glyph
            // from the editing state.
            .when(being_edited, |el| el.child(div().w(px(14.0)).flex_none()))
            .when(!being_edited, |el| {
                // A line with chips is taller, so their pills have room.
                let line_height = if chips.is_empty() { 16.0 } else { 20.0 };
                let content = div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(QUEUE_TEXT_SIZE))
                    .line_height(px(line_height))
                    .text_color(theme.text)
                    .child(crate::composer::chip_text(text, chips, theme));
                // Attachments the row's chips already show get no tile.
                let tiled: Vec<String> =
                    crate::attachments::unchipped_attachments(&item.text, &item.attachments)
                        .into_iter()
                        .cloned()
                        .collect();
                let labels = queue_attachment_labels(&item.text, &tiled);
                let limit = self.queue_preview_limit();
                let hidden = queue_hidden_attachments_label(&labels, limit);
                el.children(tiled.iter().zip(&labels).take(limit).enumerate().map(
                    |(index, (path, label))| {
                        self.queue_thumbnail(&key, index, path, label.into(), cx)
                    },
                ))
                .when_some(hidden, |el, hidden| {
                    let remaining = tiled.len() - limit;
                    let hidden: SharedString = hidden.into();
                    el.child(
                        div()
                            .id(SharedString::from(format!("{key}-more-attachments")))
                            .w(px(ROW_CONTROL_SIZE))
                            .h(px(ROW_CONTROL_SIZE))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(ROW_CONTROL_RADIUS))
                            .bg(crate::theme::ink(0.06))
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .aria_label(format!("{hidden}; edit message to view all"))
                            .anchored_tooltip(crate::tooltip::Placement::Below, move |_, cx| {
                                cx.new(|_| QueueActionTooltip {
                                    label: hidden.clone(),
                                })
                                .into()
                            })
                            .tooltip_show_delay(std::time::Duration::from_millis(350))
                            .child(format!("+{remaining}")),
                    )
                })
                .child(content)
            })
            .when(being_edited, |el| {
                el.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(QUEUE_TEXT_SIZE))
                        .text_color(theme.text_muted)
                        .child(if self.queue_edit_finishing {
                            crate::localization::text("settings-wallpaper_saving", cx)
                        } else {
                            ("Editing in composer").to_string()
                        }),
                )
            })
            .when(being_edited, |el| {
                el.child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .child(save)
                        .child(cancel),
                )
            })
            .when(!being_edited, |el| {
                el.child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .child(discard)
                        .child(edit)
                        .child(primary),
                )
            });

        let Some((from, over, prev_over, epoch)) = drag else {
            return row.into_any_element();
        };
        if ix == from {
            // Its lifted copy is what moves; the slot keeps its place.
            return div().opacity(0.0).child(row).into_any_element();
        }
        let (start, target) = queue_drag_offsets(ix, from, prev_over, over);
        if cx.reduce_motion() {
            return div()
                .relative()
                .top(px(target))
                .child(row)
                .into_any_element();
        }
        div()
            .child(row)
            .with_animation(
                ("queue-row-slide", (ix as u64) | ((epoch as u64) << 32)),
                TAB_SLIDE.animation(),
                move |el, t| el.relative().top(px(motion::lerp(start, target, t))),
            )
            .into_any_element()
    }

    /// A queued cloud message the server didn't take: its text, a quiet
    /// "Not sent", Remove (back to the draft) and Retry.
    fn not_sent_queue_row(
        &self,
        key: &SharedString,
        item: &QueuedMessage,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (text, chips) = queue_row_text(&item.text, &item.attachments);
        let discard_id = item.id.clone();
        let discard = self.queue_action(
            key,
            "drop",
            "Remove",
            icons::TRASH_BIN_MINIMALISTIC,
            true,
            theme,
            cx.listener(move |this, _, _, cx| {
                this.discard_unsent_cloud_queued(&discard_id, cx);
            }),
        );
        let retry_id = item.id.clone();
        let retry = self.queue_action(
            key,
            "retry",
            "Retry",
            icons::REFRESH,
            true,
            theme,
            cx.listener(move |this, _, _, cx| {
                this.retry_unsent_cloud_queued(&retry_id, cx);
            }),
        );
        div()
            .id(SharedString::from(format!("{key}-row")))
            .debug_selector(|| "message-queue-not-sent".into())
            .h(px(ROW_HEIGHT))
            .flex_none()
            .px(px(ROW_PAD_X - PANEL_PAD_X))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .rounded(px(ROW_RADIUS))
            .child(div().w(px(14.0)).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(QUEUE_TEXT_SIZE))
                    .line_height(px(16.0))
                    .text_color(theme.text_muted)
                    .child(crate::composer::chip_text(text, chips, theme)),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(theme.danger)
                    .child("Not sent"),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .child(discard)
                    .child(retry),
            )
            .into_any_element()
    }

    /// Resume a queue Stop paused: a cloud chat asks its server; a chat on a
    /// device sends the first row, which resumes the rest after it.
    pub(crate) fn resume_queue(&mut self, cx: &mut Context<Self>) {
        if self.resume_cloud_queue(cx) {
            return;
        }
        let head = self.state.read(cx).queue.first().map(|row| row.id.clone());
        if let Some(id) = head {
            self.send_queued_now(id, cx);
        }
    }

    pub(crate) fn release_queue_previews(&mut self, cx: &mut gpui::App) {
        for (_, preview) in self.queue_previews.drain() {
            if let Some(image) = preview.image {
                gpui::ImageSource::Image(image.image).evict(None, cx);
            }
        }
    }

    fn prepare_queue_previews(
        &mut self,
        items: &[QueuedMessage],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::attachments;
        let state = self.state.read(cx);
        let device = state
            .selected_chat_row()
            .map(|chat| chat.device_id.clone())
            .unwrap_or_default();
        let engine = state.engine().cloned();
        let target =
            (state.local_device_id.as_deref() != Some(device.as_str())).then(|| device.clone());
        let visible = visible_queue_rows(
            f32::from(self.queue_scroll.offset().y),
            f32::from(window.viewport_size().height) * 0.3,
            items.len(),
        );
        let keys: std::collections::HashSet<_> = items[visible]
            .iter()
            .flat_map(|item| {
                attachments::unchipped_attachments(&item.text, &item.attachments)
                    .into_iter()
                    .take(self.queue_preview_limit())
            })
            .filter(|path| attachments::is_image_path(path))
            .map(|path| (device.clone(), path.clone()))
            .take(64)
            .collect();
        self.queue_previews.retain(|key, preview| {
            if keys.contains(key) {
                return true;
            }
            if let Some(image) = &preview.image {
                gpui::ImageSource::Image(image.image.clone()).evict(Some(window), cx);
            }
            false
        });
        let Some(engine) = engine else { return };
        for key in keys {
            if self.queue_previews.contains_key(&key) {
                continue;
            }
            let engine = engine.clone();
            let target = target.clone();
            let task_key = key.clone();
            let task = cx.spawn(async move |this, cx| {
                let _permit = preview_load_gate().lock().await;
                let source = match attachments::attachment_snapshot(&task_key.0, &task_key.1) {
                    attachments::AttachmentSnapshot::Loaded(image) => {
                        Some(attachments::LoadedAttachmentImage {
                            name: image.name.to_string(),
                            image: image.image,
                        })
                    }
                    _ => {
                        attachments::read_attachment_image(
                            &engine,
                            cx.background_executor(),
                            target.as_deref(),
                            &task_key.1,
                            None,
                        )
                        .await
                    }
                };
                let image = if let Some(source) = source {
                    cx.background_executor()
                        .spawn(async move {
                            attachments::queue_thumbnail_image(&source.image).map(|image| {
                                attachments::CachedAttachmentImage {
                                    name: source.name.into(),
                                    image,
                                }
                            })
                        })
                        .await
                } else {
                    None
                };
                this.update(cx, |this, cx| {
                    if let Some(preview) = this.queue_previews.get_mut(&task_key) {
                        preview.image = image;
                        preview.finished = true;
                    }
                    cx.notify();
                })
                .ok();
            });
            self.queue_previews.insert(
                key,
                QueuePreview {
                    image: None,
                    finished: false,
                    _task: task,
                },
            );
        }
    }

    fn load_queue_full_preview(&mut self, device: String, path: String, cx: &mut Context<Self>) {
        use crate::attachments;
        if let attachments::AttachmentSnapshot::Loaded(image) =
            attachments::attachment_snapshot(&device, &path)
        {
            self.queue_full_preview = None;
            self.show_queue_image(
                crate::attachments::PreviewImage::new(image.name, image.image),
                cx,
            );
            return;
        }
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        let target = (state.local_device_id.as_deref() != Some(device.as_str())).then_some(device);
        let chat = state.selected_chat.clone();
        self.queue_full_preview = Some(cx.spawn(async move |this, cx| {
            let image = attachments::read_attachment_image(
                &engine,
                cx.background_executor(),
                target.as_deref(),
                &path,
                None,
            )
            .await;
            this.update(cx, |this, cx| {
                this.queue_full_preview = None;
                if this.state.read(cx).selected_chat != chat {
                    return;
                }
                if let Some(image) = image {
                    this.show_queue_image(
                        crate::attachments::PreviewImage::new(image.name, image.image),
                        cx,
                    );
                } else {
                    this.show_appshot_error(
                        "Could not load the image. Try opening it again.".into(),
                        cx,
                    );
                }
            })
            .ok();
        }));
    }

    fn queue_thumbnail(
        &self,
        key: &SharedString,
        index: usize,
        path: &str,
        label: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::attachments;
        let device = self
            .state
            .read(cx)
            .selected_chat_row()
            .map(|chat| chat.device_id.clone())
            .unwrap_or_default();
        let cache_key = (device.clone(), path.to_string());
        let failed = self
            .queue_previews
            .get(&cache_key)
            .is_some_and(|preview| preview.finished && preview.image.is_none());
        let snapshot = self
            .queue_previews
            .get(&cache_key)
            .and_then(|preview| preview.image.clone());
        let frame = div()
            .id(SharedString::from(format!("{key}-image-{index}")))
            .w(px(40.0))
            .h(px(28.0))
            .flex_none()
            .rounded(px(5.0))
            .border_1()
            .border_color(crate::theme::hairline(0.1))
            .bg(crate::theme::ink(0.035))
            .overflow_hidden()
            .anchored_tooltip(crate::tooltip::Placement::Below, {
                let label = label.clone();
                move |_, cx| {
                    cx.new(|_| QueueActionTooltip {
                        label: label.clone(),
                    })
                    .into()
                }
            })
            .tooltip_show_delay(std::time::Duration::from_millis(350));
        // A file that is not an image has no thumbnail to load: its icon stands in.
        if !attachments::is_image_path(path) {
            return frame
                .flex()
                .items_center()
                .justify_center()
                .child(
                    crate::file_icons::icon(
                        crate::file_icons::FileIconIdentity::file(
                            attachments::attachment_display_name(&label),
                        ),
                        Theme::of(cx).appearance,
                    )
                    .size(px(16.0)),
                )
                .into_any_element();
        }
        match snapshot {
            Some(image) => {
                let path = path.to_owned();
                let accent = Theme::of(cx).accent;
                frame
                    .role(gpui::Role::Button)
                    .aria_label(format!("Preview {}", label))
                    .tab_index(0)
                    .focus_visible(move |style| style.border_color(accent))
                    .hover(move |style| style.border_color(accent))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.load_queue_full_preview(device.clone(), path.clone(), cx);
                    }))
                    .child(
                        gpui::img(image.image)
                            .w(px(38.0))
                            .h(px(26.0))
                            .rounded(px(4.0))
                            .object_fit(gpui::ObjectFit::Cover),
                    )
                    .into_any_element()
            }
            _ => frame
                .when(failed, |frame| {
                    let accent = Theme::of(cx).accent;
                    frame
                        .role(gpui::Role::Button)
                        .aria_label(format!("Preview {label}"))
                        .tab_index(0)
                        .focus_visible(move |style| style.border_color(accent))
                        .cursor_pointer()
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.queue_previews.remove(&cache_key);
                            this.load_queue_full_preview(
                                cache_key.0.clone(),
                                cache_key.1.clone(),
                                cx,
                            );
                            cx.notify();
                        }))
                })
                .flex()
                .items_center()
                .justify_center()
                .child(icon(icons::QUEUE_PAPERCLIP).size(px(14.0)))
                .into_any_element(),
        }
    }

    /// A permanently-visible trailing glyph button. The queue reference keeps
    /// edit and remove present instead of revealing them only on hover.
    fn queue_action(
        &self,
        key: &SharedString,
        slot: &str,
        label: &'static str,
        glyph: &'static str,
        enabled: bool,
        theme: &Theme,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> AnyElement {
        let own = SharedString::from(format!("{key}-{slot}-grp"));
        let accent = theme.accent;
        div()
            .id(SharedString::from(format!("{key}-{slot}")))
            .group(own.clone())
            .role(gpui::Role::Button)
            .aria_label(label)
            .size(px(ROW_CONTROL_SIZE))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(ROW_CONTROL_RADIUS))
            .opacity(0.72)
            .when(enabled, |el| {
                el.cursor_pointer()
                    .hover(|s| s.opacity(1.0).bg(crate::theme::ink(0.07)))
                    .tab_index(0)
                    .focus_visible(move |s| s.bg(accent.opacity(0.18)).text_color(accent))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |event, window, cx| {
                        cx.stop_propagation();
                        on_click(event, window, cx);
                    })
            })
            .when(!enabled, |el| {
                el.cursor(gpui::CursorStyle::Arrow).opacity(0.45)
            })
            .anchored_tooltip(crate::tooltip::Placement::Below, move |_, cx| {
                cx.new(|_| QueueActionTooltip {
                    label: label.into(),
                })
                .into()
            })
            .tooltip_show_delay(std::time::Duration::from_millis(350))
            .child(
                icon(glyph)
                    .size(px(QUEUE_ICON_SIZE))
                    .text_color(theme.text_muted.opacity(0.8))
                    .group_hover(own, |s| s.text_color(theme.text)),
            )
            .into_any_element()
    }

    /// Advertise the exact delivery action taken by the row.
    fn queue_primary_action_button(
        &self,
        key: &SharedString,
        action: QueuePrimaryAction,
        enabled: bool,
        show_shortcut: bool,
        theme: &Theme,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> AnyElement {
        let tooltip = if enabled {
            action.tooltip()
        } else {
            "Waiting for provider capabilities"
        };
        let accent = theme.accent;
        let compact = self.queue_preview_limit() == 1;
        div()
            .id(SharedString::from(format!("{key}-primary")))
            .role(gpui::Role::Button)
            .aria_label(tooltip)
            // Both labels occupy the same slot; modifier previews never move
            // the message text, thumbnails, or adjacent actions.
            .w(px(if compact { ROW_CONTROL_SIZE } else { 72.0 }))
            .h(px(ROW_CONTROL_SIZE))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(ROW_CONTROL_RADIUS))
            .text_size(px(11.5))
            .text_color(theme.text_muted)
            .when(enabled, |el| {
                el.cursor_pointer()
                    .tab_index(0)
                    .hover(|s| s.bg(crate::theme::ink(0.07)).text_color(theme.text))
                    .focus_visible(move |s| s.bg(accent.opacity(0.18)).text_color(accent))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |event, window, cx| {
                        cx.stop_propagation();
                        on_click(event, window, cx);
                    })
            })
            .when(!enabled, |el| el.opacity(0.45))
            .anchored_tooltip(crate::tooltip::Placement::Below, move |_, cx| {
                cx.new(|_| QueueActionTooltip {
                    label: tooltip.into(),
                })
                .into()
            })
            .tooltip_show_delay(std::time::Duration::from_millis(350))
            .child(if show_shortcut {
                div()
                    .child(if compact {
                        if cfg!(target_os = "macos") {
                            "⌘↵"
                        } else {
                            "⌃↵"
                        }
                    } else {
                        modifier_send_label(cfg!(target_os = "macos"))
                    })
                    .into_any_element()
            } else if compact {
                icon(icons::QUEUE_SEND)
                    .size(px(QUEUE_ICON_SIZE))
                    .text_color(theme.text_muted)
                    .into_any_element()
            } else {
                div()
                    .child(match action {
                        QueuePrimaryAction::Steer => "Steer",
                        QueuePrimaryAction::SendNext => "Send next",
                        QueuePrimaryAction::SendNow => "Send now",
                    })
                    .into_any_element()
            })
            .into_any_element()
    }

    /// Track the drop slot while a row is dragged over the list.
    /// Track the drop slot and the pointer (`pointer`: height in the rows'
    /// content) while a row is dragged over the list.
    fn update_queue_drag_over(
        &mut self,
        from: usize,
        over: usize,
        pointer: f32,
        cx: &mut Context<Self>,
    ) {
        match &mut self.queue_drag {
            Some(drag) if drag.from == from => {
                if drag.over != over {
                    drag.prev_over = drag.over;
                    drag.over = over;
                    drag.epoch = drag.epoch.wrapping_add(1);
                }
                if drag.pointer != pointer {
                    drag.pointer = pointer;
                    cx.notify();
                }
            }
            _ => {
                self.queue_drag = Some(QueueDragState {
                    from,
                    over,
                    prev_over: from,
                    epoch: 0,
                    pointer,
                    grab: (pointer - from as f32 * ROW_SLOT).clamp(0.0, ROW_HEIGHT),
                });
                cx.notify();
            }
        }
    }

    /// Restore a row whose pointer was released outside the queue's drop zone.
    fn cancel_queue_drag(&mut self, cx: &mut Context<Self>) {
        if self.queue_drag.take().is_some() {
            cx.notify();
        }
    }

    /// Move the row at `from` to `to`, optimistically here and for real on the
    /// doc (the watch frame is what everyone else sees).
    pub(crate) fn move_queued(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to {
            cx.notify();
            return;
        }
        let Some(id) = self
            .state
            .read(cx)
            .queue
            .get(from)
            .map(|item| item.id.clone())
        else {
            return;
        };
        self.state.update(cx, |state, cx| {
            if from < state.queue.len() {
                let item = state.queue.remove(from);
                state.queue.insert(to.min(state.queue.len()), item);
                cx.notify();
            }
        });
        self.queue_rpc(
            methods::MOVE_QUEUED_MESSAGE,
            serde_json::json!({ "id": id, "toIndex": to }),
            "Couldn't reorder the queue",
            cx,
        );
    }

    /// Cancel a queued message at its host. The row remains visible and inert
    /// until the host acknowledges winning the race against automatic drain.
    pub(crate) fn remove_queued(&mut self, id: String, cx: &mut Context<Self>) {
        if self.queue_removing.contains(&id) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let (chat_id, host_device_id, supported) = {
            let state = self.state.read(cx);
            let Some(chat_id) = state.selected_chat.clone() else {
                return;
            };
            let Some(host_device_id) = state.selected_chat_row().map(|chat| chat.device_id.clone())
            else {
                return;
            };
            let supported = state.chat_host_supports(
                &chat_id,
                zuse_protocol::capabilities::MESSAGE_QUEUE_ACTIONS_V1,
            );
            (chat_id, host_device_id, supported)
        };
        if !supported {
            self.failure = Some("The chat host does not support safe queue removal".into());
            cx.notify();
            return;
        }
        if self.editing_queued.as_deref() == Some(id.as_str()) {
            self.clear_queue_edit(cx);
        }
        self.queue_removing.insert(id.clone());
        self.queue_drag = None;
        cx.notify();

        let params = serde_json::json!({
            "chatId": chat_id,
            "id": id,
            "revision":self.state.read(cx).cloud_queue_revisions.get(&(chat_id.clone(),id.clone())),
            "targetDeviceId": host_device_id,
        });
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::REMOVE_QUEUED_MESSAGE, params)
                .await;
            this.update(cx, |composer, cx| {
                composer.queue_removing.remove(&id);
                let selected_matches =
                    composer.state.read(cx).selected_chat.as_deref() == Some(chat_id.as_str());
                match result {
                    Ok(reply)
                        if queue_mutation_acknowledged(methods::REMOVE_QUEUED_MESSAGE, &reply) =>
                    {
                        if selected_matches {
                            composer.state.update(cx, |state, cx| {
                                state.forget_queued(&id);
                                cx.notify();
                            });
                        }
                    }
                    Ok(reply) => {
                        tracing::debug!(
                            ?reply,
                            "queued message had already left the queue before removal"
                        );
                        if selected_matches {
                            composer.failure =
                                Some("That message had already left the queue".into());
                            composer
                                .state
                                .update(cx, |state, cx| state.refresh_selected_queue(cx));
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "host-authoritative queue removal failed");
                        if selected_matches {
                            composer.failure = Some("Couldn't remove the message".into());
                            composer
                                .state
                                .update(cx, |state, cx| state.refresh_selected_queue(cx));
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Send one now: the host stops the turn and hands this message over. Not
    /// optimistic — the row leaves the queue when the host has actually taken
    /// it, so a failed interrupt doesn't lose the text.
    pub(crate) fn send_queued_now(&mut self, id: String, cx: &mut Context<Self>) {
        if self.editing_queued.as_deref() == Some(id.as_str()) {
            self.clear_queue_edit(cx);
        }
        self.queue_rpc(
            methods::SEND_QUEUED_MESSAGE_NOW,
            serde_json::json!({ "id": id }),
            "Couldn't send that message",
            cx,
        );
    }

    /// Execute the same resolved action advertised on the row. Both pointer
    /// clicks and the empty-composer Enter gesture come through here.
    fn activate_queued_primary(
        &mut self,
        id: String,
        action: QueuePrimaryAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            QueuePrimaryAction::Steer | QueuePrimaryAction::SendNext => self.queue_rpc(
                methods::STEER_QUEUED_MESSAGE_NOW,
                serde_json::json!({ "id": id }),
                "Couldn't send that message",
                cx,
            ),
            QueuePrimaryAction::SendNow => self.send_queued_now(id, cx),
        }
    }

    /// Deliver a just-queued message into the live turn without interrupting
    /// it (direct steer, or the force-submit chord while the agent runs).
    /// Rows that could only be sent by interrupting stay queued.
    pub(crate) fn steer_queued_message(
        &mut self,
        chat_id: &str,
        id: String,
        cx: &mut Context<Self>,
    ) {
        let host_supports_actions = {
            let state = self.state.read(cx);
            if state.selected_chat.as_deref() != Some(chat_id) {
                return;
            }
            state.chat_host_supports(
                chat_id,
                zuse_protocol::capabilities::MESSAGE_QUEUE_ACTIONS_V1,
            )
        };
        let action = available_queue_primary_action(
            false,
            host_supports_actions && self.pickers().read(cx).steering_capability(cx).is_some(),
            false,
            self.pickers().read(cx).steers_mid_turn(cx),
        );
        if let Some(action @ (QueuePrimaryAction::Steer | QueuePrimaryAction::SendNext)) = action {
            self.activate_queued_primary(id, action, cx);
        }
    }

    /// Cmd/Ctrl+Enter on an empty composer activates the same action shown on
    /// the most recently queued row: steer text, or send attachments with an interrupt.
    /// An edit/review gate or an old chat host makes it a no-op.
    pub(crate) fn activate_latest_queued(&mut self, cx: &mut Context<Self>) {
        if self.editing_queued.is_some() {
            return;
        }
        let (id, delivery_blocked, host_supports_actions, has_attachments) = {
            let state = self.state.read(cx);
            let Some(chat_id) = state.selected_chat.as_deref() else {
                return;
            };
            let Some(item) = latest_queued_message(&state.queue) else {
                return;
            };
            (
                item.id.clone(),
                item.delivery_gate.is_some(),
                state.chat_host_supports(
                    chat_id,
                    zuse_protocol::capabilities::MESSAGE_QUEUE_ACTIONS_V1,
                ),
                !item.attachments.is_empty(),
            )
        };
        let Some(action) = available_queue_primary_action(
            delivery_blocked,
            host_supports_actions && self.pickers().read(cx).steering_capability(cx).is_some(),
            has_attachments,
            self.pickers().read(cx).steers_mid_turn(cx),
        ) else {
            return;
        };
        self.activate_queued_primary(id, action, cx);
    }

    /// Borrow the composer while the leased row reserves its queue position.
    pub(crate) fn begin_queue_edit(&mut self, id: String, cx: &mut Context<Self>) {
        if self.queue_edit_pending_id.is_some()
            || self.queue_edit_finishing
            || self.queue_edit_saving.is_some()
            || self.editing_queued.is_some()
            || !self.can_edit_queue_in_composer()
        {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let (chat_id, host_device_id, supported) = {
            let state = self.state.read(cx);
            let Some(chat_id) = state.selected_chat.clone() else {
                return;
            };
            let Some(host_device_id) = state.selected_chat_row().map(|chat| chat.device_id.clone())
            else {
                return;
            };
            let capability = zuse_protocol::capabilities::MESSAGE_QUEUE_EDIT_LEASE_V1;
            let supported = engine.engine_info().supports(capability)
                && state.chat_host_supports(&chat_id, capability);
            (chat_id, host_device_id, supported)
        };
        if !supported {
            self.failure = Some("Update the chat host to edit queued messages safely".into());
            cx.notify();
            return;
        }
        if !self.state.read(cx).queue.iter().any(|item| item.id == id) {
            return;
        }
        let owner_device_id = engine.engine_info().device_id.clone();
        let instance_id = self.queue_edit_instance_id.clone();
        self.queue_edit_pending_id = Some(id.clone());
        self.queue_drag = None;
        cx.notify();
        let params = serde_json::json!({
            "chatId": chat_id,
            "id": id,
            "revision":self.state.read(cx).cloud_queue_revisions.get(&(chat_id.clone(),id.clone())),
            "editorDeviceId": owner_device_id,
            "editorInstanceId": instance_id,
            "targetDeviceId": host_device_id,
        });
        let task = cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::BEGIN_QUEUED_MESSAGE_EDIT, params)
                .await;
            let mut loaded_attachments = Vec::new();
            let mut loaded_appshots = Vec::new();
            if let Ok(reply) = &result
                && reply.get("outcome").and_then(|v| v.as_str()) == Some("acquired")
            {
                let paths = reply.get("attachments")
                    .and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok());
                let mut load_failed = paths.is_none();
                for path in paths.unwrap_or_default() {
                    let loaded = if crate::attachments::is_image_path(&path) {
                        crate::attachments::read_attachment_image(
                            &engine, cx.background_executor(), Some(&host_device_id), &path,
                            None,
                        ).await.map(|loaded| crate::attachments::StagedAttachment {
                            id: uuid::Uuid::new_v4().to_string(),
                            mention: None,
                            name: loaded.name,
                            content: crate::attachments::AttachmentContent::Image(loaded.image),
                        })
                    } else {
                        crate::attachments::read_attachment_file(
                            &engine, cx.background_executor(), Some(&host_device_id), &path,
                        ).await
                    };
                    match loaded {
                        Some(staged) => loaded_attachments.push(staged),
                        None => { load_failed = true; break; }
                    }
                }
                if !load_failed {
                    let paths: Vec<String> = serde_json::from_value(reply["attachments"].clone()).unwrap_or_default();
                    match crate::appshots::restore_queued_appshots(
                        reply.get("text").and_then(|v| v.as_str()).unwrap_or_default(),
                        &paths, &loaded_attachments,
                    ) {
                        Ok((ordinary, shots)) => { loaded_attachments = ordinary; loaded_appshots = shots; }
                        Err(_) => { load_failed = true; }
                    }
                }
                if load_failed {
                    let _ = engine.client().call(methods::FINISH_QUEUED_MESSAGE_EDIT, serde_json::json!({
                        "chatId": chat_id, "id": id, "leaseId": reply.get("leaseId"),
                        "action": "cancel", "targetDeviceId": host_device_id,
                    })).await;
                    this.update(cx, |composer, cx| {
                        composer.queue_edit_pending_id = None;
                        composer.failure = Some("Couldn't load the queued attachments or Appshot context. Check the connection and update the chat host.".into());
                        cx.notify();
                    }).ok();
                    return;
                }
            }
            this.update(cx, |composer, cx| {
                composer.queue_edit_pending_id = None;
                match result {
                    Ok(reply)
                        if reply.get("outcome").and_then(|v| v.as_str()) == Some("acquired") =>
                    {
                        let Some(lease_id) = reply.get("leaseId").and_then(|v| v.as_str()) else {
                            composer.failure =
                                Some("The chat host returned an invalid edit lease".into());
                            cx.notify();
                            return;
                        };
                        let Some(base_text_hash) =
                            reply.get("baseTextHash").and_then(|v| v.as_str())
                        else {
                            composer.failure =
                                Some("The chat host returned an invalid edit lease".into());
                            cx.notify();
                            return;
                        };
                        let raw_text = reply
                            .get("text")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_string();
                        let attachments: Vec<String> = serde_json::from_value(reply["attachments"].clone()).unwrap_or_default();
                        let text = queue_visible_text(&raw_text, &attachments);
                        let text = if !attachments.is_empty() && crate::attachments::is_attachment_only_text(&text) {
                            String::new()
                        } else { text };
                        let selected_matches = composer.state.read(cx).selected_chat.as_deref()
                            == Some(chat_id.as_str());
                        if !selected_matches || !composer.can_edit_queue_in_composer() {
                            // Navigation or another composer action won acquisition. Release
                            // immediately; the expiry/review path is the backup.
                            let params = serde_json::json!({
                                "chatId": chat_id,
                                "id": id,
                                "leaseId": lease_id,
                                "action": "cancel",
                                "targetDeviceId": host_device_id,
                            });
                            let engine = engine.clone();
                            cx.spawn(async move |_, _| {
                                let _ = engine
                                    .client()
                                    .call(methods::FINISH_QUEUED_MESSAGE_EDIT, params)
                                    .await;
                            })
                            .detach();
                            return;
                        }
                        composer.editing_queued = Some(id.clone());
                        composer.queue_edit_lease_id = Some(lease_id.to_string());
                        composer.queue_edit_base_text_hash = Some(base_text_hash.to_string());
                        composer.queue_edit_revision=reply["revision"].as_i64();
                        composer.queue_edit_chat_id = Some(chat_id.clone());
                        composer.queue_edit_host_device_id = Some(host_device_id.clone());
                        composer.swap_in_queued_draft(
                            text,
                            std::mem::take(&mut loaded_attachments),
                            std::mem::take(&mut loaded_appshots),
                            cx,
                        );
                        composer.start_queue_edit_renewal(engine.clone(), cx);
                    }
                    Ok(reply)
                        if reply.get("outcome").and_then(|v| v.as_str()) == Some("locked") =>
                    {
                        composer.failure =
                            Some("That queued message is being edited on another device".into());
                    }
                    Ok(_) => {
                        composer.failure =
                            Some("That queued message is no longer available".into());
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "begin queue edit failed");
                        composer.failure =
                            Some("Connect to the chat host to edit this message".into());
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.queue_edit_task = Some(task);
    }

    /// Set the draft aside and fill the composer with a queued message.
    /// Restored attachments take the numbers of the chips that name them, so
    /// those chips stay live; the draft's own numbering waits with the draft.
    pub(crate) fn swap_in_queued_draft(
        &mut self,
        text: String,
        mut attachments: Vec<crate::attachments::StagedAttachment>,
        appshots: Vec<crate::appshots::CapturedAppshot>,
        cx: &mut Context<Self>,
    ) {
        self.queue_edit_draft = Some((
            self.input.read(cx).text().to_string(),
            self.attachments
                .remove(&self.current_key)
                .unwrap_or_default(),
            self.appshots.remove(&self.current_key).unwrap_or_default(),
        ));
        self.displace_attachment_draft();
        crate::attachments::pair_with_chips(&text, &mut attachments);
        self.attachments
            .insert(self.current_key.clone(), attachments);
        self.appshots.insert(self.current_key.clone(), appshots);
        self.focus_pending = true;
        self.input.update(cx, |input, cx| input.set_text(text, cx));
    }

    /// The text a queue edit saves: a chip whose attachment was removed is
    /// saved as its plain label.
    pub(crate) fn queue_edit_text(&self, cx: &gpui::App) -> String {
        let attached: Vec<u32> = self.staged().iter().filter_map(|att| att.mention).collect();
        zuse_protocol::attachment_mentions::demote_unattached_mentions(
            self.input.read(cx).text(),
            &attached,
        )
    }

    /// Save the composer into the existing row, including its attachments.
    /// An entirely empty composer removes the row.
    pub(crate) fn commit_queue_edit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.editing_queued.is_none() {
            return false;
        }
        if self
            .input
            .update(cx, |input, cx| input.finish_dictation(true, cx))
        {
            return true;
        }
        let text = self.queue_edit_text(cx);
        if !self.check_reference_delivery(&text, cx) {
            return true;
        }
        if text.trim().is_empty() && self.staged().is_empty() && self.staged_appshots().is_empty() {
            self.finish_queue_edit("discard", None, cx);
        } else if self.is_native_cloud() {
            self.save_cloud_queue_edit(text, cx);
        } else {
            self.finish_queue_edit("commit", Some(text), cx);
        }
        true
    }

    /// Escape out of an edit, leaving the row as it was.
    pub(crate) fn cancel_queue_edit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.editing_queued.is_none() {
            return false;
        }
        self.input.update(cx, |input, _| input.cancel_dictation());
        self.finish_queue_edit("cancel", None, cx);
        true
    }

    pub(crate) fn clear_queue_edit(&mut self, cx: &mut Context<Self>) {
        self.release_queue_edit_best_effort(cx);
        self.clear_queue_edit_local(cx);
    }

    pub(crate) fn clear_queue_edit_local(&mut self, cx: &mut Context<Self>) {
        self.editing_queued = None;
        self.queue_edit_lease_id = None;
        self.queue_edit_base_text_hash = None;
        self.queue_edit_revision = None;
        self.queue_edit_chat_id = None;
        self.queue_edit_host_device_id = None;
        self.queue_edit_pending_id = None;
        self.queue_edit_finishing = false;
        self.input.update(cx, |input, cx| {
            input.cancel_dictation();
            input.read_only = false;
            cx.notify();
        });
        self.queue_edit_task = None;
        self.queue_edit_renew_task = None;
        self.restore_attachment_draft();
        if let Some((text, attachments, appshots)) = self.queue_edit_draft.take() {
            self.appshots.insert(self.current_key.clone(), appshots);
            self.input.update(cx, |input, cx| input.set_text(text, cx));
            self.attachments
                .insert(self.current_key.clone(), attachments);
        }
        self.focus_pending = true;
        cx.notify();
    }

    fn finish_queue_edit(
        &mut self,
        action: &'static str,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.queue_edit_finishing {
            return;
        }
        let (Some(id), Some(lease_id), Some(chat_id), Some(host_device_id), Some(engine)) = (
            self.editing_queued.clone(),
            self.queue_edit_lease_id.clone(),
            self.queue_edit_chat_id.clone(),
            self.queue_edit_host_device_id.clone(),
            self.state.read(cx).engine().cloned(),
        ) else {
            self.failure = Some("The edit lease was lost; your text is still in the editor".into());
            cx.notify();
            return;
        };
        let expected = self.queue_edit_base_text_hash.clone();
        let mut staged = self.staged().to_vec();
        let staged_appshots = self.staged_appshots().to_vec();
        staged.extend(staged_appshots.iter().map(|shot| shot.screenshot.clone()));
        let mut params = serde_json::json!({
            "chatId": chat_id,
            "id": id,
            "leaseId": lease_id,
            "action": action,
            "text": text,
            "expectedTextHash": expected,
            "revision":self.queue_edit_revision,
            "targetDeviceId": host_device_id,
        });
        self.queue_edit_finishing = true;
        self.input.update(cx, |input, cx| {
            input.cancel_dictation();
            input.read_only = true;
            cx.notify();
        });
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let result = async {
                if action == "commit" {
                    let mut paths = Vec::new();
                    for attachment in &staged {
                        let path = crate::attachments::upload_attachment(
                            &engine, cx.background_executor(), Some(&host_device_id),
                            &uuid::Uuid::new_v4().to_string(), attachment, None,
                        ).await.map_err(|err| err.to_string())?;
                        paths.push(path);
                    }
                    let appshot_paths = staged.iter().zip(&paths)
                        .map(|(attachment, path)| (attachment.id.clone(), path.clone())).collect();
                    params["text"] = crate::appshots::with_appshots(
                        params["text"].as_str().unwrap_or_default(), &staged_appshots, &appshot_paths,
                    ).into();
                    if params["text"].as_str().is_some_and(|text| text.trim().is_empty()) && !paths.is_empty() {
                        params["text"] = crate::attachments::attachment_only_text(&paths).into();
                    }
                    params["attachments"] = serde_json::json!(paths);
                }
                crate::attachments::call_with_timeout(
                    &engine, cx.background_executor(), methods::FINISH_QUEUED_MESSAGE_EDIT,
                    params, std::time::Duration::from_secs(30),
                ).await.map_err(|err| err.to_string())
            }.await;
            this.update(cx, |composer, cx| {
                composer.queue_edit_finishing = false;
                composer.input.update(cx, |input, cx| { input.read_only = false; cx.notify(); });
                match result {
                    Ok(reply) => match reply.get("outcome").and_then(|v| v.as_str()) {
                        Some("committed" | "cancelled" | "discarded" | "released") => {
                            composer.clear_queue_edit_local(cx);
                            return;
                        }
                        Some("conflict") => {
                            composer.failure = Some(
                                "This message changed on another device; your edit was kept locally".into(),
                            );
                        }
                        Some("missing") => {
                            composer.failure = Some(
                                "The queued message was removed; your edit was kept locally".into(),
                            );
                        }
                        _ => {
                            composer.failure = Some(
                                "The edit lease changed; your text is still in the editor".into(),
                            );
                        }
                    },
                    Err(err) => {
                        tracing::warn!(error = %err, "finish queue edit failed");
                        composer.failure = Some(
                            "Couldn't reach the chat host; your edit is still in the editor".into(),
                        );
                    }
                }
                cx.notify();
            }).ok();
        });
        self.queue_edit_task = Some(task);
    }

    /// Save a cloud chat's edit. Its files go straight to the computer, never
    /// to server storage, which can mean waking it first; so the edit leaves
    /// the composer at once (the row shows the new text, the draft returns and
    /// Send stays free) and the lease keeps renewing behind it. If the files
    /// or the save fail, the edit comes back with its text and files and the
    /// error, under the same lease.
    pub(crate) fn save_cloud_queue_edit(&mut self, text: String, cx: &mut Context<Self>) {
        if self.queue_edit_finishing || self.queue_edit_saving.is_some() {
            return;
        }
        let (Some(id), Some(lease_id), Some(chat_id), Some(host_device_id)) = (
            self.editing_queued.clone(),
            self.queue_edit_lease_id.clone(),
            self.queue_edit_chat_id.clone(),
            self.queue_edit_host_device_id.clone(),
        ) else {
            self.failure = Some("The edit lease was lost; your text is still in the editor".into());
            cx.notify();
            return;
        };
        let lease = CloudQueueEdit {
            id: id.clone(),
            lease_id: lease_id.clone(),
            base_text_hash: self.queue_edit_base_text_hash.clone(),
            revision: self.queue_edit_revision,
            chat_id: chat_id.clone(),
            host_device_id: host_device_id.clone(),
            text: text.clone(),
            files: self.staged().to_vec(),
            appshots: self.staged_appshots().to_vec(),
        };
        let mut params = serde_json::json!({
            "chatId": chat_id,
            "id": id,
            "leaseId": lease_id,
            "action": "commit",
            "text": text,
            "expectedTextHash": lease.base_text_hash,
            "revision": lease.revision,
            "targetDeviceId": host_device_id,
        });
        let mut staged = lease.files.clone();
        staged.extend(lease.appshots.iter().map(|shot| shot.screenshot.clone()));
        let appshots = lease.appshots.clone();
        // The row shows the edit now; the queue's next update confirms it.
        if !text.trim().is_empty() {
            self.state.update(cx, |state, _| {
                if let Some(row) = state.queue.iter_mut().find(|row| row.id == id) {
                    row.text = text.clone();
                }
            });
        }
        let renewal = self.queue_edit_renew_task.take();
        self.failure = None;
        self.clear_queue_edit_local(cx);
        self.queue_edit_saving = Some(cx.spawn(async move |this, cx| {
            // Renewal keeps the row out of delivery while the files travel.
            let renewal = renewal;
            let result: Result<serde_json::Value, String> = async {
                let engine = match crate::composer::cloud::computer_engine(&this, cx).await {
                    Ok(engine) => engine,
                    Err(crate::composer::cloud::ComputerWait::Gone) => {
                        return Err(String::new());
                    }
                    Err(crate::composer::cloud::ComputerWait::TimedOut) => {
                        return Err(crate::composer::cloud::COMPUTER_TIMEOUT.into());
                    }
                };
                let paths = crate::composer::cloud::upload_to_computer(
                    &engine,
                    cx.background_executor(),
                    &staged,
                )
                .await?;
                let appshot_paths = staged
                    .iter()
                    .zip(&paths)
                    .map(|(attachment, path)| (attachment.id.clone(), path.clone()))
                    .collect();
                params["text"] = crate::appshots::with_appshots(
                    params["text"].as_str().unwrap_or_default(),
                    &appshots,
                    &appshot_paths,
                )
                .into();
                if params["text"]
                    .as_str()
                    .is_some_and(|text| text.trim().is_empty())
                    && !paths.is_empty()
                {
                    params["text"] = crate::attachments::attachment_only_text(&paths).into();
                }
                params["attachments"] = serde_json::json!(paths);
                crate::attachments::call_with_timeout(
                    &engine,
                    cx.background_executor(),
                    methods::FINISH_QUEUED_MESSAGE_EDIT,
                    params,
                    std::time::Duration::from_secs(30),
                )
                .await
                .map_err(|err| format!("Couldn't save the edit: {err}"))
            }
            .await;
            let _ = this.update(cx, |composer, cx| {
                composer.queue_edit_saving = None;
                let error = match result {
                    Ok(reply) => match reply.get("outcome").and_then(|v| v.as_str()) {
                        Some("committed") => {
                            cx.notify();
                            return;
                        }
                        Some("conflict") => {
                            "This message changed on another device; your edit was kept locally"
                                .to_owned()
                        }
                        Some("missing") => {
                            "The queued message was removed; your edit was kept locally".to_owned()
                        }
                        _ => "The edit lease changed; your text is still in the editor".to_owned(),
                    },
                    Err(error) if error.is_empty() => return,
                    Err(error) => error,
                };
                tracing::warn!(error = %error, "cloud queue edit save failed");
                composer.restore_cloud_queue_edit(lease, renewal, error, cx);
            });
        }));
    }

    /// Bring a cloud edit that couldn't be saved back into the composer, with
    /// its text, files and lease, and say why.
    pub(crate) fn restore_cloud_queue_edit(
        &mut self,
        edit: CloudQueueEdit,
        renewal: Option<gpui::Task<()>>,
        error: String,
        cx: &mut Context<Self>,
    ) {
        self.failure = Some(error.into());
        if self.editing_queued.is_some()
            || self.queue_edit_pending_id.is_some()
            || self.state.read(cx).selected_chat.as_deref() != Some(edit.chat_id.as_str())
        {
            cx.notify();
            return;
        }
        self.editing_queued = Some(edit.id);
        self.queue_edit_lease_id = Some(edit.lease_id);
        self.queue_edit_base_text_hash = edit.base_text_hash;
        self.queue_edit_revision = edit.revision;
        self.queue_edit_chat_id = Some(edit.chat_id);
        self.queue_edit_host_device_id = Some(edit.host_device_id);
        self.swap_in_queued_draft(edit.text, edit.files, edit.appshots, cx);
        match renewal {
            Some(task) => self.queue_edit_renew_task = Some(task),
            None => {
                if let Some(engine) = self.state.read(cx).engine().cloned() {
                    self.start_queue_edit_renewal(engine, cx);
                }
            }
        }
        cx.notify();
    }

    fn start_queue_edit_renewal(
        &mut self,
        engine: crate::state::EngineHandle,
        cx: &mut Context<Self>,
    ) {
        let (Some(id), Some(lease_id), Some(chat_id), Some(host_device_id)) = (
            self.editing_queued.clone(),
            self.queue_edit_lease_id.clone(),
            self.queue_edit_chat_id.clone(),
            self.queue_edit_host_device_id.clone(),
        ) else {
            return;
        };
        self.queue_edit_renew_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(20))
                    .await;
                let params = serde_json::json!({
                    "chatId": chat_id,
                    "id": id,
                    "leaseId": lease_id,
                    "targetDeviceId": host_device_id,
                });
                match engine
                    .client()
                    .call(methods::RENEW_QUEUED_MESSAGE_EDIT, params)
                    .await
                {
                    Ok(reply)
                        if reply.get("outcome").and_then(|v| v.as_str()) == Some("renewed") => {}
                    Ok(_) => {
                        this.update(cx, |composer, cx| {
                            composer.failure = Some(
                                "Edit protection expired; review this message before sending"
                                    .into(),
                            );
                            cx.notify();
                        })
                        .ok();
                        break;
                    }
                    Err(err) => {
                        tracing::debug!(error = %err, "queue edit heartbeat failed");
                        // A transient miss is tolerated by the 60s lease. Keep
                        // trying; the host fails closed if all attempts miss.
                    }
                }
            }
        }));
    }

    fn release_queue_edit_best_effort(&self, cx: &mut Context<Self>) {
        let (Some(id), Some(lease_id), Some(chat_id), Some(host_device_id), Some(engine)) = (
            self.editing_queued.clone(),
            self.queue_edit_lease_id.clone(),
            self.queue_edit_chat_id.clone(),
            self.queue_edit_host_device_id.clone(),
            self.state.read(cx).engine().cloned(),
        ) else {
            return;
        };
        let params = serde_json::json!({
            "chatId": chat_id,
            "id": id,
            "leaseId": lease_id,
            "action": "cancel",
            "targetDeviceId": host_device_id,
        });
        cx.spawn(async move |_, _| {
            let _ = engine
                .client()
                .call(methods::FINISH_QUEUED_MESSAGE_EDIT, params)
                .await;
        })
        .detach();
    }

    /// Fire one queue mutation at the chat's doc host.
    fn queue_rpc(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        failure: &'static str,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            method,
            methods::SEND_QUEUED_MESSAGE_NOW | methods::STEER_QUEUED_MESSAGE_NOW
        ) && self.state.read(cx).configuration_blocked()
        {
            self.failure = Some(
                "Confirm this chat's saved choices before delivering a queued message.".into(),
            );
            cx.notify();
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let (chat_id, host_device_id, host_supports_action) = {
            let state = self.state.read(cx);
            let Some(chat_id) = state.selected_chat.clone() else {
                return;
            };
            let host = queue_action_needs_host(method)
                .then(|| state.selected_chat_row().map(|chat| chat.device_id.clone()))
                .flatten();
            let supported = !queue_action_needs_host(method)
                || state.chat_host_supports(
                    &chat_id,
                    zuse_protocol::capabilities::MESSAGE_QUEUE_ACTIONS_V1,
                );
            (chat_id, host, supported)
        };
        if !host_supports_action {
            self.failure = Some("The chat host does not support queue actions".into());
            cx.notify();
            return;
        }
        let pending_message = matches!(
            method,
            methods::SEND_QUEUED_MESSAGE_NOW | methods::STEER_QUEUED_MESSAGE_NOW
        )
        .then(|| {
            params
                .get("id")
                .and_then(|id| id.as_str())
                .map(str::to_owned)
        })
        .flatten();
        if let Some(id) = &pending_message {
            self.state.update(cx, |state, cx| {
                state.begin_pending_send(&chat_id, id, chrono::Utc::now());
                cx.notify();
            });
        }
        let mut params = params;
        if let Some(queue_id) = params["id"].as_str() {
            if let Some(revision) = self
                .state
                .read(cx)
                .cloud_queue_revisions
                .get(&(chat_id.clone(), queue_id.to_owned()))
            {
                params["revision"] = serde_json::json!(revision);
            }
        }
        if let Some(object) = params.as_object_mut() {
            object.insert("chatId".into(), serde_json::Value::String(chat_id.clone()));
            if let Some(host) = host_device_id {
                object.insert("targetDeviceId".into(), serde_json::Value::String(host));
            }
        }
        // Detached, not held: these are independent one-shot mutations, and
        // parking them in a single slot meant the next arrow tap dropped — and
        // so cancelled — the move still in flight, leaving the optimistic list
        // showing an order the doc never got.
        cx.spawn(
            async move |this, cx| match engine.client().call(method, params).await {
                Ok(reply) if queue_mutation_acknowledged(method, &reply) => {
                    // The host has adopted this message. Clear even if the
                    // user switched chats and its transcript is no longer watched.
                    if let Some(id) = &pending_message {
                        this.update(cx, |composer, cx| {
                            composer.state.update(cx, |state, cx| {
                                state.end_pending_send(&chat_id, id);
                                cx.notify();
                            });
                        })
                        .ok();
                    }
                }
                Ok(reply) => {
                    tracing::debug!(
                        method,
                        ?reply,
                        "queue mutation was not applied; reconciling"
                    );
                    this.update(cx, |composer, cx| {
                        if let Some(id) = &pending_message {
                            composer.state.update(cx, |state, cx| {
                                state.end_pending_send(&chat_id, id);
                                cx.notify();
                            });
                        }
                        composer
                            .state
                            .update(cx, |state, cx| state.refresh_selected_queue(cx));
                    })
                    .ok();
                }
                Err(err) => {
                    tracing::warn!(method, error = %err, "queue mutation failed");
                    this.update(cx, |composer, cx| {
                        if let Some(id) = &pending_message {
                            composer.state.update(cx, |state, cx| {
                                state.end_pending_send(&chat_id, id);
                                cx.notify();
                            });
                        }
                        let error = err.to_string();
                        if method == methods::STEER_QUEUED_MESSAGE_NOW
                            && steer_kept_queued(&error)
                            && let Some(id) = &pending_message
                        {
                            // It chose other agent settings than the running
                            // turn: it stays queued and sends when the turn
                            // ends. A quiet note, not a failure.
                            composer.queued_after_turn = Some((chat_id.clone(), id.clone()));
                            // An earlier failure of this same delivery is superseded.
                            if composer.failure.as_ref().is_some_and(|shown| {
                                let shown = shown.to_string();
                                shown == failure
                                    || shown == queue_action_failure_message(&error, failure)
                            }) {
                                composer.failure = None;
                            }
                        } else {
                            composer.failure =
                                Some(queue_action_failure_message(&error, failure).into());
                        }
                        composer
                            .state
                            .update(cx, |state, cx| state.refresh_selected_queue(cx));
                        cx.notify();
                    })
                    .ok();
                }
            },
        )
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use zuse_rpc::methods;

    use super::{
        PANEL_PAD_TOP, QueuePrimaryAction, ROW_SLOT, available_queue_primary_action,
        latest_queued_message, one_line, queue_action_failure_message, queue_action_needs_host,
        queue_drag_offsets, queue_drop_index, queue_latest_shortcut_visible, queue_lifted_top,
        queue_mutation_acknowledged, queue_visible_text, queued_after_turn_visible,
        steer_kept_queued, visible_queue_rows,
    };

    #[test]
    fn a_steer_kept_queued_is_a_quiet_note_while_its_turn_runs() {
        let refusal = zuse_rpc::RpcError::Failed("This queued message uses different agent settings, or the active settings could not be verified. It is still queued. Stop the current turn and use Send now, or let it run afterward.".into());
        assert!(steer_kept_queued(&refusal.to_string()));
        assert!(!steer_kept_queued("The cloud action was not confirmed."));
        let hint = ("chat".to_owned(), "queued".to_owned());
        let rows = || ["other", "queued"].into_iter();
        assert!(queued_after_turn_visible(
            Some(&hint),
            Some("chat"),
            true,
            rows()
        ));
        // It goes once the turn ends, the message leaves the queue, or
        // another chat is in front.
        assert!(!queued_after_turn_visible(
            Some(&hint),
            Some("chat"),
            false,
            rows()
        ));
        assert!(!queued_after_turn_visible(
            Some(&hint),
            Some("chat"),
            true,
            ["other"].into_iter()
        ));
        assert!(!queued_after_turn_visible(
            Some(&hint),
            Some("elsewhere"),
            true,
            rows()
        ));
        assert!(!queued_after_turn_visible(None, Some("chat"), true, rows()));
    }

    #[test]
    fn selected_queue_steer_refusal_keeps_actionable_recovery_without_exposing_other_errors() {
        let error=zuse_rpc::RpcError::Failed("This queued message uses different agent settings, or the active settings could not be verified. It is still queued.".into());
        let message =
            queue_action_failure_message(&error.to_string(), "Couldn't steer this message");
        assert!(message.contains("still queued"));
        assert!(message.contains("Stop the current turn"));
        assert!(message.contains("Send now"));
        assert_eq!(
            queue_action_failure_message("untrusted server detail", "Couldn't steer this message"),
            "Couldn't steer this message"
        );
    }

    #[test]
    fn queue_preview_work_follows_the_visible_rows() {
        assert_eq!(visible_queue_rows(0.0, ROW_SLOT * 3.0, 1000), 0..4);
        assert_eq!(
            visible_queue_rows(-ROW_SLOT * 20.0, ROW_SLOT * 3.0, 1000),
            20..24
        );
        assert_eq!(
            visible_queue_rows(-ROW_SLOT * 20.0, ROW_SLOT * 3.0, 0),
            0..0
        );
    }

    #[test]
    fn available_primary_action_obeys_row_and_host_gates() {
        assert_eq!(
            available_queue_primary_action(false, true, false, false),
            Some(QueuePrimaryAction::SendNext)
        );
        assert_eq!(
            available_queue_primary_action(false, true, true, true),
            Some(QueuePrimaryAction::SendNow)
        );
        assert_eq!(
            available_queue_primary_action(false, true, false, true),
            Some(QueuePrimaryAction::Steer)
        );
        assert_eq!(
            available_queue_primary_action(true, true, false, true),
            None
        );
        assert_eq!(
            available_queue_primary_action(false, false, false, true),
            None
        );
    }

    #[test]
    fn queue_shortcut_only_appears_on_the_actionable_latest_row_when_revealed() {
        assert!(!queue_latest_shortcut_visible(0, 2, true, true));
        assert!(queue_latest_shortcut_visible(1, 2, true, true));
        assert!(!queue_latest_shortcut_visible(1, 2, false, true));
        assert!(!queue_latest_shortcut_visible(1, 2, true, false));
        assert!(!queue_latest_shortcut_visible(0, 0, true, true));
    }

    #[test]
    fn queue_shortcut_targets_the_most_recently_added_row() {
        let items = vec![
            zuse_doc::QueuedMessage::new("older", "first", "device"),
            zuse_doc::QueuedMessage::new("newer", "second", "device"),
        ];
        assert_eq!(latest_queued_message(&items).unwrap().id, "newer");
        assert!(latest_queued_message(&[]).is_none());
    }

    #[test]
    fn host_authoritative_queue_actions_route_to_the_host() {
        assert!(queue_action_needs_host(methods::SEND_QUEUED_MESSAGE_NOW));
        assert!(queue_action_needs_host(methods::STEER_QUEUED_MESSAGE_NOW));
        assert!(queue_action_needs_host(methods::REMOVE_QUEUED_MESSAGE));
        assert!(queue_action_needs_host(methods::BEGIN_QUEUED_MESSAGE_EDIT));
        assert!(queue_action_needs_host(methods::RENEW_QUEUED_MESSAGE_EDIT));
        assert!(queue_action_needs_host(methods::FINISH_QUEUED_MESSAGE_EDIT));
        assert!(!queue_action_needs_host(methods::QUEUE_MESSAGE));
        assert!(!queue_action_needs_host(methods::UPDATE_QUEUED_MESSAGE));
        assert!(!queue_action_needs_host(methods::MOVE_QUEUED_MESSAGE));
    }

    #[test]
    fn mutation_acknowledgements_detect_conflicts_and_malformed_replies() {
        assert!(queue_mutation_acknowledged(
            methods::MOVE_QUEUED_MESSAGE,
            &serde_json::json!({ "changed": true })
        ));
        assert!(!queue_mutation_acknowledged(
            methods::MOVE_QUEUED_MESSAGE,
            &serde_json::json!({ "changed": false })
        ));
        assert!(!queue_mutation_acknowledged(
            methods::REMOVE_QUEUED_MESSAGE,
            &serde_json::json!({})
        ));
        assert!(queue_mutation_acknowledged(
            methods::SEND_QUEUED_MESSAGE_NOW,
            &serde_json::json!({ "sent": true })
        ));
    }

    #[test]
    fn the_whole_panel_maps_to_a_clamped_queue_drop_slot() {
        assert_eq!(queue_drop_index(0.0, 2), 0, "top pad targets the head");
        assert_eq!(queue_drop_index(PANEL_PAD_TOP + ROW_SLOT - 0.1, 2), 0);
        assert_eq!(queue_drop_index(PANEL_PAD_TOP + ROW_SLOT, 2), 1);
        assert_eq!(queue_drop_index(10_000.0, 2), 1);
    }

    #[test]
    fn the_lifted_row_follows_the_pointer_within_the_list() {
        // Grabbed 10px into the row, the copy's top stays 10px above the pointer.
        assert_eq!(queue_lifted_top(ROW_SLOT + 30.0, 10.0, 3), ROW_SLOT + 20.0);
        // It never leaves the list above the first slot or below the last.
        assert_eq!(queue_lifted_top(-40.0, 10.0, 3), 0.0);
        assert_eq!(queue_lifted_top(10.0 * ROW_SLOT, 10.0, 3), 2.0 * ROW_SLOT);
        assert_eq!(queue_lifted_top(50.0, 10.0, 1), 0.0);
    }

    #[test]
    fn drag_offsets_move_the_real_row_and_open_its_destination() {
        assert_eq!(queue_drag_offsets(0, 0, 0, 2), (0.0, 2.0 * ROW_SLOT));
        assert_eq!(queue_drag_offsets(1, 0, 0, 2), (0.0, -ROW_SLOT));
        assert_eq!(queue_drag_offsets(2, 0, 0, 2), (0.0, -ROW_SLOT));

        // Moving the pointer back one slot restarts only the rows whose
        // visual destination actually changed.
        assert_eq!(queue_drag_offsets(0, 0, 2, 1), (2.0 * ROW_SLOT, ROW_SLOT));
        assert_eq!(queue_drag_offsets(1, 0, 2, 1), (-ROW_SLOT, -ROW_SLOT));
        assert_eq!(queue_drag_offsets(2, 0, 2, 1), (-ROW_SLOT, 0.0));
    }

    /// A row is one line tall, so a multi-line message has to read as one line
    /// — otherwise the panel's rows stop lining up.
    #[test]
    fn rows_flatten_multi_line_messages() {
        assert_eq!(
            one_line("fix the test\n\nthen ship it").as_ref(),
            "fix the test then ship it"
        );
        assert_eq!(one_line("  spaced   out  ").as_ref(), "spaced out");
    }

    #[test]
    fn appshot_context_is_hidden_in_clean_and_legacy_queue_rows() {
        let shot = crate::appshots::tests::shot();
        let paths: Vec<String> = vec!["/host/image.png".into()];
        for user_text in ["inspect this", ""] {
            let body = crate::appshots::with_appshots(
                user_text,
                &[shot.clone()],
                &std::collections::HashMap::from([(shot.screenshot.id.clone(), paths[0].clone())]),
            );
            let expected = if user_text.is_empty() {
                crate::attachments::ATTACHMENT_ONLY_TEXT
            } else {
                user_text
            };
            assert_eq!(queue_visible_text(&body, &paths), expected);
            assert_eq!(
                queue_visible_text(&crate::attachments::with_attachments(&body, &paths), &paths),
                expected
            );
        }
    }

    #[test]
    fn attachment_labels_decode_app_names_and_preserve_ordinary_images() {
        let shot = crate::appshots::tests::shot();
        let paths = vec![
            "/tmp/shot & detail.png".to_owned(),
            "/tmp/reference.png".to_owned(),
        ];
        let mut shot = shot;
        shot.app_name = "Notes & Ideas".into();
        let body = crate::appshots::with_appshots(
            "look",
            &[shot.clone()],
            &[(shot.screenshot.id.clone(), paths[0].clone())]
                .into_iter()
                .collect(),
        );
        assert_eq!(
            super::queue_attachment_labels(&body, &paths),
            vec!["Notes & Ideas Appshot", "reference.png"]
        );
        assert_eq!(
            super::queue_attachment_labels(&body, &["/tmp/other.png".into()]),
            vec!["other.png"]
        );
        let malformed = format!("\n\n{}\n<appshot", crate::appshots::CONTEXT_MARKER);
        assert_eq!(
            super::queue_attachment_labels(&malformed, &paths),
            vec!["shot & detail.png", "reference.png"]
        );
    }

    /// Filenames are no longer printed in the row, so every attachment folded
    /// into the "+N" chip must still be named by its tooltip.
    #[test]
    fn overflow_chip_names_every_hidden_attachment() {
        let labels = ["a.png", "Notes Appshot", "c.png"].map(String::from);
        assert_eq!(
            super::queue_hidden_attachments_label(&labels, 1).as_deref(),
            Some("2 more: Notes Appshot · c.png")
        );
        assert_eq!(super::queue_hidden_attachments_label(&labels, 3), None);
        assert_eq!(super::queue_hidden_attachments_label(&labels, 5), None);
        assert_eq!(super::queue_hidden_attachments_label(&[], 2), None);
    }

    /// A row's text without the room reserved for chip icons and padding.
    fn plain(display: &gpui::SharedString) -> String {
        display
            .replace('\u{a0}', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn kinds(spans: &[crate::composer::SentMentionSpan]) -> Vec<crate::composer::ChipKind> {
        spans.iter().map(|span| span.kind).collect()
    }

    /// Rows label references the way the transcript does, never as raw
    /// `zuse-invoke:`/`zuse-file:` links, and still hide attachment trailers.
    #[test]
    fn queue_rows_label_commands_skills_and_files() {
        use crate::composer::ChipKind;
        use zuse_protocol::invocation::Invocation;
        let command = Invocation::Command {
            name: "compact".into(),
        }
        .link();
        let skill = Invocation::Skill {
            name: "review-pr".into(),
            path: "/skills/review-pr/SKILL.md".into(),
            command: None,
        }
        .link();
        let file = zuse_protocol::file_mentions::local_file_link("src/queue.rs", false);
        let text = format!("{command} then {skill}\non {file}");
        let (display, spans) = super::queue_row_text(&text, &[]);
        assert_eq!(plain(&display), "compact then review-pr on queue.rs");
        assert_eq!(
            kinds(&spans),
            [ChipKind::Command, ChipKind::Skill, ChipKind::File]
        );
        // Every chip span lies inside the row's text, line breaks included.
        assert!(spans.iter().all(|span| span.range.end <= display.len()));
        assert!(!display.contains('\n'));

        let paths = vec!["/tmp/image.png".to_string()];
        let legacy = crate::attachments::with_attachments(&command, &paths);
        assert_eq!(plain(&super::queue_row_text(&legacy, &paths).0), "compact");
        let (display, spans) = super::queue_row_text("plain  text", &[]);
        assert_eq!(display.as_ref(), "plain text");
        assert!(spans.is_empty());
    }

    /// A queued message with attachment chips shows them as chips in its row,
    /// and an attachments-only message names what it holds.
    #[test]
    fn queue_rows_label_attachment_chips_and_file_only_sends() {
        use zuse_protocol::attachment_mentions::attachment_mention_link;
        let paths = vec![
            "/uploads/ab12cd34-Image_1.png".to_string(),
            "/uploads/ef56ab78-notes.md".to_string(),
        ];
        let text = format!(
            "compare {} and {}",
            attachment_mention_link(1, None),
            attachment_mention_link(2, Some("notes.md"))
        );
        let (display, spans) = super::queue_row_text(&text, &paths);
        assert_eq!(plain(&display), "compare Image 1 and notes.md");
        assert_eq!(
            kinds(&spans),
            [
                crate::composer::ChipKind::Image,
                crate::composer::ChipKind::File
            ]
        );

        let files = vec!["/uploads/ef56ab78-notes.md".to_string()];
        assert_eq!(
            queue_visible_text("", &files),
            crate::attachments::FILE_ATTACHMENT_ONLY_TEXT
        );
        let mixed = vec!["/a/cat.png".to_string(), "/a/notes.md".to_string()];
        assert_eq!(
            queue_visible_text("", &mixed),
            crate::attachments::FILE_ATTACHMENT_ONLY_TEXT
        );
        let images = vec!["/a/cat.png".to_string()];
        assert_eq!(
            queue_visible_text("", &images),
            crate::attachments::ATTACHMENT_ONLY_TEXT
        );
        // A legacy trailer on a files-only row is hidden like an image one.
        let legacy = crate::attachments::with_attachments("", &files);
        assert_eq!(
            queue_visible_text(&legacy, &files),
            crate::attachments::FILE_ATTACHMENT_ONLY_TEXT
        );
    }

    #[test]
    fn legacy_attachment_trailers_are_hidden_from_queue_text() {
        let paths = vec!["/tmp/image.png".to_string()];
        let legacy = crate::attachments::with_attachments("inspect this", &paths);
        assert_eq!(queue_visible_text(&legacy, &paths), "inspect this");

        let image_only = crate::attachments::with_attachments("", &paths);
        assert_eq!(
            queue_visible_text(&image_only, &paths),
            crate::attachments::ATTACHMENT_ONLY_TEXT
        );
        assert_eq!(
            queue_visible_text("literal user text", &paths),
            "literal user text"
        );
    }
}

#[cfg(test)]
mod scroll_tests {
    use super::*;
    use gpui::{AppContext, ScrollHandle, TestAppContext, point};

    struct QueueScrollTestView {
        queue: ScrollHandle,
        transcript: ScrollHandle,
        count: usize,
    }

    impl Render for QueueScrollTestView {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(
                    div()
                        .id("transcript-underlay")
                        .absolute()
                        .inset_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.transcript)
                        .child(div().h(px(2000.0))),
                )
                .child(
                    div().absolute().bottom_0().w_full().child(
                        queue_panel_surface(Theme::of(cx), false).child(queue_rows(
                            &self.queue,
                            px(180.0),
                            (0..self.count)
                                .map(|_| div().h(px(ROW_HEIGHT)).flex_none().into_any_element()),
                            None,
                        )),
                    ),
                )
        }
    }

    #[derive(Clone)]
    struct TestDrag;

    impl Render for TestDrag {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            gpui::Empty
        }
    }

    /// The conversation's drop zone behind the tray, a drag source above it,
    /// and the tray along the bottom.
    struct TrayDropTestView {
        dropped: std::rc::Rc<std::cell::Cell<bool>>,
        /// The fix: the tray stops occluding while a drag is in flight.
        yield_to_drops: bool,
    }

    impl Render for TrayDropTestView {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let dropped = self.dropped.clone();
            let dragging = self.yield_to_drops && cx.has_active_drag();
            div()
                .id("drop-zone")
                .size_full()
                .on_drop::<TestDrag>(move |_, _, _| dropped.set(true))
                .child(
                    div()
                        .id("drag-source")
                        .debug_selector(|| "drag-source".into())
                        .size(px(40.0))
                        .on_drag(TestDrag, |_, _, _, cx| cx.new(|_| TestDrag)),
                )
                .child(
                    div().absolute().bottom_0().w_full().child(
                        queue_panel_surface(Theme::of(cx), dragging)
                            .debug_selector(|| "tray".into())
                            .h(px(120.0)),
                    ),
                )
        }
    }

    #[gpui::test]
    fn drops_on_the_tray_reach_the_drop_zone_beneath_it(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::default()));
        for yield_to_drops in [true, false] {
            let dropped = std::rc::Rc::new(std::cell::Cell::new(false));
            let (_, cx) = cx.add_window_view(|_, _| TrayDropTestView {
                dropped: dropped.clone(),
                yield_to_drops,
            });
            cx.simulate_resize(gpui::size(px(400.0), px(400.0)));
            cx.run_until_parked();
            let source = cx.debug_bounds("drag-source").unwrap().center();
            let tray = cx.debug_bounds("tray").unwrap().center();
            cx.simulate_mouse_down(source, gpui::MouseButton::Left, gpui::Modifiers::default());
            for step in 1..=4 {
                let to = source + (tray - source) * (step as f32 / 4.0);
                cx.simulate_mouse_move(to, Some(gpui::MouseButton::Left), Default::default());
                cx.update(|window, cx| window.draw(cx).clear());
            }
            cx.simulate_mouse_up(tray, gpui::MouseButton::Left, gpui::Modifiers::default());
            cx.run_until_parked();
            // Without the fix the occluding tray swallows the drop.
            assert_eq!(dropped.get(), yield_to_drops);
        }
    }

    #[gpui::test]
    fn queue_wheel_does_not_scroll_the_transcript_even_at_its_boundaries(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::default()));
        let (view, cx) = cx.add_window_view(|_, _| QueueScrollTestView {
            queue: ScrollHandle::new(),
            transcript: ScrollHandle::new(),
            count: 24,
        });
        cx.simulate_resize(gpui::size(px(400.0), px(400.0)));
        cx.run_until_parked();
        let (queue, transcript) =
            view.read_with(cx, |view, _| (view.queue.clone(), view.transcript.clone()));
        for delta in [-80.0, -10_000.0, -80.0, 10_000.0, 80.0] {
            cx.simulate_event(gpui::ScrollWheelEvent {
                position: point(px(200.0), px(300.0)),
                delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(delta))),
                ..Default::default()
            });
            cx.run_until_parked();
            assert_eq!(
                transcript.offset().y,
                px(0.0),
                "queue wheel leaked to transcript"
            );
            if delta == -80.0 {
                assert!(queue.offset().y < px(0.0), "the queue must still scroll");
            }
        }
        view.update(cx, |view, cx| {
            view.count = 2;
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: point(px(200.0), px(370.0)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-80.0))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert_eq!(transcript.offset().y, px(0.0));
        assert_eq!(queue.max_offset().y, px(0.0));
    }
}

#[cfg(test)]
mod appshot_edit_tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn restoring_displaced_draft_keeps_appshots_and_new_captures(cx: &mut TestAppContext) {
        let state = cx.new(|_| crate::state::AppState::new());
        let composer = cx.new(|cx| Composer::new(state, cx));
        composer.update(cx, |composer, cx| {
            let original = crate::appshots::tests::shot();
            let mut during_save = original.clone();
            during_save.id = "during-save".into();
            composer.queue_edit_draft = Some(("draft".into(), vec![], vec![original]));
            composer.editing_queued = Some("row".into());
            composer.queue_edit_finishing = true;
            composer.stage_appshot(during_save, cx);
            assert!(composer.staged_appshots().is_empty());
            composer.clear_queue_edit_local(cx);
            assert_eq!(composer.input.read(cx).text(), "draft");
            assert_eq!(composer.staged_appshots().len(), 2);
            assert_eq!(composer.staged_appshots()[1].id, "during-save");
            assert!(composer.editing_queued.is_none());
        });
    }
}

#[cfg(test)]
mod cloud_edit_tests {
    use super::*;
    use crate::attachments::StagedAttachment;
    use gpui::{AppContext, Entity, TestAppContext};
    use serde_json::{Value, json};

    /// A cloud chat whose computer is connected, with a queued row being
    /// edited in the composer over an earlier draft.
    fn editing_cloud_row(
        cx: &mut TestAppContext,
    ) -> (
        Entity<Composer>,
        Entity<crate::state::AppState>,
        tokio::sync::mpsc::Receiver<String>,
        tokio::sync::mpsc::Sender<String>,
    ) {
        let (out, requests) = tokio::sync::mpsc::channel::<String>(64);
        let (replies, inbound) = tokio::sync::mpsc::channel::<String>(64);
        let (controller_out, _) = tokio::sync::mpsc::channel::<String>(1);
        let (_, controller_in) = tokio::sync::mpsc::channel::<String>(1);
        let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(
            controller_out,
            controller_in,
        ));
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.set_test_engine(crate::state::EngineHandle::from_test_client(
                zuse_rpc::RpcClient::new(out, inbound),
            ));
            state.connection = crate::state::ConnectionStatus::Ready;
            state.selected_chat = Some("session".into());
            state.queue = vec![
                serde_json::from_value(json!({"id":"row","text":"old text",
                    "issuedBy":"cloud:task","issuedAt":1}))
                .unwrap(),
            ];
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        composer.update(cx, |c, cx| {
            c.set_cloud_task(
                crate::state::CloudTarget {
                    controller,
                    subject: "owner".into(),
                    organization: None,
                    workspace: "task".into(),
                    initial_session: "session".into(),
                },
                json!({"agent":"codex","model":"gpt-6.1-sol","sandbox":"workspace-write"}),
                cx,
            );
            c.input
                .update(cx, |input, cx| input.set_text("my own draft", cx));
            c.editing_queued = Some("row".into());
            c.queue_edit_lease_id = Some("lease".into());
            c.queue_edit_base_text_hash = Some("hash".into());
            c.queue_edit_revision = Some(3);
            c.queue_edit_chat_id = Some("session".into());
            c.queue_edit_host_device_id = Some("cloud:task".into());
            c.swap_in_queued_draft("old text".into(), Vec::new(), Vec::new(), cx);
            c.input
                .update(cx, |input, cx| input.set_text("new text", cx));
            let key = c.current_key.clone();
            c.attachments
                .entry(key)
                .or_default()
                .push(StagedAttachment::from_file(
                    "notes.txt",
                    b"edited bytes".to_vec(),
                ));
        });
        (composer, state, requests, replies)
    }

    /// Answer the computer's calls until nothing new arrives; return every
    /// request seen. `commit` answers an upload commit.
    fn serve(
        runtime: &tokio::runtime::Runtime,
        cx: &mut TestAppContext,
        requests: &mut tokio::sync::mpsc::Receiver<String>,
        replies: &tokio::sync::mpsc::Sender<String>,
        commit: impl Fn(&zuse_rpc::ClientFrame) -> Value,
    ) -> Vec<zuse_rpc::ClientFrame> {
        let mut seen = Vec::new();
        let mut idle = 0;
        while idle < 20 {
            cx.run_until_parked();
            let mut any = false;
            while let Ok(line) = requests.try_recv() {
                any = true;
                let frame: zuse_rpc::ClientFrame = serde_json::from_str(&line).unwrap();
                let reply = match frame.method.as_deref() {
                    Some(methods::UPLOAD_CHUNK) => json!({"id":frame.id,"ok":{}}),
                    Some(methods::UPLOAD_COMMIT) => commit(&frame),
                    Some(methods::FINISH_QUEUED_MESSAGE_EDIT) => {
                        json!({"id":frame.id,"ok":{"outcome":"committed"}})
                    }
                    _ => json!({"id":frame.id,"err":"unexpected"}),
                };
                replies.try_send(reply.to_string()).unwrap();
                seen.push(frame);
            }
            idle = if any { 0 } else { idle + 1 };
            runtime.block_on(tokio::time::sleep(std::time::Duration::from_millis(5)));
        }
        seen
    }

    #[gpui::test]
    fn a_cloud_queue_edit_leaves_at_once_and_sends_its_files_to_the_computer(
        cx: &mut TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (composer, state, mut requests, replies) = editing_cloud_row(cx);
        composer.update(cx, |c, cx| {
            assert!(c.commit_queue_edit(cx));
            // The edit leaves the composer at once; the earlier draft returns
            // and Send stays free while the file travels.
            assert!(c.editing_queued.is_none());
            assert!(!c.queue_edit_finishing);
            assert!(c.queue_edit_saving.is_some());
            assert_eq!(c.input.read(cx).text(), "my own draft");
            assert!(c.staged().is_empty());
            assert!(!c.send_blocked(cx));
            assert!(!c.input.read(cx).read_only);
            assert_eq!(state.read(cx).queue[0].text, "new text");
        });
        let seen = serve(
            &runtime,
            cx,
            &mut requests,
            &replies,
            |frame| json!({"id":frame.id,"ok":{"path":"/home/zuse/.zuse-data/uploads/abcd1234-notes.txt"}}),
        );
        let uploads: Vec<_> = seen
            .iter()
            .filter(|f| {
                matches!(
                    f.method.as_deref(),
                    Some(methods::UPLOAD_CHUNK | methods::UPLOAD_COMMIT)
                )
            })
            .collect();
        assert!(uploads.len() >= 2);
        for upload in &uploads {
            assert_eq!(upload.params["computer"], true, "files go to the computer");
            assert!(upload.params.get("targetDeviceId").is_none());
        }
        assert!(
            seen.iter()
                .all(|f| f.method.as_deref() != Some(methods::CLOUD_TASK_ASSET)),
            "nothing goes to server asset storage"
        );
        let finish = seen
            .iter()
            .find(|f| f.method.as_deref() == Some(methods::FINISH_QUEUED_MESSAGE_EDIT))
            .expect("the edit is saved after its file lands");
        assert_eq!(finish.params["action"], "commit");
        assert_eq!(finish.params["leaseId"], "lease");
        assert_eq!(finish.params["revision"], 3);
        assert_eq!(finish.params["text"], "new text");
        assert_eq!(
            finish.params["attachments"],
            json!(["/home/zuse/.zuse-data/uploads/abcd1234-notes.txt"])
        );
        composer.update(cx, |c, _| {
            assert!(c.queue_edit_saving.is_none());
            assert!(c.editing_queued.is_none());
            assert!(c.failure.is_none());
        });
    }

    #[gpui::test]
    fn a_cloud_queue_edit_whose_file_fails_comes_back_with_its_text_files_and_lease(
        cx: &mut TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (composer, _state, mut requests, replies) = editing_cloud_row(cx);
        composer.update(cx, |c, cx| assert!(c.commit_queue_edit(cx)));
        let seen = serve(
            &runtime,
            cx,
            &mut requests,
            &replies,
            |frame| json!({"id":frame.id,"err":"disk full"}),
        );
        assert!(
            seen.iter()
                .all(|f| f.method.as_deref() != Some(methods::FINISH_QUEUED_MESSAGE_EDIT)),
            "an edit whose file didn't land isn't saved"
        );
        composer.update(cx, |c, cx| {
            assert!(c.queue_edit_saving.is_none());
            assert_eq!(c.editing_queued.as_deref(), Some("row"));
            assert_eq!(c.queue_edit_lease_id.as_deref(), Some("lease"));
            assert_eq!(c.queue_edit_revision, Some(3));
            assert_eq!(c.input.read(cx).text(), "new text");
            assert_eq!(c.staged().len(), 1);
            assert_eq!(c.staged()[0].name, "notes.txt");
            let failure = c.failure.as_deref().unwrap();
            assert!(failure.contains("couldn't reach the computer"), "{failure}");
            assert!(failure.contains("disk full"), "{failure}");
            // The earlier draft waits behind the edit again.
            assert_eq!(c.queue_edit_draft.as_ref().unwrap().0, "my own draft");
            // Save again works: nothing is left disabled.
            assert!(!c.queue_edit_finishing);
            assert!(!c.input.read(cx).read_only);
        });
    }

    #[gpui::test]
    fn a_cloud_queue_edit_wakes_a_sleeping_computer_before_its_files_upload(
        cx: &mut TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (composer, state, mut requests, _replies) = editing_cloud_row(cx);
        let wakes = std::rc::Rc::new(std::cell::Cell::new(0));
        let woke = wakes.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&composer, move |_, event, _| {
                if matches!(event, crate::composer::ComposerEvent::CloudWakeRequested) {
                    woke.set(woke.get() + 1);
                }
            })
        });
        // The computer went to sleep during the edit.
        state.update(cx, |state, _| {
            state.connection = crate::state::ConnectionStatus::Connecting
        });
        composer.update(cx, |c, cx| {
            assert!(c.commit_queue_edit(cx));
            assert!(c.editing_queued.is_none());
            assert_eq!(c.input.read(cx).text(), "my own draft");
        });
        cx.run_until_parked();
        assert_eq!(wakes.get(), 1);
        assert!(
            requests.try_recv().is_err(),
            "nothing uploads before it wakes"
        );
        composer.update(cx, |c, cx| {
            // A save that times out brings the edit back, as any failure does.
            c.queue_edit_saving = None;
            let edit = CloudQueueEdit {
                id: "row".into(),
                lease_id: "lease".into(),
                base_text_hash: Some("hash".into()),
                revision: Some(3),
                chat_id: "session".into(),
                host_device_id: "cloud:task".into(),
                text: "new text".into(),
                files: vec![StagedAttachment::from_file("notes.txt", b"x".to_vec())],
                appshots: Vec::new(),
            };
            c.restore_cloud_queue_edit(
                edit,
                None,
                crate::composer::cloud::COMPUTER_TIMEOUT.into(),
                cx,
            );
            assert_eq!(c.editing_queued.as_deref(), Some("row"));
            assert_eq!(c.input.read(cx).text(), "new text");
            assert_eq!(c.staged().len(), 1);
            assert!(
                c.failure
                    .as_deref()
                    .unwrap()
                    .contains("didn't start in time")
            );
        });
    }
}
