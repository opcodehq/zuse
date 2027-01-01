//! The conversation view: virtualized transcript with block-granularity rows,
//! stick-to-bottom, tool-group folding, and streaming markdown.
//!
//! Row model (docs/research/mugen-pretext.md §3):
//! - one row per BLOCK: user message = one bubble row; assistant messages split
//!   into one row per markdown top-level block, plus consecutive-tool groups
//!   (agent/spawn chips split out so they never collapse) and input/error chips;
//! - stable row ids `{msgId}#{partId}.{blockIx}` / `{msgId}#g{groupIx}` — LIVE
//!   (streaming) entries split per block exactly like completed ones (the list
//!   virtualizes them, so a fading live reply re-renders only its visible tail
//!   each frame — flat cost in the reply length); on completion each block row
//!   keeps its id, so row identity is continuous and nothing flickers;
//! - rows are cached per entry keyed by a content fingerprint — only changed
//!   messages rebuild (the anti-"streaming stutter" trick);
//! - row-set changes diff by (id, version) into one minimal `splice`.
//!
//! Stick-to-bottom is a velocity spring (mugen §1e, the same shape as
//! stackblitz's use-stick-to-bottom): while pinned, a per-frame stepper glides
//! the viewport toward the list end with a feed-forward term tracking the
//! smoothed target growth, so 120ms doc commits read as a continuous glide
//! instead of per-commit snaps. The pin breaks only on user input (the list's
//! scroll handler fires exclusively from its wheel/touch path) and re-engages
//! inside the 70px band; the first send in an empty chat anchors the prompt at
//! the viewport top and hands off to the same glide when the reply overflows.
//! Wheel/touch releases that anchor immediately, including when background
//! streaming has advanced beyond the last measured frame.

use crate::localization::message as tr;
use crate::tooltip::TooltipExt as _;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use zuse_i18n::messages as msg;

use gpui::{
    AnyElement, Bounds, ClipboardItem, ContentMask, Context, Entity, ListAlignment, ListOffset,
    ListScrollEvent, ListState, MouseButton, MouseMoveEvent, MouseUpEvent, ObjectFit, PathBuilder,
    Pixels, Point, SharedString, StyledImage as _, Subscription, Task, TextAlign, TextRun, Window,
    canvas, div, img, list, point, prelude::*, px, size,
};

use zuse_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry, SubagentStatus};
use zuse_protocol::ToolCall;
use zuse_viewport::intern_avatar::{InternActivity, InternFace, active_intern_face};
use zuse_viewport::privacy::{self, SensitiveText};

use crate::markdown::mermaid_cache::{self, MermaidCache};
use crate::markdown::parser::{
    Block, BlockTree, IncrementalParser, InlineRun, InlineStyle, parse_full,
};
use crate::markdown::render::{self, RenderCache, RenderOptions};
use crate::markdown::veil::RowVeil;
use crate::motion::{self, AnimationExt as _};
pub(crate) use crate::question_card::{AnsweredQuestion, answered_card, answered_questions};
use crate::state::AppState;
use crate::syntax_cache::{DocumentHighlightKey, SyntaxHighlightCache};
use crate::theme::Theme;
use crate::turn_activity::{Line, TurnActivity};
use zuse_syntax::LanguageId as Lang;

mod annotation;
mod edit_from_here;
mod entrance;
mod find;
pub(crate) use find::MessageTarget;
mod image_generation;
mod inline_images;
mod mcp_apps;
mod prompt_link;
mod row_model;
#[cfg(test)]
pub(crate) mod shown_form;
mod turn;
pub(crate) use row_model::{PreparedTranscript, TranscriptPreparation};
use row_model::{RowModel, RowSource};

// ---------------------------------------------------------------------------
// Constants (mugen ports)
// ---------------------------------------------------------------------------

/// Re-engage the bottom pin when the user returns within this many px of the end.
pub const STICK_THRESHOLD_PX: f32 = 70.0;
/// List overdraw beyond the viewport.
pub const OVERDRAW_PX: f32 = 320.0;
/// Show the scroll-to-bottom button beyond this distance from the end.
pub const SCROLL_BUTTON_THRESHOLD_PX: f32 = 320.0;
/// Fixed height of the earlier-history strip above the first loaded row.
/// Fixed so moving the strip between rows is an exact scroll correction.
const HISTORY_LOADER_HEIGHT: f32 = 36.0;

/// Where the reader was, by row identity, before earlier history changed.
#[derive(Debug, Clone, PartialEq)]
struct HistoryAnchor {
    row: SharedString,
    offset: Pixels,
    /// That row's top gap plus strip at the time.
    lead: f32,
}

fn jump_visibility(was_shown: bool, distance: f32) -> bool {
    // Once offered, keep the control until close to the end. A single 320px
    // threshold made it disappear halfway through a downward scroll gesture.
    distance
        > if was_shown {
            AT_BOTTOM_PX
        } else {
            SCROLL_BUTTON_THRESHOLD_PX
        }
}
/// Bound session-local viewport memory independently of total chat history.
const MAX_SAVED_VIEWPORTS: usize = 256;
/// Bound locally-authored queue ids waiting to become transcript prompts.
const MAX_PENDING_QUEUED_TURNS: usize = 256;
/// Text-selection edge scrolling runs only during a drag. A 24 ms cadence is
/// smooth enough to track text while avoiding a permanent animation-frame loop
/// on low-end devices.
const SELECTION_SCROLL_TICK_MS: u64 = 24;
const SELECTION_SCROLL_EDGE_PX: f32 = 36.0;
const SELECTION_SCROLL_MAX_STEP_PX: f32 = 24.0;
/// Activity row height / gap — analytic, so fold heights need no measurement.
/// Ordinary tools place their icon on the rail; subagents retain a 30px card.
/// Rows stack without a gap so the rail continues alongside expanded output.
/// A lone card's row matches [`TOOL_TREE_ROW_HEIGHT`], so stacked subagent
/// cards sit as close as the rows of a task tree.
pub const CHIP_HEIGHT: f32 = TOOL_TREE_ROW_HEIGHT;
pub const CHIP_GAP: f32 = 0.0;
pub const CHIP_CARD_HEIGHT: f32 = 30.0;
/// Inner height of the chip header: [`CHIP_CARD_HEIGHT`] is the card's
/// border-box (explicit `h` in gpui includes the 1px border), so a 30px
/// header inside a 30px bordered card clips 2px off the bottom and every
/// glyph/icon reads high (user report).
const CHIP_HEADER_HEIGHT: f32 = CHIP_CARD_HEIGHT - 2.0;
/// Child labels and expanded text share one edge beneath the compact summary.
/// The child gutter reserves room for
/// a longer elbow, a 4px break before the icon, and an 8px icon-to-text gap.
const ACTIVITY_GUTTER_WIDTH: f32 = 37.5;
const ACTIVITY_TEXT_GAP: f32 = 8.0;
/// The trunk drops just inside the transcript's text edge, under the group
/// summary's first letter.
const ACTIVITY_TRUNK_X: f32 = 2.0;
const ACTIVITY_BEND_RADIUS: f32 = 6.0;
const ACTIVITY_BRANCH_END_X: f32 = 17.5;
const ACTIVITY_ICON_LEFT: f32 = 21.5;
const ACTIVITY_ICON_SIZE: f32 = 14.0;
const TOOL_TEXT_SIZE: f32 = 12.0;
const TOOL_LABEL_SIZE: f32 = TOOL_TEXT_SIZE;
const TOOL_LABEL_LINE_HEIGHT: f32 = 18.0;
const TOOL_GROUP_HEADER_HEIGHT: f32 = 26.0;
pub(crate) const INTERN_CONVERSATION_WIDTH: f32 = 720.;
/// Compact rows retain the analytic heights used by row and group folds.
const TOOL_TREE_ROW_HEIGHT: f32 = 32.0;
const TOOL_FOLD: motion::MotionSpec = motion::MotionSpec::new(140, motion::EASE_OUT);
/// A broad, bright sweep makes running commands visible even when folded.
/// Row reveals stay quick enough to read as a continuous log.
const TOOL_GROUP_SHIMMER_DURATION: Duration = Duration::from_millis(2_400);
const TOOL_GROUP_SHIMMER_HALF_WIDTH: f32 = 0.48;
const TOOL_GROUP_SHIMMER_STRIP_WIDTH: f32 = 10.0;
const TOOL_GROUP_SHIMMER_QUANT_LEVELS: f32 = 8.0;
const TOOL_ROW_REVEAL: motion::MotionSpec = motion::MotionSpec::new(360, motion::EASE_OUT_EXPO);
/// The connector draws briskly, then eases into the branch tip so its arrival
/// remains visible without feeling mechanically linear.
const TOOL_CONNECTOR_REVEAL: motion::MotionSpec =
    motion::MotionSpec::new(480, motion::EASE_OUT_QUINT);
const TOOL_FIRST_ROW_DELAY_MS: u64 = 90;
const TOOL_ROW_STAGGER_MS: u64 = 65;

/// Signed list scroll step for a pointer near a viewport edge.
///
/// GPUI list offsets increase toward the document bottom. The quadratic ramp
/// keeps entry into the edge zone gentle and reaches full speed at the edge.
pub(crate) fn selection_scroll_step(bounds: Bounds<Pixels>, position: Point<Pixels>) -> f32 {
    let height = f32::from(bounds.size.height);
    if height <= 0.0 {
        return 0.0;
    }
    let edge = SELECTION_SCROLL_EDGE_PX.min(height / 3.0);
    if edge <= 0.0 {
        return 0.0;
    }
    let y = f32::from(position.y);
    let top = f32::from(bounds.top());
    let bottom = f32::from(bounds.bottom());
    let scaled = |penetration: f32| {
        let t = (penetration / edge).clamp(0.0, 1.0);
        SELECTION_SCROLL_MAX_STEP_PX * t * t
    };
    if y < top + edge {
        -scaled(top + edge - y)
    } else if y > bottom - edge {
        scaled(y - (bottom - edge))
    } else {
        0.0
    }
}
const CHIPS_TOP_PAD: f32 = 2.0;
/// How long a user fold toggle keeps its height tween armed: the RESIZE
/// spec's 200ms plus margin. Past this the fold renders statically — an armed
/// tween replays on remount, i.e. on every scroll-back-into-view.
const FOLD_TWEEN_WINDOW: std::time::Duration = std::time::Duration::from_millis(400);
/// A user prompt renders at most this many wrapped lines until expanded. A
/// pasted log or file drops into the transcript as one endless slab otherwise
/// (user report) — past the cap the bubble clips and grows a chevron.
pub const USER_COLLAPSED_LINES: usize = 5;
/// The user bubble's line box.
pub const USER_LINE_HEIGHT: f32 = 22.0;
/// Conservative first-frame soft-wrap proxy for the fixed-width long-prompt
/// bubble. The final decision uses the wrapped `StyledText` layout, but this
/// fallback lets clearly long prompts render their affordance immediately
/// before that first layout has completed.
pub const USER_COLLAPSE_CHARS: usize = 400;
/// Vertical separation before the plain expand/collapse link.
const USER_TOGGLE_GAP: f32 = 8.0;

// ---------------------------------------------------------------------------
// Stick-to-bottom spring (mugen §1e — same constants as its DEFAULT_SPRING,
// which follows the shape of stackblitz/use-stick-to-bottom)
// ---------------------------------------------------------------------------

/// Retains velocity frame-to-frame (higher = more glide).
pub const SPRING_DAMPING: f32 = 0.7;
/// Pull toward the target (higher = snappier).
pub const SPRING_STIFFNESS: f32 = 0.05;
/// Inertia (higher = slower to start/stop).
pub const SPRING_MASS: f32 = 1.25;
/// Reference frame for the fixed-timestep integration (60fps).
pub const SPRING_FRAME_MS: f32 = 1000.0 / 60.0;
/// Cap on simulated frames per tick — a hitch catches up instead of teleporting.
pub const SPRING_MAX_CATCHUP_FRAMES: f32 = 8.0;
/// EMA rate for the feed-forward target-growth estimate.
pub const SPRING_GROWTH_EMA: f32 = 0.12;
/// While streaming, chase up to this many px above the true bottom (keeps the
/// growing tail visible instead of hugging a moving edge).
pub const SPRING_CHASE_MAX_LEAD: f32 = 32.0;
/// Treat as exactly pinned within this distance of the bottom.
pub const AT_BOTTOM_PX: f32 = 2.0;

/// A live stream already resting at the end should keep that end anchored as
/// its measured height grows. This is deliberately narrower than `pinned`:
/// users gliding back toward the bottom keep the normal spring behavior.
fn should_anchor_live_stream(pinned: bool, distance_from_bottom: f32, streaming: bool) -> bool {
    pinned && streaming && distance_from_bottom <= AT_BOTTOM_PX
}

/// Retain the spring's state this long after landing, so a streaming pause
/// resumes at cruise. Retaining state does not require drawing idle frames.
pub const SPRING_SETTLE_GRACE_MS: u64 = 500;
/// Teleport when farther than this many viewports from the end; glide the rest.
pub const GLIDE_MAX_VIEWPORTS: f32 = 2.5;
/// A freshly-sent prompt rests this far below the transcript viewport's top.
/// The session header overlays the full-height list, so its height is part of the
/// inset; the extra 10px matches the first row's breathing room.
pub(crate) const OWN_SEND_TOP_INSET_PX: f32 = Theme::SESSION_TITLEBAR_HEIGHT + 10.0;
/// The first row's top gap in a full-window transcript: it rests below the
/// titlebar it fades under. A new chat's anchored first message sits here, at
/// the same height a later sent prompt rests at, so the opening message reads
/// near the top at a glance.
pub(crate) const FIRST_ROW_TOP_GAP_PX: f32 = OWN_SEND_TOP_INSET_PX;
/// Epsilon of extra height under the reservation. The runway ends AT the
/// app's bottom — this is not scroll room (24px of it read as a janky
/// overshoot-and-fight zone, user report) — it exists only to keep the held
/// layout out of gpui's shorter-than-viewport regime, where a bottom-aligned
/// list reports no item bounds (sizing goes blind) and position becomes a
/// function of content height instead of the hold. Two pixels of travel is
/// below perception.
const OWN_SEND_SCROLL_SLACK_PX: f32 = 2.0;
/// Per-60fps-frame fraction of the remaining entry glide retained (~90%
/// covered in ~230ms, ease-out).
const OWN_SEND_GLIDE_RETAIN: f32 = 0.85;
/// The entry glide snaps to the absolute hold within this error.
const OWN_SEND_GLIDE_SNAP_PX: f32 = 1.0;

/// A bounds-free guard for gliding through rows whose heights are still
/// being measured. The provisional reservation is never a scroll target.
fn own_turn_glide_crossed(offset: ListOffset, anchor_ix: usize, inset: f32) -> bool {
    offset.item_ix > anchor_ix
        || (offset.item_ix == anchor_ix && f32::from(offset.offset_in_item) > -inset)
}

/// Pure stick-to-bottom spring stepper — the mugen `tick()` integration:
/// velocity relaxes toward `(damping·v + stiffness·diff)/mass` per 60fps
/// sub-frame, position advances by `v + target_vel` where `target_vel` is a
/// feed-forward EMA of target growth px/frame, and the chase point sits up to
/// [`SPRING_CHASE_MAX_LEAD`] px above the true bottom proportional to growth.
#[derive(Debug, Clone, Copy)]
pub struct StickSpring {
    /// Spring velocity, px per 60fps frame.
    velocity: f32,
    /// Feed-forward: smoothed target growth, px per 60fps frame.
    target_vel: f32,
    /// Target observed at the previous tick (`None` = fresh/parked).
    last_target: Option<f32>,
}

impl Default for StickSpring {
    fn default() -> Self {
        Self::new()
    }
}

impl StickSpring {
    pub fn new() -> Self {
        Self {
            velocity: 0.0,
            target_vel: 0.0,
            last_target: None,
        }
    }

    /// Park the spring (drops all state; the next tick starts cold).
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Residual motion below mugen's settle thresholds (`v < .05 && targetVel
    /// < .05`)?
    pub fn is_idle(&self) -> bool {
        self.velocity < 0.05 && self.target_vel < 0.05
    }

    fn needs_frame(distance: f32) -> bool {
        // The spring is clamped to the target. Residual velocity cannot move
        // a viewport already there; virtual-list height estimates can keep
        // that velocity nonzero indefinitely even after a turn completes.
        distance > 0.5
    }

    /// Advance one tick. `pos`/`target` are scroll offsets in px (larger =
    /// closer to the bottom); `frames` is elapsed time in 60fps frames
    /// (clamped by the caller to [`SPRING_MAX_CATCHUP_FRAMES`]). Returns the
    /// new position: never overshoots `target`, monotone while approaching,
    /// and snaps exactly once within 0.5px.
    pub fn step(&mut self, mut pos: f32, target: f32, mut frames: f32) -> f32 {
        let grew = self.last_target.map_or(0.0, |last| target - last);
        self.last_target = Some(target);
        if grew < -1.0 {
            // Target shrank (row collapse/removal) — growth estimate is stale.
            self.target_vel = 0.0;
        } else {
            let observed = grew.max(0.0) / frames.max(0.25);
            self.target_vel += SPRING_GROWTH_EMA * (observed - self.target_vel);
        }
        let chase = target - (self.target_vel * 9.0).min(SPRING_CHASE_MAX_LEAD);
        let mut v = self.velocity;
        while frames > 0.0 {
            let h = frames.min(1.0);
            frames -= h;
            let diff = (chase - pos).max(0.0);
            v += h * ((SPRING_DAMPING * v + SPRING_STIFFNESS * diff) / SPRING_MASS - v);
            pos = (pos + (v + self.target_vel) * h).min(target);
        }
        self.velocity = v;
        if target - pos <= 0.5 { target } else { pos }
    }
}

// ---------------------------------------------------------------------------
// Row model (pure)
// ---------------------------------------------------------------------------

/// What a chip inside a [`RowKind::ToolGroup`] represents. `Call` items come
/// from doc tool parts; `Thought` (reasoning) and `Note` (a text part folded
/// by compact mode) are UI-synthesized in [`rows_for_entry`] — the doc never
/// emits either.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolItemKind {
    Call,
    Thought,
    Note,
}

/// One tool invocation inside a group row.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolItem {
    /// Stable document part identity, independent of arrival order.
    pub part_id: String,
    pub call: ToolCall,
    computer_request: Option<String>,
    computer_name: Option<String>,
    pub is_error: bool,
    pub resolved: bool,
    /// Expandable detail: a code-block of output lines, or a real diff
    /// section rendered by the changes pane's component (ACP harnesses).
    /// Precomputed here because rows are cached by fingerprint — diffing and
    /// tokenizing per paint would run on every scroll frame.
    pub detail: Option<Arc<ToolDetail>>,
    /// Expandable full-invocation block: the complete tool call (whole
    /// command / pattern / URL / input JSON) that the chip header collapses
    /// to one truncated line. Rendered above `detail` in the open card.
    /// Precomputed for the same reason as `detail`.
    pub invocation: Option<Arc<ToolDetail>>,
    /// Sidecar key of the full output (chat2-sync A3) — the doc carries only
    /// a one-line summary; expanding offers a lazy "Show full output" fetch.
    pub output_ref: Option<SharedString>,
    /// Full-output size, for the affordance label ("Show full output (12 KB)").
    pub output_bytes: Option<u64>,
    /// Sidecar key of the full diff (doc carries only per-file stats).
    pub diff_ref: Option<SharedString>,
    /// The spawned SUBAGENT's doc id — the chip IS the index (there is no
    /// listing endpoint); with it the chip offers "Open subagent".
    pub subagent_ref: Option<SharedString>,
    /// Subagent lifecycle, distinct from `resolved` (eager-done: the spawn
    /// tool's own result lands while the subagent still runs).
    pub subagent_status: Option<SubagentStatus>,
    /// One-line live tail — LEGACY docs only (new runs stopped folding it;
    /// per-delta header rewrites read as noise). Never rendered; still
    /// fingerprinted so an old doc's chips re-splice correctly.
    pub subagent_tail: Option<SharedString>,
    /// `Call` is a real doc tool invocation; `Thought` (a reasoning part
    /// riding the tool group — the thought process belongs inside the
    /// combined "Ran N commands" accordion, opening/closing with the same
    /// tween) and `Note` (compact mode's folded narration) are synthesized
    /// in [`rows_for_entry`], never from a doc tool part. A `Thought`'s text
    /// is the `detail`; `resolved == false` means it is still streaming (the
    /// chip then defaults open).
    pub kind: ToolItemKind,
    /// Image files the call read, wrote or printed (as reported; relative
    /// paths resolve against the chat cwd). Expanding the chip previews them.
    pub images: Arc<[SharedString]>,
}

/// Recognize a Zuse MCP `create_chat` or `create_chats` call across providers.
fn zuse_child_chat_call(call: &ToolCall) -> Option<(&'static str, Option<&serde_json::Value>)> {
    match call {
        ToolCall::Mcp {
            server,
            tool,
            input,
        } if server == "zuse" => match tool.rsplit("__").next()? {
            "create_chat" => Some(("create_chat", input.as_ref())),
            "create_chats" => Some(("create_chats", input.as_ref())),
            _ => None,
        },
        ToolCall::Unknown { name, input } => match name.as_str() {
            "mcp__zuse__create_chat" | "zuse_create_chat" => Some(("create_chat", input.as_ref())),
            "mcp__zuse__create_chats" | "zuse_create_chats" => {
                Some(("create_chats", input.as_ref()))
            }
            _ => None,
        },
        _ => None,
    }
}

/// True when `call` is a Zuse MCP `create_chat` / `create_chats` call that
/// spawns a child/subagent chat (anything other than explicit `kind: "chat"`).
fn is_child_chat_spawn_call(call: &ToolCall) -> bool {
    let Some((kind, input)) = zuse_child_chat_call(call) else {
        return false;
    };
    match kind {
        "create_chat" => {
            input
                .and_then(|v| v.get("kind"))
                .and_then(serde_json::Value::as_str)
                != Some("chat")
        }
        "create_chats" => {
            let Some(requests) = input
                .and_then(|v| v.get("requests"))
                .and_then(serde_json::Value::as_array)
            else {
                return true;
            };
            requests.is_empty()
                || requests
                    .iter()
                    .any(|req| req.get("kind").and_then(serde_json::Value::as_str) != Some("chat"))
        }
        _ => false,
    }
}

/// Live subagent status for a child chat from its chat/session rows.
pub(crate) fn child_chat_status(
    state: &crate::state::AppState,
    chat: &zuse_protocol::Chat,
    now: chrono::DateTime<chrono::Utc>,
) -> SubagentStatus {
    match state.display_status_for(chat, now) {
        zuse_protocol::ChatIndicator::Working | zuse_protocol::ChatIndicator::AwaitingInput => {
            SubagentStatus::Running
        }
        zuse_protocol::ChatIndicator::Errored => SubagentStatus::Failed,
        zuse_protocol::ChatIndicator::Idle | zuse_protocol::ChatIndicator::Completed => {
            if state
                .session_for(&chat.id)
                .is_some_and(|s| s.status == zuse_protocol::SessionStatus::Errored)
            {
                SubagentStatus::Failed
            } else if state.background_work_for(&chat.id, now) > 0 {
                SubagentStatus::Running
            } else {
                SubagentStatus::Done
            }
        }
    }
}

/// Resolved display state for a Zuse MCP child-chat spawn chip.
#[derive(Clone)]
struct ChildChatMeta {
    chat_id: Option<String>,
    title: SharedString,
    detail: SharedString,
    status: SubagentStatus,
    model: Option<SharedString>,
    brand: Option<(&'static str, Option<gpui::Hsla>)>,
}

/// Subagent spawn chips — [`ToolCall::is_subagent_spawn`] and Zuse MCP
/// child-chat spawns (`create_chat` / `create_chats`). These stay out of the
/// collapsible "Called N tools" wrap so a running subagent is visible
/// without opening the fold.
fn is_agent_call(call: &ToolCall) -> bool {
    call.is_subagent_spawn() || is_child_chat_spawn_call(call)
}

/// The chip's GENUS is the call itself, never the ref: docs written before
/// the claude-driver fix carry stray `subagent_ref`s on ordinary Run chips
/// (a background shell's `task_notification` was mis-tagged as subagent
/// traffic), and honoring the ref alone turned those Runs into spawn chips
/// that opened empty, never-created subagent docs.
fn is_agent_tool(item: &ToolItem) -> bool {
    is_agent_call(&item.call)
}

/// A chip renders as the spawn LINK (whole-card click → subagent tab) only
/// when an agent call has actually been bound to its doc.
fn is_spawn_link(item: &ToolItem) -> bool {
    item.call.is_subagent_spawn() && item.subagent_ref.is_some()
}

/// Ordinary tool groups fold behind a summary header; agent/spawn chips
/// render as their own always-open row. Thinking alone needs no header: the
/// "Thinking" chip already folds its text, and a "Thinking" summary over it
/// nested one accordion inside another.
///
/// Several subagents from one stretch of a turn fold under a single
/// "N subagents" header too; a lone one stays its own row.
fn tool_group_collapses(tools: &[ToolItem]) -> bool {
    tools
        .iter()
        .any(|t| !is_agent_tool(t) && t.kind != ToolItemKind::Thought)
        || tools.iter().filter(|t| is_agent_tool(t)).count() > 1
}

/// A subagent's lifecycle from its spawn chip; chips written before the
/// status field existed fall back to the call's own resolution.
fn agent_status(tool: &ToolItem) -> SubagentStatus {
    match tool.subagent_status {
        Some(status) => status,
        None if tool.is_error => SubagentStatus::Failed,
        None if tool.resolved => SubagentStatus::Done,
        None => SubagentStatus::Running,
    }
}

/// A workflow run's lifecycle from its chip. Chips from before runs
/// reported progress (no status, no snapshot) read by their own resolution.
fn workflow_run_status(tool: &ToolItem) -> crate::workflow_board::RunStatus {
    use crate::workflow_board::RunStatus;
    match tool.subagent_status {
        Some(SubagentStatus::Done) => RunStatus::Done,
        Some(SubagentStatus::Failed) => RunStatus::Failed,
        Some(SubagentStatus::Running) => RunStatus::Working,
        None if tool.is_error => RunStatus::Failed,
        None if tool.resolved && tool.call.workflow_progress().is_none() => RunStatus::Done,
        None => RunStatus::Working,
    }
}

/// A workflow row's diff key: the whole call (name + snapshot) and its
/// lifecycle, so every progress refresh re-splices the board.
fn workflow_row_version(tool: &ToolItem) -> u64 {
    let mut bytes = serde_json::to_vec(&tool.call).unwrap_or_default();
    bytes.push(tool.is_error as u8 | (tool.resolved as u8) << 1);
    bytes.push(match tool.subagent_status {
        None => 0,
        Some(SubagentStatus::Running) => 1,
        Some(SubagentStatus::Done) => 2,
        Some(SubagentStatus::Failed) => 3,
    });
    fnv1a(&bytes)
}

/// Column budget for soft-wrapping thought text into detail lines. The
/// detail body is preformatted (no element wrapping), so the wrap happens
/// here — conservative enough to fit the card at typical transcript widths.
const THOUGHT_WRAP_COLS: usize = 96;

/// Flatten a thought's parsed markdown into wrapped, STYLED detail lines —
/// inline markers render as real styling (bold/italic/code/links) instead of
/// literal `**` glyphs; blocks flatten structurally (headings bold, list
/// bullets, quote bars, verbatim code lines). Every line is one fixed-height
/// row, so the detail height stays analytic (lines × [`OUTPUT_LINE_HEIGHT`])
/// and the group's fold tween keeps working without measurement.
fn thought_lines(tree: &BlockTree) -> Vec<Vec<InlineRun>> {
    let mut out: Vec<Vec<InlineRun>> = Vec::new();
    for top in &tree.blocks {
        if !out.is_empty() {
            // One blank separator row between top-level blocks (the old
            // plain-text wrap kept paragraph gaps the same way).
            out.push(Vec::new());
        }
        thought_block_lines(&top.block, 0, &mut out);
    }
    while out
        .last()
        .is_some_and(|l| l.iter().all(|r| r.text.trim().is_empty()))
    {
        out.pop();
    }
    out
}

/// The slot-0 indent run every emitted thought line opens with (possibly
/// empty). List/quote handlers rewrite it in place to plant markers/bars, so
/// it must exist even at zero indent.
fn indent_run(indent: usize) -> Vec<InlineRun> {
    vec![InlineRun {
        text: " ".repeat(indent),
        style: InlineStyle::default(),
    }]
}

/// Append text to a line's run list, merging into the tail run when styles
/// match (keeps run counts small for the shaper).
fn push_styled(line: &mut Vec<InlineRun>, text: &str, style: &InlineStyle) {
    if text.is_empty() {
        return;
    }
    match line.last_mut() {
        Some(last) if last.style == *style => last.text.push_str(text),
        _ => line.push(InlineRun {
            text: text.to_owned(),
            style: style.clone(),
        }),
    }
}

/// Close a wrapped line: the slot-0 indent run in front (see [`indent_run`]).
fn finish_line(indent: usize, mut line: Vec<InlineRun>) -> Vec<InlineRun> {
    let mut full = indent_run(indent);
    full.append(&mut line);
    full
}

/// Word-wrap styled runs at the thought column budget. Char-counted like
/// every detail wrap — block heights must stay analytic — with words glued
/// across style boundaries (`**bold**tail` wraps as one unit), separator
/// spaces riding the preceding run, and pathological overlong tokens
/// hard-split at the budget. Hard breaks (`\n` runs) split into
/// separately-wrapped segments.
fn wrap_styled_runs(runs: &[InlineRun], indent: usize, out: &mut Vec<Vec<InlineRun>>) {
    let budget = THOUGHT_WRAP_COLS.saturating_sub(indent).max(16);
    let mut segments: Vec<Vec<InlineRun>> = vec![Vec::new()];
    for run in runs {
        for (ix, piece) in run.text.split('\n').enumerate() {
            if ix > 0 {
                segments.push(Vec::new());
            }
            if !piece.is_empty() {
                segments.last_mut().unwrap().push(InlineRun {
                    text: piece.to_owned(),
                    style: run.style.clone(),
                });
            }
        }
    }
    for segment in segments {
        // Tokens: maximal non-whitespace piece lists, glued across run
        // boundaries so a word split by styling never wraps mid-word.
        let mut tokens: Vec<Vec<InlineRun>> = Vec::new();
        let mut in_token = false;
        for run in &segment {
            let text = run.text.as_str();
            let mut pos = 0;
            while pos < text.len() {
                let rest = &text[pos..];
                let ws = rest.chars().next().is_some_and(char::is_whitespace);
                let end = rest
                    .char_indices()
                    .find(|(_, c)| c.is_whitespace() != ws)
                    .map_or(text.len(), |(i, _)| pos + i);
                if ws {
                    in_token = false;
                } else {
                    if !in_token {
                        tokens.push(Vec::new());
                        in_token = true;
                    }
                    push_styled(tokens.last_mut().unwrap(), &text[pos..end], &run.style);
                }
                pos = end;
            }
        }
        let mut line: Vec<InlineRun> = Vec::new();
        let mut len = 0usize;
        for token in tokens {
            let tok_len: usize = token.iter().map(|r| r.text.chars().count()).sum();
            if tok_len > budget {
                // Hard-split a pathological token at the budget.
                if len > 0 {
                    out.push(finish_line(indent, std::mem::take(&mut line)));
                    len = 0;
                }
                for piece in token {
                    let mut chars = piece.text.chars();
                    loop {
                        let chunk: String = chars.by_ref().take(budget - len).collect();
                        if chunk.is_empty() {
                            break;
                        }
                        len += chunk.chars().count();
                        push_styled(&mut line, &chunk, &piece.style);
                        if len == budget {
                            out.push(finish_line(indent, std::mem::take(&mut line)));
                            len = 0;
                        }
                    }
                }
                continue;
            }
            if len > 0 && len + 1 + tok_len > budget {
                out.push(finish_line(indent, std::mem::take(&mut line)));
                len = 0;
            }
            if len > 0 {
                if let Some(last) = line.last_mut() {
                    last.text.push(' ');
                }
                len += 1;
            }
            for piece in token {
                push_styled(&mut line, &piece.text, &piece.style);
            }
            len += tok_len;
        }
        if len > 0 {
            out.push(finish_line(indent, line));
        }
    }
}

/// One markdown block into thought detail lines, `indent` spaces deep.
fn thought_block_lines(block: &Block, indent: usize, out: &mut Vec<Vec<InlineRun>>) {
    match block {
        Block::Paragraph { runs } => wrap_styled_runs(runs, indent, out),
        Block::Heading { runs, .. } => {
            // Headings keep the detail's single type size — bold is the cue
            // (an 18px line box can't host display sizes).
            let bold: Vec<InlineRun> = runs
                .iter()
                .map(|r| {
                    let mut r = r.clone();
                    r.style.bold = true;
                    r
                })
                .collect();
            wrap_styled_runs(&bold, indent, out);
        }
        Block::CodeBlock { code, .. } => {
            let style = InlineStyle {
                code: true,
                ..InlineStyle::default()
            };
            for line in code.lines() {
                for chunk in wrap_cols(line, THOUGHT_WRAP_COLS.saturating_sub(indent).max(16)) {
                    let mut row = indent_run(indent);
                    if !chunk.is_empty() {
                        row.push(InlineRun {
                            text: chunk.to_string(),
                            style: style.clone(),
                        });
                    }
                    out.push(row);
                }
            }
        }
        Block::Math { latex } => {
            let runs = vec![InlineRun {
                text: latex.clone(),
                style: InlineStyle {
                    math: true,
                    ..InlineStyle::default()
                },
            }];
            wrap_styled_runs(&runs, indent, out);
        }
        Block::List { marker, items } => {
            // Tight rendering: no blank rows inside a list.
            for (ix, item) in items.iter().enumerate() {
                let marker = match marker.label(ix) {
                    Some(label) => format!("{label} "),
                    None => "• ".to_string(),
                };
                let inner = indent + marker.chars().count();
                let mark = out.len();
                for child in item {
                    thought_block_lines(child, inner, out);
                }
                if out.len() == mark {
                    // An empty item still shows its marker.
                    out.push(indent_run(inner));
                }
                // The item's first line trades its indent spaces for the
                // marker (the slot-0 run is always the indent).
                if let Some(first) = out[mark].first_mut() {
                    first.text = format!("{}{marker}", " ".repeat(indent));
                }
            }
        }
        Block::Details {
            summary, children, ..
        } => {
            let bold: Vec<InlineRun> = summary
                .iter()
                .map(|r| {
                    let mut r = r.clone();
                    r.style.bold = true;
                    r
                })
                .collect();
            wrap_styled_runs(&bold, indent, out);
            for child in children {
                thought_block_lines(child, indent + 2, out);
            }
        }
        Block::BlockQuote { children } | Block::Callout { children, .. } => {
            let mark = out.len();
            if let Block::Callout { kind, .. } = block {
                let label = InlineRun {
                    text: kind.label().to_owned(),
                    style: InlineStyle {
                        bold: true,
                        ..InlineStyle::default()
                    },
                };
                wrap_styled_runs(&[label], indent + 2, out);
            }
            for (ix, child) in children.iter().enumerate() {
                if ix > 0 {
                    out.push(Vec::new());
                }
                thought_block_lines(child, indent + 2, out);
            }
            // Trade the two quote-indent spaces for the bar on every quoted
            // line — replace, not overwrite: nested list handlers already
            // planted markers after their own deeper indent.
            for line in &mut out[mark..] {
                if let Some(first) = line.first_mut()
                    && first.text.len() >= indent + 2
                {
                    first.text.replace_range(indent..indent + 2, "│ ");
                }
            }
        }
        Block::Table { header, rows, .. } => {
            // A thought is a record, not a layout surface: cells joined with
            // a dot separator, header bold — no column machinery.
            let join = |cells: &[Vec<InlineRun>], bold: bool| -> Vec<InlineRun> {
                let mut line: Vec<InlineRun> = Vec::new();
                for (ix, cell) in cells.iter().enumerate() {
                    if ix > 0 {
                        push_styled(&mut line, " · ", &InlineStyle::default());
                    }
                    for r in cell {
                        let mut r = r.clone();
                        r.style.bold |= bold;
                        line.push(r);
                    }
                }
                line
            };
            wrap_styled_runs(&join(header, true), indent, out);
            for row in rows {
                wrap_styled_runs(&join(row, false), indent, out);
            }
        }
        Block::Rule => {
            let mut row = indent_run(indent);
            row.push(InlineRun {
                text: "———".into(),
                style: InlineStyle::default(),
            });
            out.push(row);
        }
    }
}

/// A reasoning part as a tool-group chip: a "Thinking" row over the
/// thought's markdown flattened into styled detail lines (analytic height —
/// the group's fold tween needs it; see [`thought_lines`]). Capped like tool
/// outputs, with the counted tail. `live` = the part is still streaming
/// (chip defaults open).
fn thought_item(part_id: &str, tree: &BlockTree, live: bool) -> ToolItem {
    let mut lines = thought_lines(tree);
    let truncated_by = lines.len().saturating_sub(OUTPUT_DETAIL_MAX_LINES);
    if truncated_by > 0 {
        // Keep the TAIL while streaming (the fresh thinking is the signal);
        // settled thoughts keep the head like tool outputs do.
        if live {
            lines.drain(..truncated_by);
            // The cut can land on a block separator — drop the orphan blank.
            while lines
                .first()
                .is_some_and(|l| l.iter().all(|r| r.text.trim().is_empty()))
            {
                lines.remove(0);
            }
        } else {
            lines.truncate(OUTPUT_DETAIL_MAX_LINES);
        }
    }
    ToolItem {
        part_id: part_id.into(),
        call: ToolCall::Unknown {
            name: "Thinking".into(),
            input: None,
        },
        computer_request: None,
        computer_name: None,
        is_error: false,
        resolved: !live,
        detail: (!lines.is_empty()).then(|| {
            Arc::new(ToolDetail::Thought {
                lines,
                truncated_by,
            })
        }),
        invocation: None,
        output_ref: None,
        output_bytes: None,
        diff_ref: None,
        subagent_ref: None,
        subagent_status: None,
        subagent_tail: None,
        kind: ToolItemKind::Thought,
        images: Arc::new([]),
    }
}

/// A folded assistant TEXT part as a tool-group chip (compact mode): the
/// narration between work steps collapses into the turn's single accordion
/// as a "Wrote" chip whose detail is the text's markdown flattened exactly
/// like a thought's. `live` = the part is the streaming tail — unresolved,
/// so the collapsed header keeps its working shimmer until the reply lands.
fn note_item(part_id: &str, tree: &BlockTree, live: bool) -> ToolItem {
    let mut item = thought_item(part_id, tree, live);
    item.call = ToolCall::Unknown {
        name: "Note".into(),
        input: None,
    };
    item.kind = ToolItemKind::Note;
    item
}

/// A chip's expandable detail payload.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolDetail {
    /// Command/tool output as a code block: verbatim lines (indentation
    /// intact), capped at [`OUTPUT_DETAIL_MAX_LINES`] with a counted tail.
    Output {
        lines: Vec<SharedString>,
        truncated_by: usize,
    },
    /// A thought's markdown, pre-flattened into wrapped STYLED lines — one
    /// fixed-height row each, so the height stays analytic like `Output`
    /// while inline markers render as real styling ([`thought_lines`]).
    Thought {
        lines: Vec<Vec<InlineRun>>,
        truncated_by: usize,
    },
    /// A file diff, in the changes pane's model: hunks with 3 lines of
    /// context, dual line numbers, and (for recognized languages) syntax
    /// tokens — rendered by `changes::render_file_body`.
    Diff {
        file: Arc<crate::changes::FileDiff>,
        old_text: Option<Arc<str>>,
        new_text: Option<Arc<str>>,
    },
    /// Per-file `+N −N` stat rows — what the thin doc keeps of an edit
    /// (chat2-sync A1). The full diff upgrades this to [`ToolDetail::Diff`]
    /// via the sidecar fetch.
    Stats {
        stats: Arc<Vec<zuse_doc::ToolDiffStat>>,
    },
}

/// Max verbatim output lines per chip before the counted tail row.
pub const OUTPUT_DETAIL_MAX_LINES: usize = 24;

/// Max diff lines an inline tool-diff detail renders — the detail is one
/// stacked element inside its transcript row, so it must stay bounded
/// (~600 lines ≈ 12.6k px, several screens of context before the cut).
pub const DIFF_DETAIL_MAX_LINES: usize = 600;

/// Per-line height of an output detail block (diff blocks use the changes
/// pane's own [`crate::changes::DIFF_LINE_HEIGHT`]).
pub const OUTPUT_LINE_HEIGHT: f32 = 18.0;

/// Vertical padding of an output detail body (py(6) × 2).
const OUTPUT_BODY_PAD: f32 = 12.0;

/// The hairline between an expanded chip's header row and its detail body.
const DETAIL_SEPARATOR: f32 = 1.0;
/// An open tool call's command and output sit in a soft tonal card; this is
/// the room the card keeps below it before the next row.
const DETAIL_CARD_GAP: f32 = 6.0;
const DETAIL_CARD_INSET: f32 = 10.0;

/// Whether an open chip frames its body in the detail card: ordinary tool
/// calls do, while thoughts read as prose and subagents keep their own card.
fn detail_carded(tool: &ToolItem) -> bool {
    tool.kind == ToolItemKind::Call && !is_agent_tool(tool)
}

/// Build a tool part's expandable detail. A diff wins over raw output (it is
/// the more structured record of the same action); post-strip docs carry diff
/// STATS instead of inline diff text, which win the same way.
pub fn tool_detail(
    output: Option<&str>,
    diff: Option<&zuse_protocol::ToolDiff>,
    diff_stats: Option<&[zuse_doc::ToolDiffStat]>,
) -> Option<ToolDetail> {
    if let Some(diff) = diff {
        let mut file = diff_to_file(diff);
        if file.hunks.is_empty() {
            return None;
        }
        // A transcript diff renders as one stacked element inside its row —
        // cap it so a whole-file rewrite (or fetched full-diff blob) can't
        // build tens of thousands of elements per frame. The changes pane
        // has no such cap; it virtualizes per line.
        crate::changes::truncate_file_lines(&mut file, DIFF_DETAIL_MAX_LINES);
        return Some(ToolDetail::Diff {
            file: Arc::new(file),
            old_text: diff.old_text.as_deref().map(Arc::from),
            new_text: Some(Arc::from(diff.new_text.as_str())),
        });
    }
    if let Some(stats) = diff_stats.filter(|s| !s.is_empty()) {
        return Some(ToolDetail::Stats {
            stats: Arc::new(stats.to_vec()),
        });
    }
    let output = output?;
    let mut lines: Vec<SharedString> = output.lines().map(output_line).collect();
    // Trim trailing blank output lines so the block hugs its content.
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return None;
    }
    let truncated_by = lines.len().saturating_sub(OUTPUT_DETAIL_MAX_LINES);
    lines.truncate(OUTPUT_DETAIL_MAX_LINES);
    Some(ToolDetail::Output {
        lines,
        truncated_by,
    })
}

/// Chars kept per output line. Lines clip rather than wrap, but each one is
/// still shaped whole for selection — a minified megabyte must not be.
const OUTPUT_LINE_MAX_CHARS: usize = 8 * 1024;

/// One verbatim output line, cut to [`OUTPUT_LINE_MAX_CHARS`] with an ellipsis.
fn output_line(line: &str) -> SharedString {
    match line.char_indices().nth(OUTPUT_LINE_MAX_CHARS) {
        Some((cut, _)) => SharedString::from(format!("{}…", &line[..cut])),
        None => SharedString::from(line.to_owned()),
    }
}

/// Columns at which an invocation line soft-wraps into continuation lines.
/// The wrap is char-counted, not measured — block heights must be analytic —
/// so the budget is sized to fit the narrowest useful transcript pane.
pub const CALL_WRAP_COLS: usize = 80;

/// Soft-wrap one raw line into chunks of at most `cols` chars so a long
/// single-line command stays fully readable instead of ellipsizing. Breaks
/// after the last space within the budget when one sits in its back half,
/// else cuts at the budget (a path or token longer than a line).
fn wrap_cols(line: &str, cols: usize) -> Vec<SharedString> {
    let cols = cols.max(1);
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    while chars.len() - start > cols {
        let window = &chars[start..start + cols];
        let cut = window
            .iter()
            .rposition(|c| c.is_whitespace())
            .filter(|&ix| ix + 1 >= cols / 2)
            .map_or(cols, |ix| ix + 1);
        out.push(SharedString::from(window[..cut].iter().collect::<String>()));
        start += cut;
    }
    out.push(SharedString::from(
        chars[start..].iter().collect::<String>(),
    ));
    out
}

/// Build a chip's full-invocation block — the complete tool call the header
/// truncates to one line: the whole command, pattern, or URL, todo items one
/// per line, MCP/unknown input as pretty-printed JSON. Reuses the output
/// code-block payload so rendering and height stay one implementation.
pub fn call_block(call: &ToolCall) -> Option<ToolDetail> {
    let text: String = match call {
        ToolCall::Exec { command } => command.clone(),
        ToolCall::ReadFile { path } => path.clone(),
        ToolCall::WriteFile { path, content } => match content {
            Some(content) => format!("{path}\n{content}"),
            None => path.clone(),
        },
        ToolCall::EditFile { path, .. } => path.clone(),
        ToolCall::ApplyPatch { path } => path.clone().unwrap_or_else(|| "workspace".into()),
        ToolCall::Search { pattern, path } => match path {
            Some(path) => format!("{pattern} in {path}"),
            None => pattern.clone(),
        },
        ToolCall::Glob { pattern } => pattern.clone(),
        ToolCall::WebFetch { url, prompt } => match prompt {
            Some(prompt) => format!("{url}\n{prompt}"),
            None => url.clone(),
        },
        ToolCall::WebSearch { query } => query.clone(),
        ToolCall::Todo { items } => items
            .iter()
            .map(|i| {
                let mark = match i.status() {
                    zuse_protocol::TodoStatus::Completed => "[x]",
                    zuse_protocol::TodoStatus::InProgress => "[~]",
                    zuse_protocol::TodoStatus::Pending => "[ ]",
                };
                format!("{mark} {}", i.text)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        ToolCall::Mcp {
            server,
            tool,
            input,
        } => match input {
            Some(input) => format!(
                "{server} · {tool}\n{}",
                serde_json::to_string_pretty(input).unwrap_or_default()
            ),
            None => format!("{server} · {tool}"),
        },
        ToolCall::Unknown { name, input } => match input {
            Some(input) => format!(
                "{name}\n{}",
                serde_json::to_string_pretty(input).unwrap_or_default()
            ),
            None => name.clone(),
        },
    };
    let mut lines: Vec<SharedString> = text
        .lines()
        .flat_map(|l| wrap_cols(l, CALL_WRAP_COLS))
        .collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return None;
    }
    let truncated_by = lines.len().saturating_sub(OUTPUT_DETAIL_MAX_LINES);
    lines.truncate(OUTPUT_DETAIL_MAX_LINES);
    Some(ToolDetail::Output {
        lines,
        truncated_by,
    })
}

/// Reduce an inline [`zuse_protocol::ToolDiff`] to the changes pane's
/// [`crate::changes::FileDiff`]: hunks grouped with 3 context lines, dual
/// 1-based line numbers, unified-diff hunk headers, and add/del counts.
pub fn diff_to_file(diff: &zuse_protocol::ToolDiff) -> crate::changes::FileDiff {
    use crate::changes::{DiffLine, FileDiff, FileStatus, Hunk, LineKind};
    let old = diff.old_text.as_deref().unwrap_or("");
    let text_diff = similar::TextDiff::from_lines(old, &diff.new_text);
    let mut hunks = Vec::new();
    let (mut additions, mut deletions) = (0u32, 0u32);
    let mut max_line = 0u32;
    for group in text_diff.grouped_ops(3) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let old_range = first.old_range().start..last.old_range().end;
        let new_range = first.new_range().start..last.new_range().end;
        let header = format!(
            "@@ -{},{} +{},{} @@",
            old_range.start + 1,
            old_range.len(),
            new_range.start + 1,
            new_range.len(),
        );
        let mut lines = Vec::new();
        let mut hunk_lines = privacy::Lines::default();
        for op in &group {
            for change in text_diff.iter_changes(op) {
                let kind = match change.tag() {
                    similar::ChangeTag::Delete => {
                        deletions += 1;
                        LineKind::Del
                    }
                    similar::ChangeTag::Insert => {
                        additions += 1;
                        LineKind::Add
                    }
                    similar::ChangeTag::Equal => LineKind::Context,
                };
                let old_no = change.old_index().map(|n| n as u32 + 1);
                let new_no = change.new_index().map(|n| n as u32 + 1);
                max_line = max_line.max(old_no.unwrap_or(0)).max(new_no.unwrap_or(0));
                let text = change.value().trim_end_matches('\n').to_owned();
                lines.push(DiffLine {
                    kind,
                    old_no,
                    new_no,
                    sensitive: privacy::ranges(hunk_lines.read(&text)),
                    text,
                });
            }
        }
        hunks.push(Hunk { header, lines });
    }
    FileDiff {
        path: diff.path.clone(),
        old_path: None,
        status: if diff.old_text.is_none() {
            FileStatus::Added
        } else {
            FileStatus::Modified
        },
        binary: false,
        notices: Vec::new(),
        hunks,
        additions,
        deletions,
        max_line,
    }
}

#[derive(Clone)]
pub enum RowKind {
    ImageGeneration {
        tool: Arc<ToolItem>,
        assets: Arc<Vec<image_generation::GeneratedAsset>>,
        streaming: bool,
    },
    AgentSwitch {
        from: zuse_doc::parts::AgentIdentity,
        to: zuse_doc::parts::AgentIdentity,
    },
    GeneratedImage {
        owner: String,
        path: String,
        name: String,
        mime_type: String,
    },
    /// An agent's `show_visual` script, rendered inline by [`crate::visuals`].
    Visual {
        owner: String,
        path: String,
        title: String,
    },
    /// An agent's `show_ui` block: a component spec rendered natively by
    /// [`zuse_viewport::ui_block`].
    UiBlock {
        spec: Arc<str>,
    },
    /// The interactive view an MCP server's tool brought.
    McpApp(crate::mcp_app::Part),
    User {
        agent_reaction: Option<&'static str>,
        sender: Option<zuse_protocol::presentation::intern_message::InternSender>,
        /// Sent to an Intern from Slack: "#channel in Slack".
        origin: Option<(zuse_protocol::slack::Service, SharedString)>,
        /// Visible prompt (attachment-ref trailer already stripped). When the
        /// prompt carries file mentions this is the *projected* display text —
        /// chip labels in place of the raw Markdown links.
        text: SharedString,
        /// File-mention chips over `text`, in display-byte terms. Computed
        /// once per entry change in [`rows_for_entry`] (rows are cached by
        /// fingerprint), never per frame. Empty for ordinary prompts.
        mentions: Arc<Vec<crate::composer::SentMentionSpan>>,
        /// Image refs parsed out of the message text (message-attachments.ts):
        /// thumbnails load from the owning device via ReadAttachmentChunk.
        attachments: Arc<Vec<crate::attachments::UserImageAttachment>>,
        /// Context the prompt folded in as text, lifted back out by `badges`.
        badges: Arc<Vec<crate::badges::MessageBadge>>,
        /// Workspace files the prompt mentioned, lifted out of `text` to
        /// render as chips above the bubble.
        files: Arc<Vec<SharedString>>,
        /// Optimistic echo not yet confirmed by a doc frame.
        pending: bool,
        /// A coordinator turn the Intern engine assembled: `text` is its
        /// short version and this is everything the agent received, shown
        /// only behind "Show full prompt", when it differs from `text`.
        full_prompt: Option<SharedString>,
        /// An engine-generated Intern turn: its header reads "Sent from
        /// Intern". The owner's own coordinator messages are not.
        intern: bool,
    },
    /// One top-level markdown block of a completed message.
    Markdown {
        tree: Arc<BlockTree>,
        block_ix: usize,
    },
    /// One top-level block of a STREAMING message. Split per block like
    /// completed rows (only the tail blocks' versions change per commit, so
    /// the settled prefix is never respliced or re-rendered); rendered with
    /// the fade veil.
    LiveMarkdown {
        tree: Arc<BlockTree>,
        block_ix: usize,
    },
    /// Public outcome of a coordinator action. No raw command or output.
    InternOutcome {
        label: SharedString,
        /// The thread it started, when it started exactly one: the row
        /// opens it beside the chat.
        thread: Option<SharedString>,
    },
    /// An Intern saved an automation with its `intern_automation` tool: one
    /// muted line with its name and whether it was on, that opens it on the
    /// Intern's page. Read from the tool's result, never from the reply.
    AutomationSaved {
        id: SharedString,
        name: SharedString,
        enabled: bool,
    },
    ToolGroup {
        summary: ToolGroupSummary,
        tools: Arc<Vec<ToolItem>>,
        /// The streaming entry's trailing group: its unresolved calls are
        /// running, so the header and chips shimmer. Never opens the group.
        live: bool,
        /// Compact-mode work header. Expanded content is sibling rows tagged
        /// [`Row::compact_fold`], not chips.
        compact_shell: bool,
        /// Compactions inside a work fold, which its header names.
        compactions: usize,
    },
    /// A context compaction: a divider between the history it folded and
    /// what follows. A work fold holds the ones that succeeded.
    Compaction(Compaction),
    /// A native workflow run: its own board row (phases × agent tiles),
    /// never folded into a tool group.
    WorkflowRun {
        tool: Arc<ToolItem>,
    },
    InputChip {
        /// First question's header (chat-view.tsx `InputChip`: the resolved
        /// chip shows it; unresolved shows "Awaiting your answer…" — which
        /// stays TRUE even across a run death: the composer keeps the panel
        /// up until the user answers, and the engine delivers a dead run's
        /// answer as a resumed turn).
        header: SharedString,
        /// The question's request: the composer serves it while open.
        request_id: SharedString,
        resolved: bool,
        /// The landing row of an answer the composer is still moving here:
        /// laid out, not painted (`crate::question_card::reserved_card`).
        reserved: bool,
        /// Each answered question with what the user chose, in question
        /// order. Empty while pending and on rows saved without answers
        /// (auto-declined, or written by an older engine).
        answered: Arc<[AnsweredQuestion]>,
    },
    ErrorChip {
        message: SharedString,
    },
    /// The fork seam: a labeled divider between copied history and the
    /// chat's own turns.
    ForkMarker {
        source_chat_id: SharedString,
        source_title: SharedString,
    },
    /// Where the chat moved between computers: a labeled divider,
    /// "Moved to Cloud" or "Moved back to <device>".
    Moved {
        label: SharedString,
    },
    /// The pull request this turn opened, followed live by
    /// [`crate::pull_request_card::PullRequestCard`].
    PullRequestCard {
        opened: crate::pull_request_card::OpenedPullRequest,
    },
}

/// How a context compaction stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Compaction {
    Running,
    /// Settled, with the context's size before and after when reported.
    Done {
        tokens: Option<(u64, u64)>,
    },
    Failed,
}

/// A compaction call's state. A turn that ended before the compaction
/// settled reads as failed rather than running forever.
fn compaction(
    call: &ToolCall,
    resolved: bool,
    is_error: bool,
    streaming: bool,
    output: Option<&str>,
) -> Option<Compaction> {
    if !zuse_model::is_compaction(call) {
        return None;
    }
    Some(match (resolved, is_error) {
        (false, _) if streaming => Compaction::Running,
        (false, _) | (true, true) => Compaction::Failed,
        (true, false) => Compaction::Done {
            tokens: output.and_then(zuse_model::compaction_tokens),
        },
    })
}

fn generated_image_devices(owner: &str, fallback: &[String]) -> Vec<String> {
    let mut devices = Vec::new();
    for device in std::iter::once(owner).chain(fallback.iter().map(String::as_str)) {
        if !device.is_empty() && !devices.iter().any(|id| id == device) {
            devices.push(device.to_owned());
        }
    }
    devices
}

/// A transcript row: stable id + content version (diff key) + block payload.
#[derive(Clone)]
pub struct Row {
    pub id: SharedString,
    pub version: u64,
    /// First row of its message entry (gets the turn gap).
    pub turn_start: bool,
    pub kind: RowKind,
    /// The owning message entry — hover anywhere on the entry's rows reveals
    /// its timestamp strip (zuse chat-view.tsx `group`/`group-hover`).
    pub entry_id: SharedString,
    /// Epoch-ms for the 16px hover-timestamp strip UNDER this row: set on the
    /// LAST row of a completed entry (user rows always; assistant rows only
    /// once streaming ends — "the turn isn't at a time yet", chat-view.tsx).
    pub timestamp: Option<i64>,
    /// Text copied by the entry-level hover action. Present only on the last
    /// settled row, beside the timestamp; tools and transport-only metadata
    /// are deliberately excluded.
    pub copy_text: Option<SharedString>,
    /// Hidden while the named compact-work fold is closed.
    pub compact_fold: Option<SharedString>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReplyJoin {
    /// One bubble, drawn across rows.
    Text,
    /// A bubble of its own, tucked close.
    Message,
}

impl Row {
    // Only a plain, engine-attributed summary can shed its message chrome.
    // Preserve rich messages and the disclosure in non-coordinator views.
    fn is_intern_update(&self) -> bool {
        matches!(&self.kind, RowKind::User {
            intern: true, sender: Some(_), full_prompt: None,
            text, mentions, attachments, badges, files, ..
        } if !text.is_empty() && !text.contains('\n') && mentions.is_empty()
            && attachments.is_empty() && badges.is_empty() && files.is_empty())
    }

    /// How a reply's next row sits under this one in the same message: more
    /// of the same text, or a separate thing it went on to say.
    fn reply_join(&self, next: &Row) -> Option<ReplyJoin> {
        (self.entry_id == next.entry_id && self.is_reply_text() && next.is_reply_text()).then(
            || {
                if part_prefix(&self.id) == part_prefix(&next.id) {
                    ReplyJoin::Text
                } else {
                    ReplyJoin::Message
                }
            },
        )
    }

    fn is_heading(&self) -> bool {
        match &self.kind {
            RowKind::Markdown { tree, block_ix } | RowKind::LiveMarkdown { tree, block_ix } => tree
                .blocks
                .get(*block_ix)
                .is_some_and(|top| matches!(top.block, Block::Heading { .. })),
            _ => false,
        }
    }

    fn is_reply_text(&self) -> bool {
        matches!(
            self.kind,
            RowKind::Markdown { .. } | RowKind::LiveMarkdown { .. }
        )
    }
}

/// A chat's start as its header label says it: "Today 12:37 PM",
/// "Yesterday 9:05 AM", "Dec 3, 4:10 PM", or with the year once it is not
/// this one ("Dec 3, 2025, 4:10 PM"), in `tz`.
pub(crate) fn day_time_label<Tz: chrono::TimeZone>(
    ms: i64,
    now: chrono::DateTime<chrono::Utc>,
    tz: &Tz,
) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    use chrono::Datelike;
    let at = chrono::DateTime::from_timestamp_millis(ms)?.with_timezone(tz);
    let today = now.with_timezone(tz).date_naive();
    let day = at.date_naive();
    let time = at.format("%-I:%M %p");
    Some(if day == today {
        format!("Today {time}")
    } else if today.pred_opt() == Some(day) {
        format!("Yesterday {time}")
    } else if day.year() == today.year() {
        format!("{}, {time}", at.format("%b %-d"))
    } else {
        format!("{}, {time}", at.format("%b %-d, %Y"))
    })
}

/// Absolute hover-timestamp label, e.g. "Jul 1, 3:45 PM" — the exact
/// `formatTimestamp` shape (utils.ts: short month, numeric day, hour,
/// 2-digit minutes, no leading zero on the hour). Pure over an explicit
/// timezone so tests don't depend on the host's local time.
pub fn format_timestamp<Tz: chrono::TimeZone>(ms: i64, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    match chrono::DateTime::from_timestamp_millis(ms) {
        Some(utc) => utc
            .with_timezone(tz)
            .format("%b %-d, %-I:%M %p")
            .to_string(),
        None => String::new(),
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x1_0000_01b3);
    }
    hash
}

fn tool_fingerprint(tools: &[ToolItem], live: bool) -> u64 {
    let mut acc = Vec::with_capacity(tools.len() * 8 + 1);
    for t in tools {
        acc.extend_from_slice(t.part_id.as_bytes());
        acc.push(0);
        let (label, detail) = tool_chip_content(&t.call);
        acc.extend_from_slice(label.as_bytes());
        acc.extend_from_slice(&(detail.len() as u32).to_le_bytes());
        acc.push(t.is_error as u8 | (t.resolved as u8) << 1);
        // Thought/note chips share `ToolCall::Unknown` — the kind is the
        // label/icon discriminator, so a flip must re-splice.
        acc.push(t.kind as u8);
        acc.push(t.images.len() as u8);
        // Detail payload arriving (or growing) must re-splice the row even
        // when the resolved bit didn't change.
        match t.detail.as_deref() {
            None => acc.push(0),
            Some(ToolDetail::Output {
                lines,
                truncated_by,
            }) => {
                acc.push(1);
                acc.extend_from_slice(&(lines.len() as u32).to_le_bytes());
                acc.extend_from_slice(&(*truncated_by as u32).to_le_bytes());
                let bytes: usize = lines.iter().map(|l| l.len()).sum();
                acc.extend_from_slice(&(bytes as u32).to_le_bytes());
            }
            Some(ToolDetail::Thought {
                lines,
                truncated_by,
            }) => {
                // Byte-exact plus style bits: a live mend can restyle runs
                // without changing the flattened length, and the row must
                // still re-splice.
                acc.push(4);
                acc.extend_from_slice(&(lines.len() as u32).to_le_bytes());
                acc.extend_from_slice(&(*truncated_by as u32).to_le_bytes());
                for line in lines {
                    for run in line {
                        acc.extend_from_slice(run.text.as_bytes());
                        acc.push(
                            run.style.bold as u8
                                | (run.style.italic as u8) << 1
                                | (run.style.code as u8) << 2
                                | (run.style.strikethrough as u8) << 3
                                | (run.style.link.is_some() as u8) << 4,
                        );
                    }
                    acc.push(b'\n');
                }
            }
            Some(ToolDetail::Diff { file, .. }) => {
                acc.push(2);
                acc.extend_from_slice(file.path.as_bytes());
                acc.extend_from_slice(&file.additions.to_le_bytes());
                acc.extend_from_slice(&file.deletions.to_le_bytes());
                acc.extend_from_slice(&(file.hunks.len() as u32).to_le_bytes());
            }
            Some(ToolDetail::Stats { stats }) => {
                acc.push(3);
                for stat in stats.iter() {
                    acc.extend_from_slice(stat.path.as_bytes());
                    acc.extend_from_slice(&stat.additions.to_le_bytes());
                    acc.extend_from_slice(&stat.deletions.to_le_bytes());
                }
            }
        }
        // The invocation block is pure over `call`, which the one-line hash
        // above only covers by length — hash its bytes so an in-place call
        // update (a streaming MCP input, a growing todo list) re-splices.
        if let Some(ToolDetail::Output {
            lines,
            truncated_by,
        }) = t.invocation.as_deref()
        {
            for line in lines {
                acc.extend_from_slice(line.as_bytes());
            }
            acc.extend_from_slice(&(*truncated_by as u32).to_le_bytes());
        }
        // Sidecar refs arriving after the resolve tick must re-splice too —
        // they add the fetch affordance without changing the detail payload.
        acc.push(t.output_ref.is_some() as u8 | (t.diff_ref.is_some() as u8) << 1);
        // Subagent lifecycle mutates the chip in place (status flips, the
        // live tail grows) — hash it so the row re-splices on every change.
        acc.push(
            t.subagent_ref.is_some() as u8
                | match t.subagent_status {
                    None => 0,
                    Some(SubagentStatus::Running) => 1 << 1,
                    Some(SubagentStatus::Done) => 2 << 1,
                    Some(SubagentStatus::Failed) => 3 << 1,
                },
        );
        if let Some(tail) = &t.subagent_tail {
            acc.extend_from_slice(tail.as_bytes());
        }
    }
    acc.push(live as u8);
    fnv1a(&acc)
}

/// Clipboard payload for an assistant/system entry: authored text parts in
/// document order, preserving Markdown while excluding tool traces and other
/// structured parts. A folded turn starts at `start`, its reply, so it copies
/// what it shows and not the narration under its header.
fn assistant_copy_text(entry: &SessionMessageEntry, start: usize) -> Option<SharedString> {
    let text = entry
        .parts
        .iter()
        .skip(start)
        .filter_map(|part| match part {
            // Inspect the trimmed view only to reject empty parts. Copy the
            // original bytes so indentation-based code blocks and Markdown
            // hard-break whitespace survive the clipboard round trip.
            MessagePart::Text { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    (!text.is_empty()).then(|| text.into())
}

/// Conservative first-frame fallback for whether a prompt may need a fold
/// affordance. Once the text element has measured, `render_user_body` replaces
/// this proxy with the exact wrapped-line count, so glyph width and script no
/// longer affect eligibility heuristically.
pub fn user_message_needs_collapse(text: &str) -> bool {
    text.lines().count() > USER_COLLAPSED_LINES || text.chars().count() > USER_COLLAPSE_CHARS
}

/// Layout transitions need more time when they travel farther, otherwise a
/// 1,000px pasted log crosses the screen in the same 200ms as a six-line note
/// and reads as a snap. Keep ordinary messages close to the catalog RESIZE
/// timing, then scale to an 850ms ceiling for genuinely large pasted content.
pub fn user_resize_duration_ms(height_delta: f32) -> u64 {
    (220.0 + height_delta.max(0.0) * 0.32).min(850.0).round() as u64
}

/// Short folds keep the app's familiar decisive ease-out. Large folds use
/// ease-in-out so thousands of pixels do not disappear in the first few frames
/// of an aggressively front-loaded curve.
pub fn user_resize_spec(height_delta: f32) -> motion::MotionSpec {
    let curve = if height_delta > 500.0 {
        motion::EASE_IN_OUT
    } else {
        motion::EASE_OUT
    };
    motion::MotionSpec::new(user_resize_duration_ms(height_delta), curve)
}

#[cfg(test)]
thread_local! { static FORBID_ROW_PREPARATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

/// The whole prompt behind an engine-generated Intern turn, when it says more
/// than the short text shown. The owner's own messages, Slack requests and
/// ordinary messages show their text as before.
fn intern_full_prompt(
    source: Option<&zuse_protocol::slack::MessageSource>,
    raw: &str,
) -> Option<SharedString> {
    use zuse_protocol::presentation::{intern_message, intern_threads};
    let raw = intern_message::without_header(intern_threads::delegated_message(raw));
    match source {
        Some(
            source @ (zuse_protocol::slack::MessageSource::Intern { typed: false, .. }
            | zuse_protocol::slack::MessageSource::GitHub { .. }),
        ) if !raw.trim().is_empty() && Some(raw.trim()) != source.text().map(str::trim) => {
            Some(raw.to_owned().into())
        }
        _ => None,
    }
}

fn intern_prompt_label(open: bool) -> &'static str {
    if open {
        "Hide full prompt"
    } else {
        "Show full prompt"
    }
}

/// Build the block rows of one (already continuation-joined) entry.
///
/// `parse` maps `(part_key, text)` to a block tree — the entity supplies
/// incremental parsers for live parts and a cache for complete ones; tests pass
/// a plain `parse_full`.
/// `compact` is the transcript's compact mode: every working step of the
/// turn — tool calls, thoughts, and the narration text between them — folds
/// into ONE collapsed [`RowKind::ToolGroup`], so only the reply text (the
/// trailing run of text parts) stays a visible row.
pub fn rows_for_entry(
    entry: &SessionMessageEntry,
    pending: bool,
    compact: bool,
    parse: &mut dyn FnMut(&str, &str) -> Arc<BlockTree>,
) -> Vec<Row> {
    #[cfg(test)]
    FORBID_ROW_PREPARATION
        .with(|forbidden| assert!(!forbidden.get(), "row preparation ran on the UI thread"));
    let mut rows: Vec<Row> = Vec::new();
    let streaming = entry.status == Some(MessageStatus::Streaming);
    let entry_id: SharedString = entry.id.clone().into();

    if entry.role == MessageRole::User {
        let source = entry.parts.iter().find_map(|part| match part {
            MessagePart::MessageSource { source, .. } => Some(source.clone()),
            _ => None,
        });
        let raw: String = entry
            .parts
            .iter()
            .filter_map(|p| match p {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let full_prompt = intern_full_prompt(source.as_ref(), &raw);
        let wake = match &source {
            Some(zuse_protocol::slack::MessageSource::Intern {
                typed: false,
                sender,
                ..
            }) => Some(sender),
            _ => None,
        };
        let intern = wake.is_some();
        // What the lead was told about shows as cards, not again as messages.
        if wake.is_some_and(|sender| {
            sender.intern_id == zuse_protocol::lead::INTERN_ID
                || zuse_protocol::presentation::intern_message::is_introduction(&entry.id)
        }) {
            return rows;
        }
        // Subagent transcripts saved before the adapter dropped the CLI's
        // image notes hold them as user entries: no bubble for those.
        if source.is_none() && zuse_protocol::presentation::image_note::is_image_note(&raw) {
            return rows;
        }
        let raw = source
            .as_ref()
            .and_then(|s| s.text().map(str::to_owned))
            .unwrap_or(raw);
        // An Intern reads the Slack or Discord ids with the request; people see the
        // channel above the bubble instead.
        let (raw, origin) = match zuse_protocol::slack::InternRequest::is_message_id(&entry.id)
            .then(|| zuse_protocol::slack::InternRequest::parse(&raw))
            .flatten()
        {
            Some(request) => {
                let place = match request.channel_name {
                    Some(channel) => format!("#{channel} in {}", request.service.name()),
                    None => request.service.name().into(),
                };
                (
                    request.text.to_owned(),
                    Some((request.service, SharedString::from(place))),
                )
            }
            None => (raw, None),
        };
        // Attachment refs ride the plain text (the `withAttachments`
        // transport); split them back out for the thumbnail strip.
        let parsed = crate::attachments::parse_user_message_images(&raw);
        // File mentions render as chips here too, not just in the composer.
        // The projection is pure over the text, so the source content hash
        // below also covers the projected chips.
        // Lifted before the mention projection, so a comment body's own
        // Markdown never lands in the bubble.
        let (body, badges) = crate::badges::split(&parsed.text);
        // What the thread's agent reads of where its task came from is not
        // for people: the task shows, under the Intern that gave it.
        let body = zuse_protocol::presentation::intern_threads::delegated_message(&body);
        let (sender, body) = match zuse_protocol::presentation::intern_message::parse_display(body)
        {
            Some((sender, body)) => (Some(sender), body.to_owned()),
            None => (None, agent_message_display(body)),
        };
        // A Slack request reads like any message sent on someone's behalf.
        // The owner's own coordinator message reads as theirs, unattributed.
        let sender = sender.or_else(|| {
            source
                .as_ref()
                .filter(|s| !s.is_typed())
                .map(|s| s.sender())
        });
        // Draft chips become attachment references above the sent bubble.
        // Resolve uploads before lifting their spans so ordinary text and links
        // keep their original meaning; the draft editor is unaffected.
        let chips = zuse_protocol::attachment_mentions::attachment_mentions(&body);
        let attachments = parsed.attachments;
        let (text, mut mentions) = match crate::composer::sent_mention_display(&body) {
            Some((display, spans)) => (display, spans),
            None => (body, Vec::new()),
        };
        for span in &mut mentions {
            let Some(chip) = chips
                .iter()
                .find(|chip| Some(chip.index) == span.attachment)
            else {
                continue;
            };
            span.upload = attachments
                .iter()
                .find(|att| crate::attachments::chip_names_attachment(chip, &att.path))
                .map(|att| att.path.clone().into());
        }
        let copy_text = (!text.trim().is_empty())
            .then(|| SharedString::from(crate::composer::display_with_link_urls(&text, &mentions)));
        let (text, mentions, files) = lift_file_mentions(&text, mentions);
        let mut rows = Vec::new();
        for part in &entry.parts {
            if let MessagePart::AgentContext {
                agent,
                previous_agent: Some(previous),
                ..
            } = part
            {
                rows.push(Row {
                    id: format!("{}#agent-switch", entry.id).into(),
                    version: fnv1a(&serde_json::to_vec(part).unwrap_or_default()),
                    turn_start: true,
                    kind: RowKind::AgentSwitch {
                        from: previous.clone(),
                        to: agent.clone(),
                    },
                    entry_id: entry_id.clone(),
                    timestamp: None,
                    copy_text: None,
                    compact_fold: None,
                });
            }
        }
        let turn_start = rows.is_empty();
        rows.push(Row {
            id: entry.id.clone().into(),
            version: if source.is_some() {
                fnv1a(
                    &serde_json::to_vec(&(
                        raw.as_str(),
                        &source,
                        pending,
                        turn_start,
                        full_prompt.as_ref().map(|full| full.len()),
                    ))
                    .unwrap_or_default(),
                )
            } else {
                (fnv1a(raw.as_bytes()) << 1) | pending as u64 | ((!turn_start) as u64) << 62
            },
            turn_start,
            kind: RowKind::User {
                agent_reaction: None,
                sender,
                origin,
                text: text.into(),
                mentions: Arc::new(mentions),
                attachments: Arc::new(attachments),
                badges: Arc::new(badges),
                files: Arc::new(files),
                pending,
                full_prompt,
                intern,
            },
            entry_id,
            // User rows always carry the strip (chat-view.tsx: whenever
            // `createdAt` exists — the optimistic echo included).
            timestamp: Some(entry.created_at),
            copy_text,
            compact_fold: None,
        });
        return rows;
    }

    // Assistant/system: split parts into block rows, folding consecutive
    // ordinary tools. Agent/spawn chips flush into their own group so they
    // never share a collapse with Reads/Runs.
    let last_part_ix = entry.parts.len().saturating_sub(1);
    // Compact mode's reply boundary: the index where the turn's TRAILING run
    // of non-empty text parts begins. Every text part before it is narration
    // that folds into the single work group; the run itself stays visible
    // rows. While the turn still STREAMS there is no reply yet — a "tail"
    // text would only fold back in once work resumes, so it rides the group
    // too and nothing visible expands by default. `None` means the turn ends
    // on work (or is mid-flight) — only the accordion renders.
    let reply_start = (compact && !streaming)
        .then(|| {
            let mut start = entry.parts.iter().rposition(
                |part| matches!(part, MessagePart::Text { text, .. } if !text.trim().is_empty()),
            )?;
            while start > 0
                && matches!(
                    &entry.parts[start - 1],
                    MessagePart::Text { text, .. } if !text.trim().is_empty()
                )
            {
                start -= 1;
            }
            Some(start)
        })
        .flatten();
    let mut group_ix = 0usize;
    let mut pending_group: Vec<ToolItem> = Vec::new();
    let mut group_last_part_ix = 0usize;
    // Compact mode: the row index the single work group lands at — the
    // position of the FIRST foldable part, so Input/Error chips ahead of it
    // keep their doc order.
    let mut compact_group_pos: Option<usize> = None;

    let flush_group =
        |rows: &mut Vec<Row>, group: &mut Vec<ToolItem>, group_ix: &mut usize, last_ix: usize| {
            if group.is_empty() {
                return;
            }
            let tools = std::mem::take(group);
            // Narration or a parallel tool can follow an unfinished call.
            // Keep that call's running label and shimmer until it resolves.
            let live = streaming
                && (last_ix == last_part_ix
                    || tools
                        .iter()
                        .any(|t| t.kind == ToolItemKind::Call && !t.resolved));
            rows.push(Row {
                id: format!("{}#g{}", entry.id, group_ix).into(),
                version: tool_fingerprint(&tools, live),
                turn_start: false,
                kind: RowKind::ToolGroup {
                    summary: tool_group_summary(&tools, live),
                    tools: Arc::new(tools),
                    live,
                    compact_shell: false,
                    compactions: 0,
                },
                entry_id: entry.id.clone().into(),
                timestamp: None,
                copy_text: None,
                compact_fold: None,
            });
            *group_ix += 1;
        };

    for (part_ix, part) in entry.parts.iter().enumerate() {
        match part {
            MessagePart::Tool {
                call,
                is_error,
                resolved,
                output,
                computer_label,
                diff,
                output_ref,
                output_bytes,
                diff_ref,
                diff_stats,
                subagent_ref,
                subagent_status,
                subagent_tail,
                ..
            } => {
                // A published UI block is the visible output; its call only
                // shows when it failed, so the agent's error stays legible.
                if *resolved && !*is_error && is_show_ui_call(call) {
                    continue;
                }
                // A Zuse MCP `create_chats` batch expands into one agent item
                // per child chat so it groups and renders like native subagents.
                if let Some(("create_chats", Some(input))) = zuse_child_chat_call(call)
                    && let Some(requests) =
                        input.get("requests").and_then(serde_json::Value::as_array)
                {
                    let child_reqs: Vec<&serde_json::Value> = requests
                        .iter()
                        .filter(|req| {
                            req.get("kind").and_then(serde_json::Value::as_str) != Some("chat")
                        })
                        .collect();
                    if !child_reqs.is_empty() {
                        if compact {
                            compact_group_pos.get_or_insert(rows.len());
                        } else if pending_group
                            .first()
                            .is_some_and(|head| !is_agent_tool(head))
                        {
                            flush_group(
                                &mut rows,
                                &mut pending_group,
                                &mut group_ix,
                                group_last_part_ix,
                            );
                        }
                        for (ix, req) in child_reqs.into_iter().enumerate() {
                            let item_err = *is_error
                                || req.get("isError").and_then(serde_json::Value::as_bool)
                                    == Some(true);
                            pending_group.push(ToolItem {
                                part_id: format!("{}#chat{ix}", part.id()),
                                call: ToolCall::Mcp {
                                    server: "zuse".into(),
                                    tool: "create_chat".into(),
                                    input: Some(req.clone()),
                                },
                                computer_request: None,
                                computer_name: None,
                                is_error: item_err,
                                resolved: *resolved,
                                detail: None,
                                invocation: None,
                                output_ref: None,
                                output_bytes: None,
                                diff_ref: None,
                                subagent_ref: None,
                                subagent_status: None,
                                subagent_tail: None,
                                kind: ToolItemKind::Call,
                                images: Arc::from([]),
                            });
                        }
                        group_last_part_ix = part_ix;
                        continue;
                    }
                }
                let item = ToolItem {
                    part_id: part.id().to_owned(),
                    call: if image_generation::is_generation_call(call) {
                        image_generation::display_call(call)
                    } else {
                        call.clone()
                    },
                    computer_request: computer_command(call)
                        .and_then(|_| output.as_deref())
                        .and_then(computer_request_id),
                    computer_name: computer_label.clone(),
                    is_error: *is_error,
                    resolved: *resolved,
                    detail: tool_detail(output.as_deref(), diff.as_ref(), diff_stats.as_deref())
                        .map(Arc::new),
                    invocation: if image_generation::is_generation_call(call) {
                        None
                    } else {
                        call_block(call).map(Arc::new)
                    },
                    output_ref: output_ref.clone().map(SharedString::from),
                    output_bytes: *output_bytes,
                    diff_ref: diff_ref.clone().map(SharedString::from),
                    subagent_ref: subagent_ref.clone().map(SharedString::from),
                    subagent_status: *subagent_status,
                    subagent_tail: subagent_tail.clone().map(SharedString::from),
                    kind: ToolItemKind::Call,
                    images: if image_generation::is_generation_call(call) {
                        crate::tool_images::output_image_paths(output.as_deref())
                    } else {
                        crate::tool_images::image_paths(call, output.as_deref())
                    },
                };
                if image_generation::is_generation_call(call) {
                    if !compact {
                        flush_group(
                            &mut rows,
                            &mut pending_group,
                            &mut group_ix,
                            group_last_part_ix,
                        );
                    }
                    let assets = image_generation::assets(entry, part.id());
                    let version = tool_fingerprint(std::slice::from_ref(&item), streaming)
                        ^ fnv1a(format!("{assets:?}").as_bytes());
                    rows.push(Row {
                        id: format!("{}#{}-generation", entry.id, item.part_id).into(),
                        version,
                        turn_start: false,
                        kind: RowKind::ImageGeneration {
                            tool: Arc::new(item),
                            assets: Arc::new(assets),
                            streaming,
                        },
                        entry_id: entry_id.clone(),
                        timestamp: None,
                        copy_text: None,
                        compact_fold: None,
                    });
                    continue;
                }
                if let Some(state) =
                    compaction(call, *resolved, *is_error, streaming, output.as_deref())
                {
                    if !compact {
                        flush_group(
                            &mut rows,
                            &mut pending_group,
                            &mut group_ix,
                            group_last_part_ix,
                        );
                    }
                    rows.push(Row {
                        id: format!("{}#{}", entry.id, item.part_id).into(),
                        version: fnv1a(format!("{state:?}").as_bytes()),
                        turn_start: false,
                        kind: RowKind::Compaction(state),
                        entry_id: entry_id.clone(),
                        timestamp: None,
                        copy_text: None,
                        compact_fold: None,
                    });
                    continue;
                }
                if *resolved
                    && !*is_error
                    && let Some(saved) = zuse_doc::parts::saved_automation(call)
                {
                    if !compact {
                        flush_group(
                            &mut rows,
                            &mut pending_group,
                            &mut group_ix,
                            group_last_part_ix,
                        );
                    }
                    rows.push(Row {
                        id: format!("{}#{}-automation", entry.id, item.part_id).into(),
                        version: fnv1a(format!("{saved:?}").as_bytes()),
                        turn_start: false,
                        kind: RowKind::AutomationSaved {
                            id: saved.id.into(),
                            name: single_line(&saved.name).into(),
                            enabled: saved.enabled,
                        },
                        entry_id: entry_id.clone(),
                        timestamp: None,
                        copy_text: None,
                        compact_fold: None,
                    });
                    continue;
                }
                if call.is_workflow_run() {
                    // A workflow run is its own board row, in both modes: a
                    // background run must stay visible while it works.
                    if !compact {
                        flush_group(
                            &mut rows,
                            &mut pending_group,
                            &mut group_ix,
                            group_last_part_ix,
                        );
                    }
                    rows.push(Row {
                        id: format!("{}#{}", entry.id, item.part_id).into(),
                        version: workflow_row_version(&item),
                        turn_start: false,
                        kind: RowKind::WorkflowRun {
                            tool: Arc::new(item),
                        },
                        entry_id: entry_id.clone(),
                        timestamp: None,
                        copy_text: None,
                        compact_fold: None,
                    });
                    continue;
                }
                if compact {
                    // Compact mode keeps ONE group for the whole turn —
                    // agent chips fold in with everything else, so the genus
                    // split below never runs.
                    compact_group_pos.get_or_insert(rows.len());
                } else if pending_group
                    .first()
                    .is_some_and(|head| is_agent_tool(head) != is_agent_tool(&item))
                {
                    // Agent chips don't share a fold with ordinary tools:
                    // flush whenever the genus flips so each group is uniform.
                    flush_group(
                        &mut rows,
                        &mut pending_group,
                        &mut group_ix,
                        group_last_part_ix,
                    );
                }
                pending_group.push(item);
                group_last_part_ix = part_ix;
            }
            // Thinking rides the SAME accordion as the tools around it
            // (user request) — a thought chip in the group, not its own row.
            MessagePart::Reasoning { id: part_id, text } => {
                if text.trim().is_empty() {
                    continue;
                }
                // Live only while it is the tail of a streaming reply — once
                // text or a tool follows, the thought is finished even though
                // the entry still streams.
                let live = streaming && part_ix == last_part_ix;
                // The same parse wiring as text parts: incremental while
                // streaming, hanging inline markers mended for display, the
                // settled cache once complete.
                let tree = parse(&format!("{}#{}", entry.id, part_id), text);
                let item = thought_item(part_id, &tree, live);
                if compact {
                    compact_group_pos.get_or_insert(rows.len());
                } else if pending_group.first().is_some_and(is_agent_tool) {
                    // Thoughts join ordinary tool groups; agent (spawn-link)
                    // groups stay pure, exactly like the tool genus rule.
                    flush_group(
                        &mut rows,
                        &mut pending_group,
                        &mut group_ix,
                        group_last_part_ix,
                    );
                }
                pending_group.push(item);
                group_last_part_ix = part_ix;
            }
            other => {
                // Compact mode: narration text folds into the single group as
                // a "Wrote" chip — only the reply (the trailing text run)
                // stays a row.
                if compact
                    && let MessagePart::Text { id: part_id, text } = other
                    && !text.trim().is_empty()
                    && reply_start.is_none_or(|start| part_ix < start)
                {
                    compact_group_pos.get_or_insert(rows.len());
                    let tree = parse(&format!("{}#{}", entry.id, part_id), text);
                    let live = streaming && part_ix == last_part_ix;
                    pending_group.push(note_item(part_id, &tree, live));
                    group_last_part_ix = part_ix;
                    continue;
                }
                if !compact {
                    flush_group(
                        &mut rows,
                        &mut pending_group,
                        &mut group_ix,
                        group_last_part_ix,
                    );
                }
                match other {
                    MessagePart::Text { id: part_id, text } => {
                        if text.trim().is_empty() {
                            continue;
                        }
                        let key = format!("{}#{}", entry.id, part_id);
                        let tree = parse(&key, text);
                        // Live and completed parts split identically — one row
                        // per top-level block, same ids, so the live→complete
                        // handoff never changes row identity. The version is a
                        // content hash of the block's bytes (LSB = streaming),
                        // so a commit only splices rows whose bytes actually
                        // changed — the settled prefix of a live reply is
                        // untouched (and its render caches stay valid).
                        for block_ix in 0..tree.blocks.len() {
                            let range = &tree.blocks[block_ix].range;
                            let end = range.end.min(text.len());
                            let bytes = text
                                .as_bytes()
                                .get(range.start.min(end)..end)
                                .unwrap_or_default();
                            let version = (fnv1a(bytes) << 1) | streaming as u64;
                            rows.push(Row {
                                id: format!("{key}.{block_ix}").into(),
                                version,
                                turn_start: false,
                                entry_id: entry_id.clone(),
                                timestamp: None,
                                copy_text: None,
                                compact_fold: None,
                                kind: if streaming {
                                    RowKind::LiveMarkdown {
                                        tree: tree.clone(),
                                        block_ix,
                                    }
                                } else {
                                    RowKind::Markdown {
                                        tree: tree.clone(),
                                        block_ix,
                                    }
                                },
                            });
                        }
                    }
                    MessagePart::Image {
                        id: part_id,
                        path,
                        name,
                        mime_type,
                    } => {
                        if entry.parts.iter().any(|part| matches!(part, MessagePart::Tool { id, call, .. } if image_generation::is_generation_call(call) && image_generation::owns_image(id, part_id))) { continue; }
                        rows.push(Row {
                            id: format!("{}#{}", entry.id, part_id).into(),
                            version: fnv1a(
                                format!("{}\0{path}\0{name}\0{mime_type}", entry.device_id)
                                    .as_bytes(),
                            ),
                            turn_start: false,
                            entry_id: entry_id.clone(),
                            timestamp: None,
                            copy_text: None,
                            compact_fold: None,
                            kind: RowKind::GeneratedImage {
                                owner: entry.device_id.clone(),
                                path: path.clone(),
                                name: name.clone(),
                                mime_type: mime_type.clone(),
                            },
                        });
                    }
                    MessagePart::Visual {
                        id: part_id,
                        path,
                        title,
                    } => {
                        rows.push(Row {
                            id: format!("{}#{}", entry.id, part_id).into(),
                            version: fnv1a(
                                format!("{}\0{path}\0{title}", entry.device_id).as_bytes(),
                            ),
                            turn_start: false,
                            entry_id: entry_id.clone(),
                            timestamp: None,
                            copy_text: None,
                            compact_fold: None,
                            kind: RowKind::Visual {
                                owner: entry.device_id.clone(),
                                path: path.clone(),
                                title: title.clone(),
                            },
                        });
                    }
                    MessagePart::UiBlock { id: part_id, spec } => {
                        rows.push(Row {
                            id: format!("{}#{}", entry.id, part_id).into(),
                            version: fnv1a(spec.as_bytes()),
                            turn_start: false,
                            entry_id: entry_id.clone(),
                            timestamp: None,
                            copy_text: None,
                            compact_fold: None,
                            kind: RowKind::UiBlock {
                                spec: Arc::from(spec.as_str()),
                            },
                        });
                    }
                    MessagePart::McpApp { .. } => rows.extend(mcp_apps::row(entry, part)),
                    MessagePart::Input {
                        id: part_id,
                        request_id,
                        questions,
                        resolved,
                        answers,
                    } => {
                        // Tool approvals have their own permission surface in the composer.
                        if questions.iter().any(|question| {
                            question.approval_prompt.is_some() || question.approval.is_some()
                        }) {
                            continue;
                        }
                        // Model-generated header onto the one-line chip.
                        let header: SharedString = single_line(
                            &questions
                                .first()
                                .map(|q| q.header.clone())
                                .unwrap_or_else(|| "Question".to_string()),
                        )
                        .into();
                        let answered = if *resolved {
                            answered_questions(questions, answers)
                        } else {
                            Vec::new()
                        };
                        let mut version_bytes = header.as_bytes().to_vec();
                        for item in &answered {
                            for field in [&item.question, &item.answer] {
                                version_bytes.push(0);
                                version_bytes.extend_from_slice(field.as_bytes());
                            }
                            for file in &item.files {
                                version_bytes.push(1);
                                version_bytes.extend_from_slice(file.path.as_bytes());
                            }
                        }
                        rows.push(Row {
                            id: format!("{}#{}", entry.id, part_id).into(),
                            version: fnv1a(&version_bytes) << 1 | *resolved as u64,
                            turn_start: false,
                            kind: RowKind::InputChip {
                                header,
                                request_id: request_id.clone().into(),
                                resolved: *resolved,
                                reserved: false,
                                answered: Arc::from(answered),
                            },
                            entry_id: entry_id.clone(),
                            timestamp: None,
                            copy_text: None,
                            compact_fold: None,
                        });
                    }
                    MessagePart::Error {
                        id: part_id,
                        message,
                    } => {
                        rows.push(Row {
                            id: format!("{}#{}", entry.id, part_id).into(),
                            version: message.len() as u64,
                            turn_start: false,
                            kind: RowKind::ErrorChip {
                                // Harness-generated; the chip is one line.
                                message: single_line(
                                    crate::composer::tray::provider_error_message(entry, message),
                                )
                                .into(),
                            },
                            entry_id: entry_id.clone(),
                            timestamp: None,
                            copy_text: None,
                            compact_fold: None,
                        });
                    }
                    MessagePart::Fork {
                        id: part_id,
                        source_chat_id,
                        source_title,
                    } => {
                        rows.push(Row {
                            id: format!("{}#{}", entry.id, part_id).into(),
                            version: fnv1a(source_title.as_bytes()),
                            turn_start: false,
                            kind: RowKind::ForkMarker {
                                source_chat_id: source_chat_id.clone().into(),
                                source_title: single_line(source_title).into(),
                            },
                            entry_id: entry_id.clone(),
                            timestamp: None,
                            copy_text: None,
                            compact_fold: None,
                        });
                    }
                    MessagePart::Moved {
                        id: part_id,
                        destination,
                        back,
                    } => {
                        let label = moved_label(destination, *back);
                        rows.push(Row {
                            id: format!("{}#{}", entry.id, part_id).into(),
                            version: fnv1a(label.as_bytes()),
                            turn_start: false,
                            kind: RowKind::Moved {
                                label: label.into(),
                            },
                            entry_id: entry_id.clone(),
                            timestamp: None,
                            copy_text: None,
                            compact_fold: None,
                        });
                    }
                    // Tools and thoughts are grouped by the outer arms;
                    // nothing reaches here.
                    MessagePart::Tool { .. }
                    | MessagePart::Reasoning { .. }
                    | MessagePart::MessageSource { .. }
                    | MessagePart::AgentContext { .. } => {}
                }
            }
        }
    }
    if compact {
        // Collapsed: one work header. Expanded: the same rows compact-off
        // would emit for the work parts, tagged so the fold can hide them.
        // With nothing else to fold, a compaction keeps its own row.
        if !pending_group.is_empty() {
            let folded =
                |row: &Row| matches!(row.kind, RowKind::Compaction(Compaction::Done { .. }));
            let compactions = rows.iter().filter(|row| folded(row)).count();
            let pos = compact_group_pos.unwrap_or(rows.len());
            let pos = pos - rows[..pos].iter().filter(|row| folded(row)).count();
            rows.retain(|row| !folded(row));
            let tools = std::mem::take(&mut pending_group);
            let work_id: SharedString = format!("{}#work", entry.id).into();
            let work_parts: Vec<MessagePart> = entry
                .parts
                .iter()
                .enumerate()
                .filter(|(ix, part)| is_compact_work_part(*ix, part, reply_start))
                .map(|(_, part)| part.clone())
                .collect();
            let mut inner = if work_parts.is_empty() {
                Vec::new()
            } else {
                let work_entry = SessionMessageEntry {
                    parts: work_parts,
                    duration_ms: None,
                    continuation_of: None,
                    ..entry.clone()
                };
                rows_for_entry(&work_entry, pending, false, parse)
            };
            // The card belongs to the turn, not to its folded work.
            inner.retain(|row| !matches!(row.kind, RowKind::PullRequestCard { .. }));
            for row in &mut inner {
                row.turn_start = false;
                row.timestamp = None;
                row.copy_text = None;
                row.compact_fold = Some(work_id.clone());
            }
            let header = Row {
                id: work_id,
                version: tool_fingerprint(&tools, streaming).wrapping_add(compactions as u64),
                turn_start: false,
                kind: RowKind::ToolGroup {
                    summary: if streaming {
                        tool_group_summary(&tools, streaming)
                    } else {
                        turn_summary(&tools)
                    },
                    tools: Arc::new(tools),
                    live: false,
                    compact_shell: true,
                    compactions,
                },
                entry_id: entry.id.clone().into(),
                timestamp: None,
                copy_text: None,
                compact_fold: None,
            };
            for (i, row) in inner.into_iter().enumerate() {
                rows.insert(pos + i, row);
            }
            rows.insert(pos, header);
        }
    } else {
        flush_group(
            &mut rows,
            &mut pending_group,
            &mut group_ix,
            group_last_part_ix,
        );
    }

    // A turn that opened a pull request shows its card after the work that
    // opened it, before the reply.
    if let Some(opened) = crate::pull_request_card::opened_pull_request(
        entry.parts.iter().filter_map(|part| match part {
            MessagePart::Tool {
                call,
                output,
                resolved,
                is_error,
                ..
            } => Some((call, output.as_deref(), *resolved, *is_error)),
            _ => None,
        }),
        streaming,
    ) {
        let pos = rows
            .iter()
            .rposition(|row| {
                row.compact_fold.is_some() || matches!(row.kind, RowKind::ToolGroup { .. })
            })
            .map_or(rows.len(), |ix| ix + 1);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&opened, &mut hasher);
        rows.insert(
            pos,
            Row {
                id: format!("{}#pr", entry.id).into(),
                version: std::hash::Hasher::finish(&hasher),
                turn_start: false,
                kind: RowKind::PullRequestCard { opened },
                entry_id: entry_id.clone(),
                timestamp: None,
                copy_text: None,
                compact_fold: None,
            },
        );
    }

    if let Some(first) = rows.first_mut() {
        first.turn_start = true;
    }
    // Timestamp strip under the entry's LAST row once the turn has settled
    // (chat-view.tsx: "No timestamp hover mid-stream"). The version bit keeps
    // the diff key honest for last-row kinds whose own version wouldn't
    // change when streaming flips off (chips).
    if !streaming
        && let Some(last) = rows.last_mut()
        && !matches!(
            last.kind,
            RowKind::ForkMarker { .. } | RowKind::Moved { .. }
        )
    {
        last.timestamp = Some(entry.created_at);
        last.copy_text = assistant_copy_text(entry, reply_start.unwrap_or(0));
        last.version ^= 1 << 62;
    }
    rows
}

/// UI blocks keep the reference look (tonal surfaces, lime primary, dithered
/// charts) while their text, rules and fonts follow the chat around them.
fn ui_block_palette(theme: &Theme) -> zuse_viewport::ui_block::UiBlockPalette {
    zuse_viewport::ui_block::UiBlockPalette {
        foreground: theme.text,
        muted_foreground: theme.text_muted,
        border: theme.border,
        font_sans: theme.font_sans.clone(),
        font_mono: theme.font_mono.clone(),
        ..zuse_viewport::ui_block::UiBlockPalette::reference(theme.appearance.is_dark())
    }
}

/// Zuse's own `show_ui` tool, however the harness names the call.
fn is_show_ui_call(call: &ToolCall) -> bool {
    matches!(call, ToolCall::Mcp { server, tool, .. } if server == "zuse" && tool == "show_ui")
}

/// Whether `entry`'s work folds under one header. A settled assistant turn
/// always folds, leaving only its reply; compact mode also folds live turns.
pub(crate) fn folds_turn(entry: &SessionMessageEntry, compact_mode: bool) -> bool {
    compact_mode
        || (entry.role == MessageRole::Assistant && entry.status != Some(MessageStatus::Streaming))
}

fn is_compact_work_part(ix: usize, part: &MessagePart, reply_start: Option<usize>) -> bool {
    match part {
        // Workflow runs, and a compaction that is running or failed, keep
        // their own row outside the work fold.
        MessagePart::Tool {
            call,
            resolved,
            is_error,
            ..
        } => {
            !call.is_workflow_run()
                && !image_generation::is_generation_call(call)
                && (!zuse_model::is_compaction(call) || (*resolved && !is_error))
        }
        MessagePart::Reasoning { text, .. } => !text.trim().is_empty(),
        MessagePart::Text { text, .. } => {
            !text.trim().is_empty() && reply_start.is_none_or(|start| ix < start)
        }
        _ => false,
    }
}

/// `ZUSE_FRAME_STATS=1` logs live-row render-cost percentiles (p50/p95 µs
/// over rolling windows of [`FRAME_STATS_WINDOW`] samples) at `warn` level —
/// the smoothness measurement knob. Off by default; zero cost when off.
fn frame_stats_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED
        .get_or_init(|| std::env::var("ZUSE_FRAME_STATS").is_ok_and(|v| !v.is_empty() && v != "0"))
}

const FRAME_STATS_WINDOW: usize = 240;

/// Opt-in cadence counters complement per-row timings: inexpensive rows can
/// still exhaust a battery when an unrelated animation rebuilds them at 120Hz.
pub(crate) fn record_view_frame(view: &'static str) -> bool {
    if !frame_stats_enabled() {
        return false;
    }
    thread_local! {
        static COUNTERS: RefCell<HashMap<&'static str, (Instant, u64)>> = RefCell::default();
    }
    COUNTERS.with(|counters| {
        let mut counters = counters.borrow_mut();
        let (start, frames) = counters.entry(view).or_insert_with(|| (Instant::now(), 0));
        *frames += 1;
        let elapsed = start.elapsed().as_secs_f64();
        if elapsed >= 1.0 {
            tracing::warn!(
                view,
                frames_per_second = *frames as f64 / elapsed,
                "view render cadence"
            );
            *start = Instant::now();
            *frames = 0;
            return true;
        }
        false
    })
}

/// `ZUSE_NO_RENDER_CACHE=1` bypasses the cross-frame flatten cache — the
/// A/B knob for the frame-cost measurement above.
fn render_cache_disabled() -> bool {
    static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DISABLED.get_or_init(|| {
        std::env::var("ZUSE_NO_RENDER_CACHE").is_ok_and(|v| !v.is_empty() && v != "0")
    })
}

fn record_live_frame_us(us: u64) {
    thread_local! {
        static SAMPLES: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    }
    SAMPLES.with(|s| {
        let mut s = s.borrow_mut();
        s.push(us);
        if s.len() >= FRAME_STATS_WINDOW {
            s.sort_unstable();
            let p50 = s[s.len() / 2];
            let p95 = s[s.len() * 95 / 100];
            let max = *s.last().unwrap();
            tracing::warn!(
                n = s.len(),
                p50_us = p50,
                p95_us = p95,
                max_us = max,
                "live-row render cost"
            );
            s.clear();
        }
    });
}

/// How [`parse_for_row`] produced its tree — carries the incremental parser's
/// work counters so callers (and tests) can see that per-append parse work is
/// bounded by the reparsed tail, never the whole accumulated reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseOutcome {
    /// Streaming row: the live [`IncrementalParser`] advanced by one commit.
    Incremental {
        /// Bytes fed through `parse_full` for this commit (the reparse tail).
        parsed_bytes: usize,
        /// Leading top-level blocks left untouched (render caches stay valid).
        stable_prefix_blocks: usize,
    },
    /// Completed row served from the settled tree cache (no parse at all).
    Cached,
    /// Live→complete handoff: the live parser's exact tree was adopted.
    Handoff,
    /// Completed row parsed from scratch.
    Full,
}

/// The transcript's markdown parse wiring, extracted for testability: one call
/// per text part per sync. Streaming parts keep one [`IncrementalParser`] per
/// row key and advance it with the full accumulated text (`set_text` takes the
/// O(tail) append path for the prefix-extensions the doc watch delivers);
/// completed parts hit the settled cache, adopt the live parser's tree on the
/// live→complete flip (flicker-free handoff), or do one full parse.
pub fn parse_for_row(
    streaming: bool,
    key: &str,
    text: &str,
    live_parsers: &mut HashMap<String, IncrementalParser>,
    tree_cache: &mut HashMap<String, (usize, Arc<BlockTree>)>,
) -> (Arc<BlockTree>, ParseOutcome) {
    if streaming {
        let parser = live_parsers.entry(key.to_string()).or_default();
        parser.set_text(text);
        (
            // Display tree: hanging inline markers mended so closers arriving
            // later never reflow painted text (markdown/mend.rs). Completed
            // rows below use the canonical tree — the honest settle.
            Arc::new(parser.display_tree()),
            ParseOutcome::Incremental {
                parsed_bytes: parser.last_parse_bytes(),
                stable_prefix_blocks: parser.stable_prefix_blocks(),
            },
        )
    } else {
        if let Some((len, tree)) = tree_cache.get(key)
            && *len == text.len()
        {
            return (tree.clone(), ParseOutcome::Cached);
        }
        // On the live→complete flip reuse the live parser's tree when
        // the sources match — the split rows then share the exact tree
        // the unsplit row painted, guaranteeing a flicker-free handoff.
        let (tree, outcome) = match live_parsers.remove(key) {
            Some(parser) if parser.source() == text => {
                (Arc::new(parser.tree().clone()), ParseOutcome::Handoff)
            }
            _ => (Arc::new(parse_full(text)), ParseOutcome::Full),
        };
        tree_cache.insert(key.to_string(), (text.len(), tree.clone()));
        (tree, outcome)
    }
}

/// Markdown row ids are `{entry}#{part}.{blockIx}` — the part prefix is
/// everything before the block index.
/// Corner radius of the bubbles in an Intern's chat; the answered question
/// card shares it.
pub(crate) const INTERN_BUBBLE_RADIUS: f32 = 18.0;

fn part_prefix(id: &str) -> &str {
    id.rsplit_once('.').map(|(p, _)| p).unwrap_or(id)
}

pub(crate) fn intern_message_excerpt(text: &str) -> String {
    use pulldown_cmark::{Event, Parser, TagEnd};
    // The sidebar preview and reply badge share the same rendered words.
    let mut preview = String::new();
    for event in Parser::new(text) {
        match event {
            Event::Text(value) | Event::Code(value) => preview.push_str(&value),
            Event::SoftBreak
            | Event::HardBreak
            | Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::Heading(_)) => {
                preview.push(' ')
            }
            _ => {}
        }
        if preview.len() >= 256 {
            break;
        }
    }
    preview.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn intern_reply_context(text: &str) -> crate::context_items::ContextItem {
    let excerpt = intern_message_excerpt(text);
    let mut label = excerpt.chars().take(42).collect::<String>();
    if label.len() < excerpt.len() {
        label.push('…');
    }
    if label.is_empty() {
        label.push_str("Message");
    }
    crate::context_items::ContextItem::new("intern-reply", format!("Reply to “{label}”"), text)
}

/// Vertical gap opening `row` given its predecessor: turn gap at turn starts;
/// the markdown block gap between sibling block rows split from the same text
/// part — matching the live row's internal spacing exactly, so the
/// live→split handoff cannot shift a pixel. Tool groups get one larger global
/// step on either boundary so their dense chip stack has room to breathe.
pub fn top_gap_for(prev: Option<&Row>, row: &Row) -> f32 {
    if row.is_intern_update() || prev.is_some_and(Row::is_intern_update) {
        return Theme::SPACE_SM;
    }
    if row.turn_start {
        return Theme::SPACE_LG;
    }
    let is_md = |k: &RowKind| matches!(k, RowKind::Markdown { .. } | RowKind::LiveMarkdown { .. });
    let same_part_markdown = prev.is_some_and(|p| {
        is_md(&p.kind) && is_md(&row.kind) && part_prefix(&p.id) == part_prefix(&row.id)
    });
    let fold_header = |k: &RowKind| {
        matches!(
            k,
            RowKind::ToolGroup {
                compact_shell: true,
                ..
            }
        )
    };
    if same_part_markdown {
        render::MD_BLOCK_GAP
    } else if prev.is_some_and(|p| fold_header(&p.kind)) && row.compact_fold.is_none() {
        // The fold header reads as the reply's caption.
        Theme::SPACE_XS
    } else if matches!(
        row.kind,
        RowKind::UiBlock { .. } | RowKind::Visual { .. } | RowKind::McpApp(_)
    ) {
        Theme::SPACE_MD
    } else if matches!(row.kind, RowKind::ToolGroup { .. })
        || prev.is_some_and(|row| matches!(row.kind, RowKind::ToolGroup { .. }))
    {
        // A tool group's summary row already pads its label, so it sits
        // close to the prose around it, reading as part of the same reply.
        Theme::SPACE_XS
    } else {
        Theme::SPACE_SM
    }
}

/// Minimal splice for a row-set change: `Some((old_range, new_count))`, or
/// `None` when the sets are identical by (id, version).
pub fn diff_rows(old: &[Row], new: &[Row]) -> Option<(Range<usize>, usize)> {
    let eq = |a: &Row, b: &Row| a.id == b.id && a.version == b.version;
    let mut prefix = 0usize;
    let max_prefix = old.len().min(new.len());
    while prefix < max_prefix && eq(&old[prefix], &new[prefix]) {
        prefix += 1;
    }
    if prefix == old.len() && prefix == new.len() {
        return None;
    }
    let mut suffix = 0usize;
    let max_suffix = (old.len() - prefix).min(new.len() - prefix);
    while suffix < max_suffix && eq(&old[old.len() - 1 - suffix], &new[new.len() - 1 - suffix]) {
        suffix += 1;
    }
    Some((prefix..old.len() - suffix, new.len() - suffix - prefix))
}

/// The parts of a replaced range that really came or went, as `(old range,
/// new count)` in ascending order. Rows on both sides by id, in the same
/// order, are left out: they changed content, not identity. So are rows
/// swapped one for one, such as a sent message for the server's copy of it:
/// the new row keeps the old one's place.
fn structural_splices(
    start: usize,
    old: &[SharedString],
    new: &[Row],
) -> Vec<(Range<usize>, usize)> {
    let places: HashMap<&SharedString, usize> =
        old.iter().enumerate().map(|(ix, id)| (id, ix)).collect();
    let mut splices = Vec::new();
    let (mut old_ix, mut new_ix) = (0, 0);
    let kept = new
        .iter()
        .enumerate()
        .filter_map(|(ix, row)| places.get(&row.id).map(|&place| (place, ix)));
    for (old_at, new_at) in kept.chain([(old.len(), new.len())]) {
        // A row that moved up past one already kept counts as new.
        if old_at < old_ix {
            continue;
        }
        if old_at - old_ix != new_at - new_ix {
            splices.push((start + old_ix..start + old_at, new_at - new_ix));
        }
        (old_ix, new_ix) = (old_at + 1, new_at + 1);
    }
    splices
}

// ---------------------------------------------------------------------------
// Tool summaries / chips (pure)
// ---------------------------------------------------------------------------

/// What a call is doing, read off the typed [`ToolCall`] alone — never its
/// input payload, output or diff — so picking a header label stays cheap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolActivity {
    Command,
    Read,
    Search,
    Edit,
    Write,
    WebSearch,
    Fetch,
    Other,
}

impl ToolActivity {
    fn of(call: &ToolCall) -> Self {
        match call {
            ToolCall::Exec { .. } => Self::Command,
            call if computer_command(call).is_some() => Self::Command,
            ToolCall::ReadFile { .. } => Self::Read,
            ToolCall::Search { .. } | ToolCall::Glob { .. } => Self::Search,
            ToolCall::EditFile { .. } | ToolCall::ApplyPatch { .. } => Self::Edit,
            ToolCall::WriteFile { .. } => Self::Write,
            ToolCall::WebSearch { .. } => Self::WebSearch,
            ToolCall::WebFetch { .. } => Self::Fetch,
            ToolCall::Todo { .. } | ToolCall::Mcp { .. } | ToolCall::Unknown { .. } => Self::Other,
        }
    }

    /// The settled phrase for `count` calls of this kind ("ran 5 commands").
    fn summary(self, count: usize, l10n: &zuse_i18n::Localizer) -> String {
        let summary = match self {
            Self::Command => msg::chat::tool_activity_summary_commands,
            Self::Read => msg::chat::tool_activity_summary_reads,
            Self::Search => msg::chat::tool_activity_summary_searches,
            Self::Edit => msg::chat::tool_activity_summary_edits,
            Self::Write => msg::chat::tool_activity_summary_writes,
            Self::WebSearch => msg::chat::tool_activity_summary_web_searches,
            Self::Fetch => msg::chat::tool_activity_summary_fetches,
            Self::Other => msg::chat::tool_activity_summary_tools,
        };
        summary(l10n, count)
    }
}

/// The name a call goes by when no activity verb fits ("Using Todo…").
fn tool_display_name(call: &ToolCall) -> String {
    if let Some((command, _)) = computer_command(call) {
        return single_line(&command);
    }
    match call {
        _ if call.is_subagent_spawn() || is_child_chat_spawn_call(call) => "Agent".into(),
        ToolCall::Mcp { tool, .. } => match plugin_tool(call) {
            Some(call) => call.label(),
            None => tool.clone(),
        },
        ToolCall::Unknown { name, .. } => name.clone(),
        _ => tool_chip_content(call).0.into(),
    }
}

/// A ToolGroup header, decided off the UI thread in [`rows_for_entry`] and
/// worded at paint by [`ToolGroupSummary::text`], so a language switch
/// rewords cached rows without rebuilding them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ToolGroupSummary {
    Empty,
    /// Compact mode's folded narration, with no calls beside it.
    Notes(usize),
    /// Only thoughts.
    Thinking,
    /// A group of subagents: how its agents stand ("1 of 3 running",
    /// "2 done · 1 failed"); the header's avatar stack shows how many.
    Agents {
        running: usize,
        total: usize,
        done: usize,
        failed: usize,
    },
    /// A live group's newest unresolved call ("Running command…").
    Running {
        activity: ToolActivity,
        tool: String,
    },
    /// Calls counted per activity in order of first appearance ("Ran 5
    /// commands, read 3 files, made 2 edits"). Edits count per call, not
    /// per file.
    Activity {
        counts: Vec<(ToolActivity, usize)>,
        failed: usize,
    },
    /// A settled turn's folded work: "12 tool calls · 3 messages".
    /// Messages are the narration notes and thoughts the fold hides.
    Turn {
        calls: usize,
        messages: usize,
        failed: usize,
    },
}

impl ToolGroupSummary {
    /// A call is still running: the header shimmers its label.
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }

    pub fn text(&self, l10n: &zuse_i18n::Localizer) -> String {
        let status_separator = || msg::chat::tool_group_status_separator(l10n);
        match self {
            Self::Empty => String::new(),
            Self::Notes(count) => msg::chat::tool_group_notes(l10n, *count),
            Self::Thinking => msg::chat::tool_group_thinking(l10n),
            Self::Agents { running, total, .. } if *running > 0 => {
                msg::chat::tool_group_agents_running(l10n, *running, *total)
            }
            Self::Agents { done, failed, .. } => [
                (*done > 0).then(|| msg::chat::tool_group_agents_done(l10n, *done)),
                (*failed > 0).then(|| msg::chat::tool_group_failed(l10n, *failed)),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(&status_separator()),
            Self::Running { activity, tool } => match activity {
                ToolActivity::Command => msg::chat::tool_activity_running_command(l10n),
                ToolActivity::Read => msg::chat::tool_activity_reading(l10n),
                ToolActivity::Search => msg::chat::tool_activity_searching_files(l10n),
                ToolActivity::Edit => msg::chat::tool_activity_editing(l10n),
                ToolActivity::Write => msg::chat::tool_activity_writing(l10n),
                ToolActivity::WebSearch => msg::chat::tool_activity_searching_web(l10n),
                ToolActivity::Fetch => msg::chat::tool_activity_fetching(l10n),
                ToolActivity::Other => msg::chat::tool_activity_using(l10n, tool.as_str()),
            },
            Self::Activity { counts, failed } => {
                let mut summary = capitalize_first(
                    &counts
                        .iter()
                        .map(|(activity, count)| activity.summary(*count, l10n))
                        .collect::<Vec<_>>()
                        .join(&msg::chat::tool_activity_summary_separator(l10n)),
                );
                if *failed > 0 {
                    summary.push_str(&status_separator());
                    summary.push_str(&msg::chat::tool_group_failed(l10n, *failed));
                }
                summary
            }
            Self::Turn {
                calls,
                messages,
                failed,
            } => [
                (*calls > 0).then(|| msg::chat::tool_group_tool_calls(l10n, *calls)),
                (*messages > 0).then(|| msg::chat::tool_group_messages(l10n, *messages)),
                (*failed > 0).then(|| msg::chat::tool_group_failed(l10n, *failed)),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(&status_separator()),
        }
    }
}

/// A settled turn's fold header: every call and every hidden message counted.
pub fn turn_summary(tools: &[ToolItem]) -> ToolGroupSummary {
    let count = |kind: ToolItemKind| tools.iter().filter(|t| t.kind == kind).count();
    ToolGroupSummary::Turn {
        calls: count(ToolItemKind::Call),
        messages: count(ToolItemKind::Note) + count(ToolItemKind::Thought),
        failed: tools
            .iter()
            .filter(|t| t.kind == ToolItemKind::Call && t.is_error)
            .count(),
    }
}

/// Uppercase a phrase's first character, for locales that have case; the
/// summary phrases are lowercase so they read as one clause when joined.
fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The ToolGroup header — "Ran 5 commands, read 3 files", or while a `live`
/// group's call is unresolved, that call's running label.
///
/// Thoughts and notes ride inside the group uncounted. A group with no calls
/// names what it holds instead ("Thinking", "Wrote a note").
pub fn tool_group_summary(tools: &[ToolItem], live: bool) -> ToolGroupSummary {
    #[cfg(test)]
    FORBID_ROW_PREPARATION
        .with(|forbidden| assert!(!forbidden.get(), "tool summary formatting ran on UI thread"));
    let calls = || tools.iter().filter(|t| t.kind == ToolItemKind::Call);
    let total = calls().count();
    if total > 1 && calls().all(is_agent_tool) {
        let count = |status| calls().filter(|t| agent_status(t) == status).count();
        return ToolGroupSummary::Agents {
            running: count(SubagentStatus::Running),
            total,
            done: count(SubagentStatus::Done),
            failed: count(SubagentStatus::Failed),
        };
    }
    if live {
        if let Some(pending) = calls().rfind(|t| !t.resolved) {
            let activity = ToolActivity::of(&pending.call);
            return ToolGroupSummary::Running {
                activity,
                tool: if activity == ToolActivity::Other {
                    tool_display_name(&pending.call)
                } else {
                    String::new()
                },
            };
        }
    }
    if total == 0 {
        let notes = tools
            .iter()
            .filter(|t| t.kind == ToolItemKind::Note)
            .count();
        return if tools.iter().any(|t| t.kind == ToolItemKind::Thought) {
            ToolGroupSummary::Thinking
        } else if notes > 0 {
            ToolGroupSummary::Notes(notes)
        } else {
            ToolGroupSummary::Empty
        };
    }
    let mut counts: Vec<(ToolActivity, usize)> = Vec::new();
    for call in calls() {
        let activity = ToolActivity::of(&call.call);
        match counts.iter_mut().find(|(seen, _)| *seen == activity) {
            Some((_, count)) => *count += 1,
            None => counts.push((activity, 1)),
        }
    }
    ToolGroupSummary::Activity {
        counts,
        failed: calls().filter(|t| t.is_error).count(),
    }
}

fn intern_outcome(tools: &[ToolItem]) -> Option<(String, Option<SharedString>)> {
    let mut issues = 0;
    let mut threads = 0;
    let mut thread = None;
    let mut issue_title = None;
    for tool in tools {
        if !tool.resolved || tool.is_error || !zuse_protocol::view::is_intern_call(&tool.call) {
            continue;
        }
        let (ToolCall::Mcp {
            input: Some(input), ..
        }
        | ToolCall::Unknown {
            input: Some(input), ..
        }) = &tool.call
        else {
            continue;
        };
        let action = &input["action"];
        let decoded = action
            .as_str()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
        let action = decoded.as_ref().unwrap_or(action);
        match action["type"].as_str() {
            Some("createIssue") => {
                issues += 1;
                issue_title = action["details"]["title"].as_str().map(single_line);
            }
            Some("delegate") => {
                threads += 1;
                thread = action["worker"]["chatId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(|id| SharedString::from(id.to_owned()));
            }
            _ => {}
        }
    }
    let mut labels = Vec::new();
    if issues > 0 {
        labels.push(match issue_title.filter(|t| !t.is_empty()) {
            Some(title) if issues == 1 => format!("Created issue · {title}"),
            _ if issues == 1 => "Created an issue".to_string(),
            _ => format!("Created {issues} issues"),
        });
    }
    if threads > 0 {
        labels.push(if threads == 1 {
            "Delegated to a thread".to_string()
        } else {
            format!("Delegated to {threads} threads")
        });
    }
    (!labels.is_empty()).then(|| (labels.join(" · "), thread.filter(|_| threads == 1)))
}

/// The visible row can still be the owner's message while the coordinator
/// is working. Use only the current turn and fixed labels, never tool output.
fn intern_progress(entry: &SessionMessageEntry) -> Option<(InternActivity, &'static str)> {
    if entry.role != MessageRole::Assistant || entry.status != Some(MessageStatus::Streaming) {
        return None;
    }
    let part = entry.parts.iter().rev().find(|part| match part {
        MessagePart::Tool { .. } => true,
        MessagePart::Text { text, .. } => !text.trim().is_empty(),
        _ => false,
    })?;
    let MessagePart::Tool {
        call,
        resolved,
        is_error,
        ..
    } = part
    else {
        return None;
    };
    if *is_error {
        return Some((InternActivity::Thinking, "Checking what went wrong"));
    }
    use InternActivity as A;
    if let ToolCall::Mcp {
        server,
        tool,
        input,
    } = call
        && server == "zuse"
    {
        return Some(match tool.as_str() {
            "intern_files" => (A::Read, "Reviewing project notes"),
            "intern_issue" => (A::Read, "Checking existing issues"),
            "intern_events" => (A::Read, "Reviewing updates"),
            "get_chat" | "list_chats" => (A::Read, "Checking threads"),
            "intern_command" => match input.as_ref().and_then(|v| v["action"]["type"].as_str()) {
                Some("delegate") if !resolved => (A::Delegate, "Starting a thread"),
                Some("messageWorker") if !resolved => (A::Delegate, "Sending work to a thread"),
                Some("delegate" | "messageWorker") => (A::Delegate, "Work sent to a thread"),
                Some("writeFile") if !resolved => (A::Write, "Updating project notes"),
                Some("writeFile") => (A::Write, "Project notes updated"),
                Some("createIssue" | "editIssue" | "commentIssue" | "linkIssueThread")
                    if !resolved =>
                {
                    (A::Edit, "Updating the issue")
                }
                _ => return None,
            },
            _ => return None,
        });
    }
    match ToolActivity::of(call) {
        ToolActivity::Read => Some((A::Read, "Reviewing files")),
        ToolActivity::Search => Some((A::Search, "Checking the project")),
        ToolActivity::WebSearch | ToolActivity::Fetch => Some((A::WebSearch, "Checking sources")),
        _ => None,
    }
}

fn intern_activity(tool: &ToolItem) -> InternActivity {
    if tool.kind == ToolItemKind::Thought {
        return InternActivity::Thinking;
    }
    if tool.kind == ToolItemKind::Note {
        return InternActivity::Stream;
    }
    if is_agent_tool(tool) || zuse_protocol::view::is_intern_call(&tool.call) {
        return InternActivity::Delegate;
    }
    match ToolActivity::of(&tool.call) {
        ToolActivity::Command => {
            if let ToolCall::Exec { command } = &tool.call
                && command.split_whitespace().any(|word| {
                    matches!(
                        word,
                        "test" | "build" | "check" | "lint" | "pytest" | "make"
                    )
                })
            {
                return InternActivity::Build;
            }
            InternActivity::Command
        }
        ToolActivity::Read => InternActivity::Read,
        ToolActivity::Search => InternActivity::Search,
        ToolActivity::WebSearch => InternActivity::WebSearch,
        ToolActivity::Edit => InternActivity::Edit,
        ToolActivity::Write => InternActivity::Write,
        ToolActivity::Fetch => InternActivity::Fetch,
        ToolActivity::Other => InternActivity::Other,
    }
}

fn tool_group_title(
    key: impl Into<SharedString>,
    text: SharedString,
    shimmer_started: Option<Instant>,
    theme: &Theme,
) -> AnyElement {
    shimmer_title(
        key,
        text,
        shimmer_started,
        theme.text_muted,
        theme.text_strong,
    )
}

fn shimmer_strip_spans(text_width: f32, shimmer_phase: f32) -> Vec<(f32, f32, f32)> {
    if text_width <= 0.0 {
        return Vec::new();
    }
    let strip_count = (text_width / TOOL_GROUP_SHIMMER_STRIP_WIDTH).ceil() as usize;
    let mut spans: Vec<(f32, f32, f32)> = Vec::with_capacity(strip_count);
    for ix in 0..strip_count {
        let left = ix as f32 * TOOL_GROUP_SHIMMER_STRIP_WIDTH;
        let right = ((ix + 1) as f32 * TOOL_GROUP_SHIMMER_STRIP_WIDTH).min(text_width);
        let x = (left + right) * 0.5 / text_width.max(1.0);
        let amount = tool_title_shimmer_amount(x, shimmer_phase);
        if amount <= 0.001 {
            continue;
        }
        let q =
            (amount * TOOL_GROUP_SHIMMER_QUANT_LEVELS).round() / TOOL_GROUP_SHIMMER_QUANT_LEVELS;
        if q <= 0.0 {
            continue;
        }
        if let Some(last) = spans.last_mut()
            && (last.1 - left).abs() < f32::EPSILON
            && (last.2 - q).abs() < f32::EPSILON
        {
            last.1 = right;
        } else {
            spans.push((left, right, q));
        }
    }
    spans
}

#[derive(IntoElement)]
struct ShimmerOverlay {
    key: SharedString,
    text: SharedString,
    base: gpui::Hsla,
    peak: gpui::Hsla,
    started_at: Instant,
}

impl RenderOnce for ShimmerOverlay {
    fn render(self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        if cx.reduce_motion() {
            return gpui::Empty.into_any_element();
        }
        let view = window.with_global_id(self.key.into(), |id, window| {
            window.with_element_state(id, |previous: Option<Entity<ShimmerOverlayView>>, _| {
                let text = self.text.clone();
                let base = self.base;
                let peak = self.peak;
                let started_at = self.started_at;
                let view = previous.unwrap_or_else(|| {
                    cx.new(|_| ShimmerOverlayView {
                        text: text.clone(),
                        base,
                        peak,
                        started_at,
                    })
                });
                view.update(cx, |view, cx| {
                    if view.text != text
                        || view.base != base
                        || view.peak != peak
                        || view.started_at != started_at
                    {
                        view.text = text;
                        view.base = base;
                        view.peak = peak;
                        view.started_at = started_at;
                        cx.notify();
                    }
                });
                (view.clone(), view)
            })
        });
        view.cached(gpui::StyleRefinement::default().size_full())
            .into_any_element()
    }
}

struct ShimmerOverlayView {
    text: SharedString,
    base: gpui::Hsla,
    peak: gpui::Hsla,
    started_at: Instant,
}

impl Render for ShimmerOverlayView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if cx.reduce_motion() {
            return gpui::Empty.into_any_element();
        }
        motion::pulse_lease_slow(cx.entity_id(), cx);
        let shimmer_phase = tool_title_shimmer_phase(self.started_at, Instant::now());
        let overlay_text = self.text.clone();
        let hidden = privacy::hidden_in(&self.text, cx);
        let (base, peak) = (self.base, self.peak);
        canvas(
            move |bounds, window, _| {
                // The sweep is a recoloured copy of the title painted exactly
                // over it, so it shapes with the style the title inherits
                // (font, size, snapped line height), as gpui's text element
                // does: any other metrics draw a second, offset copy.
                let style = window.text_style();
                let overlay_font = style.font();
                let font_size = style.font_size.to_pixels(window.rem_size());
                let line_height = window.pixel_snap(
                    style
                        .line_height
                        .to_pixels(font_size.into(), window.rem_size()),
                );
                let runs = |color| {
                    let run = TextRun {
                        len: overlay_text.len(),
                        font: overlay_font.clone(),
                        color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    privacy::clear(vec![run], &hidden)
                };
                let probe = window.text_system().shape_line(
                    overlay_text.clone(),
                    font_size,
                    &runs(peak),
                    None,
                );
                let text_width = f32::from(probe.width()).min(f32::from(bounds.size.width));
                let spans = shimmer_strip_spans(text_width, shimmer_phase);
                let mut strips = Vec::with_capacity(spans.len());
                for (left, right, amount) in spans {
                    let line = window.text_system().shape_line(
                        overlay_text.clone(),
                        font_size,
                        &runs(motion::mix(base, peak, amount)),
                        None,
                    );
                    strips.push((left, right, line));
                }
                (strips, line_height)
            },
            move |bounds, (strips, line_height), window, cx| {
                for (left, right, line) in strips {
                    let mask = ContentMask {
                        bounds: Bounds {
                            origin: point(bounds.origin.x + px(left), bounds.origin.y),
                            size: size(px(right - left), bounds.size.height),
                        },
                    };
                    window.with_content_mask(Some(mask), |window| {
                        let _ = line.paint(
                            bounds.origin,
                            line_height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    });
                }
            },
        )
        .size_full()
        .into_any_element()
    }
}

/// [`tool_group_title`] in any pair of tones: the line rests in `base` and
/// the sweep peaks at `peak`.
fn shimmer_title(
    key: impl Into<SharedString>,
    text: SharedString,
    shimmer_started: Option<Instant>,
    base: gpui::Hsla,
    peak: gpui::Hsla,
) -> AnyElement {
    let Some(started_at) = shimmer_started else {
        // Keep the ordinary inherited hover color when the group is settled
        // (and when reduced motion turns the active shimmer off).
        return SensitiveText::new(text).into_any_element();
    };
    // Keep the title as ONE normal text run. Splitting it per character copies
    // the gradient stops, but also splits shaping/kerning and makes the sweep
    // visibly hop one glyph at a time. The cached overlay repaints quantized
    // spans through moving clips without invalidating the parent transcript.
    let overlay = div().absolute().inset_0().child(ShimmerOverlay {
        key: key.into(),
        text: text.clone(),
        base,
        peak,
        started_at,
    });
    div()
        .relative()
        .h_full()
        .min_w_0()
        .flex_1()
        .overflow_hidden()
        .child(SensitiveText::new(text))
        .child(overlay)
        .into_any_element()
}

// `single_line` and the per-kind chip label/detail are shared with the terminal
// viewport (`zuse_protocol::view`): a tool must be named identically on every
// surface, and the one-line collapse is needed for the same reason in both (a
// literal newline breaks gpui's ellipsis logic and would be a cursor move in a
// cell grid).
pub use zuse_protocol::view::{single_line, tool_chip_content};

/// Analytic expanded-chips height — no measurement needed for the fold tween.
pub fn chips_height(count: usize) -> f32 {
    if count == 0 {
        return 0.0;
    }
    CHIPS_TOP_PAD + count as f32 * CHIP_HEIGHT + (count as f32 - 1.0) * CHIP_GAP
}

/// Analytic height an open detail adds to its chip's card (separator + body)
/// — output blocks by line count, diff blocks via the changes pane's own
/// [`crate::changes::body_height_with`] in the diff `mode` shown, since a
/// split diff pairs lines and needs fewer rows than unified. The chip's own
/// [`CHIP_HEIGHT`] is already counted by [`chips_height`].
pub fn detail_height(detail: &ToolDetail, mode: crate::changes::DiffMode) -> f32 {
    let body = match detail {
        ToolDetail::Output {
            lines,
            truncated_by,
        } => {
            let rows = lines.len() + usize::from(*truncated_by > 0);
            rows as f32 * OUTPUT_LINE_HEIGHT + OUTPUT_BODY_PAD
        }
        ToolDetail::Thought {
            lines,
            truncated_by,
        } => {
            let rows = lines.len() + usize::from(*truncated_by > 0);
            rows as f32 * OUTPUT_LINE_HEIGHT + OUTPUT_BODY_PAD
        }
        ToolDetail::Diff { file, .. } => crate::changes::body_height_with(
            file,
            &[],
            None,
            mode,
            crate::changes::DIFF_LINE_HEIGHT,
        ),
        ToolDetail::Stats { stats } => stats.len() as f32 * OUTPUT_LINE_HEIGHT + OUTPUT_BODY_PAD,
    };
    DETAIL_SEPARATOR + body
}

/// Tool image preview frame height; widths follow each image's aspect.
const TOOL_IMAGE_HEIGHT: f32 = 220.0;
const TOOL_IMAGE_MAX_WIDTH: f32 = 560.0;
const TOOL_IMAGE_PAD: f32 = 8.0;
/// Analytic height an open chip's image strip adds (separator + frames).
const TOOL_IMAGE_STRIP_HEIGHT: f32 = DETAIL_SEPARATOR + TOOL_IMAGE_HEIGHT + 2.0 * TOOL_IMAGE_PAD;

/// The open image context menu: what to copy and where it lives.
struct ImageMenu {
    path: String,
    devices: Vec<String>,
    position: Point<Pixels>,
    active: Option<usize>,
}

/// Spawn chips never expand, so they never preview images either.
fn chip_has_images(tool: &ToolItem) -> bool {
    !tool.images.is_empty() && !is_spawn_link(tool)
}

/// Height of the "Show full output/diff" affordance row appended below an
/// open detail whose full payload lives in the sidecar (chat2-sync A3).
pub const BLOB_AFFORDANCE_HEIGHT: f32 = 24.0;

/// What an open chip's [`BLOB_AFFORDANCE_HEIGHT`] row offers: a lazy sidecar
/// fetch ("Show full output/diff"). One slot, so the analytic height sums
/// stay a single `is_some` check.
#[derive(Clone)]
struct ChipAffordance {
    blob_ref: SharedString,
    label: SharedString,
}

/// Line cap for a FETCHED full output (a defensive ceiling, not a doc cap —
/// the harness bounds outputs at 4KiB, so this is rarely reached).
const FULL_OUTPUT_MAX_LINES: usize = 400;

/// Build the upgraded detail from a fetched sidecar blob. Diff blobs parse
/// the `ToolDiff` JSON through the same pipeline as inline diffs; output
/// blobs render (near-)uncapped — fetching past the summary was the point.
fn blob_detail(text: &str, is_diff: bool) -> Option<ToolDetail> {
    if is_diff {
        let diff: zuse_protocol::ToolDiff = serde_json::from_str(text).ok()?;
        return tool_detail(None, Some(&diff), None);
    }
    let mut lines: Vec<SharedString> = text.lines().map(output_line).collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return None;
    }
    let truncated_by = lines.len().saturating_sub(FULL_OUTPUT_MAX_LINES);
    lines.truncate(FULL_OUTPUT_MAX_LINES);
    Some(ToolDetail::Output {
        lines,
        truncated_by,
    })
}

/// Compact byte size for the fetch affordance label ("812 B", "12 KB").
fn format_kb(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

// ---------------------------------------------------------------------------
// Working indicator flavour (pure; rendered by the shell strip)
// ---------------------------------------------------------------------------

/// Compact elapsed formatting, using at most two units up to days.
pub fn format_elapsed(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3_600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else if secs < 86_400 {
        format!("{}h {}m", secs / 3_600, (secs % 3_600) / 60)
    } else {
        format!("{}d {}h", secs / 86_400, (secs % 86_400) / 3_600)
    }
}

/// The trailer's word once the turn has settled but its subagents still run.
fn waiting_for_subagents_label(count: u32) -> String {
    match count {
        1 => "Waiting for 1 subagent".to_owned(),
        n => format!("Waiting for {n} subagents"),
    }
}

// Keep the phrases and six-second cadence aligned with the Solid web trailer.
const ANIME_WORKING_PHRASES: &[&str] = &[
    "Expanding domain…",
    "Summoning shadow army…",
    "Activating Gear 5…",
    "Charging total concentration breathing…",
    "Unlocking bankai…",
    "Gathering chakra…",
    "Going Super Saiyan…",
    "Raising power level past 9000…",
    "Charging a Kamehameha…",
    "Spinning up a Rasengan…",
    "Activating sharingan…",
    "Entering sage mode…",
    "Opening the Eight Gates…",
    "Naruto running to the answer…",
    "Loading training arc…",
    "Engaging Ultra Instinct…",
];

/// What an Intern's own working row says while its turn runs.
pub(crate) const INTERN_THINKING: &str = "Thinking it through";

/// An Intern's working row: its face's activity and the words beside it.
/// Starting, a send on its way and a turn that hasn't said what it does all
/// read as [`INTERN_THINKING`]: the row never names a delivery step or the
/// computer. Only a send held on a degraded path, subagents being waited on
/// and the agent's own notice (a model reconnect) say something else.
fn intern_working_row(
    queued: bool,
    waiting: u32,
    notice: Option<String>,
    progress: Option<(InternActivity, &str)>,
    streaming: bool,
    elapsed_secs: i64,
) -> (InternActivity, String) {
    let notice = notice.filter(|notice| !notice.trim().is_empty());
    if queued || waiting > 0 || notice.is_some() {
        let activity = if waiting > 0 {
            InternActivity::Delegate
        } else {
            InternActivity::Wait
        };
        return (
            activity,
            working_word(queued, false, waiting, notice, elapsed_secs),
        );
    }
    match progress {
        Some((activity, label)) => (activity, label.to_owned()),
        None if streaming => (InternActivity::Stream, "Writing a reply".into()),
        None => (InternActivity::Thinking, INTERN_THINKING.into()),
    }
}

/// Sending, queueing, subagent waits and transient notices take priority over
/// the anime phrase, which rotates every six seconds of the current turn.
pub(crate) fn working_word(
    queued: bool,
    sending: bool,
    waiting: u32,
    notice: Option<String>,
    elapsed_secs: i64,
) -> String {
    if queued {
        "Queued — will send automatically".to_owned()
    } else if sending {
        "Sending…".to_owned()
    } else if waiting > 0 {
        waiting_for_subagents_label(waiting)
    } else if let Some(notice) = notice.filter(|notice| !notice.trim().is_empty()) {
        notice
    } else {
        let index = (elapsed_secs.max(0) / 6) % ANIME_WORKING_PHRASES.len() as i64;
        ANIME_WORKING_PHRASES[index as usize].to_owned()
    }
}

// ---------------------------------------------------------------------------
// Highlight store (background, time-sliced, paint-only)
// ---------------------------------------------------------------------------

struct HighlightEntry {
    key: DocumentHighlightKey,
    document: Option<Weak<zuse_syntax::HighlightedDocument>>,
    _task: Option<Task<()>>,
}

/// Cache of tokenized code blocks keyed by `(row id, block ix)`. Tokenization
/// runs on the background executor, time-sliced; results apply as paint-only
/// run colors when they land.
#[derive(Default)]
struct HighlightStore {
    entries: HashMap<(SharedString, usize), HighlightEntry>,
    cache: SyntaxHighlightCache,
}

impl HighlightStore {
    /// Current tokens if ready; kicks a background tokenize when stale/missing.
    fn request(
        &mut self,
        row_id: SharedString,
        block_ix: usize,
        lang: Lang,
        code: &str,
        cx: &mut Context<Transcript>,
    ) -> Option<Arc<zuse_syntax::HighlightedDocument>> {
        let slot_key = (row_id.clone(), block_ix);
        let document_key = DocumentHighlightKey::new(lang, code);
        if let Some(entry) = self.entries.get(&slot_key)
            && entry.key == document_key
        {
            let document = entry.document.as_ref()?;
            if let Some(document) = document.upgrade() {
                return Some(document);
            }
        }
        if let Some(document) = self.cache.get(&document_key) {
            self.entries.insert(
                slot_key,
                HighlightEntry {
                    key: document_key,
                    document: Some(Arc::downgrade(&document)),
                    _task: None,
                },
            );
            return Some(document);
        }
        let code = code.to_string();
        let source_bytes = code.len();
        let task = cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let document = cx
                .background_executor()
                .spawn(async move {
                    zuse_syntax::highlight(zuse_syntax::HighlightRequest {
                        source: &code,
                        path: None,
                        fence_tag: Some(match lang {
                            Lang::Rust => "rust",
                            Lang::JavaScript => "javascript",
                            Lang::Jsx => "jsx",
                            Lang::TypeScript => "typescript",
                            Lang::Tsx => "tsx",
                            Lang::Python => "python",
                            Lang::Go => "go",
                            Lang::Json => "json",
                            Lang::Jsonc => "jsonc",
                            Lang::Bash => "bash",
                            Lang::Toml => "toml",
                            Lang::Markdown => "markdown",
                            Lang::Html => "html",
                            Lang::Css => "css",
                            Lang::Yaml => "yaml",
                            Lang::C => "c",
                            Lang::Cpp => "cpp",
                            Lang::CSharp => "csharp",
                            Lang::Java => "java",
                            Lang::Kotlin => "kotlin",
                            Lang::Swift => "swift",
                            Lang::Ruby => "ruby",
                            Lang::Php => "php",
                            Lang::Sql => "sql",
                            Lang::Lua => "lua",
                            Lang::Dockerfile => "dockerfile",
                            Lang::Nix => "nix",
                            Lang::Make => "make",
                        }),
                    })
                    .ok()
                })
                .await;
            this.update(cx, |transcript, cx| {
                if let Some(document) = document {
                    let document = Arc::new(document);
                    let retained = transcript
                        .highlights
                        .cache
                        .insert(document_key, document.clone());
                    if let Some(entry) = transcript.highlights.entries.get_mut(&slot_key)
                        && entry.key == document_key
                    {
                        tracing::debug!(
                            language = ?lang,
                            source_bytes,
                            spans = document.lines.iter().map(Vec::len).sum::<usize>(),
                            elapsed_us = started.elapsed().as_micros() as u64,
                            "syntax highlight ready"
                        );
                        entry.document = retained.then(|| Arc::downgrade(&document));
                        cx.notify();
                    }
                }
            })
            .ok();
        });
        self.entries.insert(
            (row_id, block_ix),
            HighlightEntry {
                key: document_key,
                document: None,
                _task: Some(task),
            },
        );
        None
    }
}

// ---------------------------------------------------------------------------
// Transcript entity
// ---------------------------------------------------------------------------

#[derive(Default, Clone, Copy)]
struct FoldState {
    /// User pin (click); `None` follows the auto-open rule.
    open: Option<bool>,
    /// Bumped per toggle — keys the 200ms height tween.
    epoch: usize,
    /// Height at the moment of the toggle (the tween's start). The destination
    /// is always the *current* target height, so content growth after a toggle
    /// snaps instead of replaying a stale tween.
    from: f32,
    /// When the toggle happened. The tween is armed only for a short window
    /// after the click: gpui replays an element's animation on REMOUNT, and a
    /// virtualized row scrolling back into view is a remount — an armed-forever
    /// tween made every once-collapsed group flash open→closed on each
    /// reappearance (user report).
    toggled_at: Option<Instant>,
    /// Per-toggle duration. User bubbles scale this with travel distance;
    /// existing tool folds leave it at zero and keep their catalog constants.
    duration_ms: u64,
    /// Extra user-body height revealed by Show more. It is not reply growth
    /// and must not permanently consume the sent turn's reservation.
    user_expansion_height: f32,
}

/// A collapsible tool group's body as last rendered: a change in `open`
/// starts the fold tween from the rendered height.
#[derive(Default)]
struct ToolGroupBody {
    rendered_open: Option<bool>,
    rendered_height: f32,
}

fn tool_row_reveal_progress(start: Option<Instant>, now: Instant, reduce_motion: bool) -> f32 {
    let Some(start) = start.filter(|_| !reduce_motion) else {
        return 1.0;
    };
    let elapsed = now.checked_duration_since(start).unwrap_or_default();
    let raw = elapsed.as_secs_f32() / TOOL_ROW_REVEAL.total().as_secs_f32();
    TOOL_ROW_REVEAL.curve.eval(raw)
}

fn tool_connector_reveal_progress(
    start: Option<Instant>,
    now: Instant,
    reduce_motion: bool,
) -> f32 {
    let Some(start) = start.filter(|_| !reduce_motion) else {
        return 1.0;
    };
    let elapsed = now.checked_duration_since(start).unwrap_or_default();
    let raw = elapsed.as_secs_f32() / TOOL_CONNECTOR_REVEAL.total().as_secs_f32();
    TOOL_CONNECTOR_REVEAL.curve.eval(raw)
}

/// Split one arrival into a continuous tree draw. For child rows, the previous
/// row grows its continuation to the boundary first, then this row draws its
/// incoming trunk and elbow. The branch slightly overlaps the end of the
/// incoming phase so there is no dead frame at the bend.
fn tool_connector_parts(progress: f32, has_predecessor: bool) -> (f32, f32) {
    let progress = progress.clamp(0.0, 1.0);
    let (incoming_start, incoming_end, branch_start) = if has_predecessor {
        (0.45, 0.72, 0.68)
    } else {
        (0.0, 0.62, 0.58)
    };
    let incoming = ((progress - incoming_start) / (incoming_end - incoming_start)).clamp(0.0, 1.0);
    let branch = ((progress - branch_start) / (1.0 - branch_start)).clamp(0.0, 1.0);
    (incoming, branch)
}

/// The outgoing trunk belongs visually to the row that is already present,
/// but its timing belongs to the next row's arrival.
fn tool_connector_continuation(next_progress: Option<f32>) -> f32 {
    next_progress
        .map(|progress| (progress / 0.45).clamp(0.0, 1.0))
        .unwrap_or(0.0)
}

/// Reveal by distance along the elbow and straight leg, so changing the branch
/// length does not introduce a speed jump at their junction.
fn activity_branch_points(progress: f32) -> Vec<Point<f32>> {
    let mut path: Vec<_> = (0..=24)
        .map(|step| {
            let t = step as f32 / 24.0;
            point(
                ACTIVITY_BEND_RADIUS * t * t,
                ACTIVITY_BEND_RADIUS * (2.0 * t - t * t),
            )
        })
        .collect();
    path.push(point(
        ACTIVITY_BRANCH_END_X - ACTIVITY_TRUNK_X,
        ACTIVITY_BEND_RADIUS,
    ));
    if progress >= 1.0 {
        return path;
    }
    let lengths: Vec<_> = path
        .windows(2)
        .map(|pair| (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y))
        .collect();
    let mut remaining = lengths.iter().sum::<f32>() * progress.clamp(0.0, 1.0);
    let mut visible = vec![path[0]];
    for (pair, length) in path.windows(2).zip(lengths) {
        if remaining <= 0.0 {
            break;
        }
        let t = (remaining / length).min(1.0);
        visible.push(point(
            motion::lerp(pair[0].x, pair[1].x, t),
            motion::lerp(pair[0].y, pair[1].y, t),
        ));
        remaining -= length;
    }
    visible
}

/// The compact work fold's animated body budget: `fold.from` lerps toward
/// the rows' measured total while open (zero when closed) under the shared
/// [`TOOL_FOLD`] spec. Each sibling body row clips to `budget - prefix`, so
/// the group opens/closes exactly like an ordinary tool fold's single
/// overflow-hidden container — including reversals, which seed `from` with
/// the budget in flight.
fn compact_body_height(fold: FoldState, total: f32, reduce_motion: bool, now: Instant) -> f32 {
    let target = if fold.open.unwrap_or(false) {
        total
    } else {
        0.0
    };
    let Some(at) = fold.toggled_at.filter(|_| !reduce_motion) else {
        return target;
    };
    let t = TOOL_FOLD
        .curve
        .eval(now.saturating_duration_since(at).as_secs_f32() / TOOL_FOLD.total().as_secs_f32());
    motion::lerp(fold.from, target, t)
}

/// Clip geometry for one compact-fold body row: `(prefix, own, total)`
/// natural heights over the contiguous `work_id` run containing `ix`.
/// Unmeasured rows report 0 until their prepaint probe lands — they stay
/// clipped for that one pass instead of flashing open at full height.
fn compact_fold_geometry(
    rows: &[Row],
    heights: &HashMap<SharedString, Rc<Cell<f32>>>,
    work_id: &SharedString,
    ix: usize,
) -> (f32, f32, f32) {
    let mut start = ix;
    while start > 0 && rows[start - 1].compact_fold.as_ref() == Some(work_id) {
        start -= 1;
    }
    let mut prefix = 0.0;
    let mut own = 0.0;
    let mut total = 0.0;
    for (j, row) in rows.iter().enumerate().skip(start) {
        if row.compact_fold.as_ref() != Some(work_id) {
            break;
        }
        let height = heights.get(&row.id).map_or(0.0, |cell| cell.get());
        if j < ix {
            prefix += height;
        } else if j == ix {
            own = height;
        }
        total += height;
    }
    (prefix, own, total)
}

/// BoardUI's measured recipe: a 300%-wide repeating gradient moves from 200%
/// to -100%. The broad highlight has a 48%-of-title shoulder around
/// each peak; adjacent copies sit three title-widths apart. Sampling this by
/// x-coordinate lets the paint clips reproduce the continuous pattern.
fn tool_title_shimmer_amount(x: f32, phase: f32) -> f32 {
    let primary_center = -2.5 + phase.clamp(0.0, 1.0) * 6.0;
    (-2..=2)
        .map(|copy| primary_center + copy as f32 * 3.0)
        .map(|center| (1.0 - (x - center).abs() / TOOL_GROUP_SHIMMER_HALF_WIDTH).clamp(0.0, 1.0))
        .fold(0.0, f32::max)
}

fn tool_title_shimmer_phase(start: Instant, now: Instant) -> f32 {
    let elapsed = now.checked_duration_since(start).unwrap_or_default();
    (elapsed.as_secs_f32() / TOOL_GROUP_SHIMMER_DURATION.as_secs_f32()).fract()
}

/// Viewport compensation paired with a long user-message collapse. While the
/// row loses height, this scrolls upward by the same eased distance so a
/// bottom-pinned viewport keeps the collapsing bubble in view.
struct UserCollapseScroll {
    started_at: Instant,
    duration_ms: u64,
    height_delta: f32,
    row_ix: usize,
    initial_top: f32,
    target_top: f32,
}

/// A locally-sent turn reserves the viewport below its prompt. The last row
/// has a minimum height, so streaming content and the working trailer consume
/// or release space in the same layout pass. Only changes to the preceding
/// rows require a post-layout refinement. Wheel input releases the automatic
/// glide/hold while preserving the reservation; overflow hands off to the
/// ordinary bottom spring. Chat switches restore the reservation released.
#[derive(Clone, Debug)]
struct OwnTurnAnchor {
    chat_id: String,
    message_id: SharedString,
    /// The step still owns the viewport (glide → hold). Any wheel/touch
    /// input releases it — the reservation stays behind as plain scrollable
    /// space, and the ordinary escape/restick rules apply from then on.
    held: bool,
    /// The entry glide has landed; the hold now re-asserts the prompt's
    /// position absolutely after every layout (glue- and lag-proof — the
    /// exact mechanism the shipped first-send anchor used).
    positioned: bool,
    /// A fresh send may install the anchor one notification before its echo.
    /// Once the prompt has appeared, its later disappearance is terminal
    /// (failed echo or removed entry) and the runway must retire.
    seen_prompt: bool,
}

impl OwnTurnAnchor {
    fn released_for_restore(mut self) -> Self {
        self.held = false;
        self.positioned = false;
        self.seen_prompt = true;
        self
    }

    fn observe_prompt(&mut self, exists: bool) -> bool {
        if exists {
            self.seen_prompt = true;
        }
        exists || !self.seen_prompt
    }
}

/// Locally-authored queue rows whose stable ids have not appeared in the
/// transcript yet. Registration is deliberately inert: adding a queue row
/// must leave the currently-visible turn and its runway untouched. Once a
/// matching prompt materializes, the newest match becomes the own-turn anchor.
#[derive(Default)]
struct PendingQueuedTurns {
    items: VecDeque<(String, SharedString)>,
}

impl PendingQueuedTurns {
    fn register(&mut self, chat_id: String, message_id: String) {
        self.items
            .retain(|(chat, id)| chat != &chat_id || id.as_ref() != message_id);
        self.items
            .push_back((chat_id, SharedString::from(message_id)));
        while self.items.len() > MAX_PENDING_QUEUED_TURNS {
            self.items.pop_front();
        }
    }

    fn has_materialized(&self, chat_id: &str, rows: &[Row]) -> bool {
        self.items.iter().any(|(chat, message_id)| {
            chat == chat_id
                && rows
                    .iter()
                    .any(|row| row.turn_start && row.entry_id == message_id.as_ref())
        })
    }

    /// Consume every candidate from this chat that is now present and return
    /// the newest one. Multiple rows can land in one doc frame; the last send
    /// owns the runway, matching consecutive immediate sends.
    fn take_latest_materialized(&mut self, chat_id: &str, rows: &[Row]) -> Option<String> {
        let mut latest = None;
        self.items.retain(|(chat, message_id)| {
            let materialized = chat == chat_id
                && rows
                    .iter()
                    .any(|row| row.turn_start && row.entry_id == message_id.as_ref());
            if materialized {
                latest = Some(message_id.to_string());
            }
            !materialized
        });
        latest
    }
}

/// A stable per-chat viewport anchor. Row identity is preferred over its old
/// index because async replay can insert or remove rows while a chat is away.
#[derive(Clone, Debug)]
struct ViewportAnchor {
    row_id: SharedString,
    entry_id: SharedString,
    fallback_ix: usize,
    offset_in_row: Pixels,
}

impl ViewportAnchor {
    fn capture(rows: &[Row], scroll_top: ListOffset) -> Option<Self> {
        let fallback_ix = scroll_top.item_ix.min(rows.len().checked_sub(1)?);
        let row = &rows[fallback_ix];
        Some(Self {
            row_id: row.id.clone(),
            entry_id: row.entry_id.clone(),
            fallback_ix,
            offset_in_row: scroll_top.offset_in_item,
        })
    }

    fn resolve_exact(&self, rows: &[Row]) -> Option<ListOffset> {
        let item_ix = rows.iter().position(|row| row.id == self.row_id)?;
        Some(ListOffset {
            item_ix,
            offset_in_item: self.offset_in_row,
        })
    }

    fn resolve(&self, rows: &[Row]) -> Option<ListOffset> {
        if let Some(offset) = self.resolve_exact(rows) {
            return Some(offset);
        }

        // A row can disappear when a streaming block is reshaped. Stay in the
        // same message entry, choosing the surviving row nearest the old
        // location; the intra-row offset is no longer meaningful in that case.
        let item_ix = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.entry_id == self.entry_id)
            .min_by_key(|(ix, _)| ix.abs_diff(self.fallback_ix))
            .map(|(ix, _)| ix)
            .unwrap_or_else(|| self.fallback_ix.min(rows.len().saturating_sub(1)));
        (!rows.is_empty()).then_some(ListOffset {
            item_ix,
            offset_in_item: px(0.0),
        })
    }
}

/// Session-local viewport state. Chats that were following their tail keep
/// following it; only user-owned viewports restore a concrete row anchor.
#[derive(Clone, Debug)]
enum SavedViewport {
    FollowTail,
    Anchored {
        anchor: ViewportAnchor,
        distance_from_bottom: f32,
        /// Preserve the runway that made a short active turn scrollable.
        /// Navigation releases its automatic hold, so revisiting restores the
        /// viewport without immediately following new output to the bottom.
        own_turn: Option<OwnTurnAnchor>,
    },
}

struct RestoredViewport {
    offset: ListOffset,
    distance_from_bottom: f32,
    own_turn: Option<OwnTurnAnchor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ViewportFinalizeToken {
    generation: u64,
    layout_revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TranscriptReplayState {
    Pending,
    Empty,
    Populated,
}

impl TranscriptReplayState {
    fn authoritative_empty(self) -> bool {
        self == Self::Empty
    }

    fn allows_fallback(self) -> bool {
        self == Self::Populated
    }
}

impl ViewportFinalizeToken {
    fn still_current(self, generation: u64) -> bool {
        self.generation == generation
    }

    fn layout_settled(self, layout_revision: u64) -> bool {
        self.layout_revision == layout_revision
    }
}

impl SavedViewport {
    fn capture(
        rows: &[Row],
        scroll_top: ListOffset,
        pinned: bool,
        distance_from_bottom: f32,
        own_turn: Option<&OwnTurnAnchor>,
    ) -> Option<Self> {
        if rows.is_empty() {
            return None;
        }
        if pinned {
            return Some(Self::FollowTail);
        }
        Some(Self::Anchored {
            anchor: ViewportAnchor::capture(rows, scroll_top)?,
            distance_from_bottom,
            own_turn: own_turn.cloned(),
        })
    }

    /// Before the opening reset arrives, rows may contain only optimistic
    /// echoes. In that gap an exact row is safe, but entry/index fallbacks
    /// would mistake an unrelated echo for the authoritative transcript.
    fn resolve(&self, rows: &[Row], allow_fallback: bool) -> Option<RestoredViewport> {
        let Self::Anchored {
            anchor,
            distance_from_bottom,
            own_turn,
        } = self
        else {
            return None;
        };
        let offset = if allow_fallback {
            anchor.resolve(rows)?
        } else {
            anchor.resolve_exact(rows)?
        };
        let own_turn = own_turn
            .clone()
            .filter(|turn| {
                rows.iter()
                    .any(|row| row.turn_start && row.entry_id == turn.message_id)
            })
            .map(OwnTurnAnchor::released_for_restore);
        Some(RestoredViewport {
            offset,
            distance_from_bottom: *distance_from_bottom,
            own_turn,
        })
    }
}

#[derive(Default)]
struct SavedViewportCache {
    by_chat: HashMap<String, SavedViewport>,
    recency: VecDeque<String>,
}

impl SavedViewportCache {
    fn insert(&mut self, chat_id: String, viewport: SavedViewport) {
        if self.by_chat.contains_key(&chat_id) {
            self.recency.retain(|candidate| candidate != &chat_id);
        }
        self.recency.push_back(chat_id.clone());
        self.by_chat.insert(chat_id, viewport);
        while self.by_chat.len() > MAX_SAVED_VIEWPORTS {
            let Some(evicted) = self.recency.pop_front() else {
                break;
            };
            self.by_chat.remove(&evicted);
        }
    }

    fn get_cloned_and_touch(&mut self, chat_id: &str) -> Option<SavedViewport> {
        let viewport = self.by_chat.get(chat_id).cloned()?;
        self.recency.retain(|candidate| candidate != chat_id);
        self.recency.push_back(chat_id.to_string());
        Some(viewport)
    }
}

pub struct Transcript {
    state: Entity<AppState>,
    list: ListState,
    /// The rows on screen and the arrival state derived with them.
    row_model: RowModel,
    last_source: Option<(
        Option<String>,
        TranscriptReplayState,
        u64,
        bool,
        Option<crate::question_card::AnswerInFlight>,
        // Earlier history is not loaded: some unrun messages belong to it.
        bool,
    )>,
    chat_id: Option<String>,
    /// The shell may retain this already-laid-out view briefly for its exit.
    /// Cleared as soon as the exit is invisible; never used for another chat.
    retain_on_deselect: bool,
    /// `Some(doc_id)` pins this instance to a SUBAGENT doc: rows come from
    /// `AppState::sub_transcript(doc_id)` instead of the selected chat, and
    /// the instance is READ-ONLY — no echoes, no own-turn hold, and no global
    /// attachment protection (that set is shared with the primary transcript
    /// and overwritten wholesale).
    doc_override: Option<String>,
    /// Whether an override instance watches a LIVE doc (`for_doc(follow)`):
    /// only then may the working trailer render — a frozen snapshot must
    /// never spin, whatever its entries claim.
    doc_live: bool,
    /// Where the chat's turn activity comes from when the app state alone
    /// can't say: a cloud conversation's outbox, command records and
    /// computer. Read during render only, never while that conversation is
    /// being updated.
    turn_source: Option<Rc<dyn Fn(&gpui::App) -> Option<TurnActivity>>>,
    /// The working line the last row last carried; the list caches that
    /// row's height, so a change remeasures it.
    last_line: Line,
    /// The messages drawn with the line that says the chat kept its settings.
    message_notes: HashMap<String, crate::state::MessageNote>,
    /// The session notice the working row last showed, to repaint on change.
    last_notice: Option<String>,
    /// Memory-only viewport state for primary chats visited in this window.
    /// A transcript instance is shared across tabs, so the active ListState is
    /// reset on every attach and cannot retain these positions by itself.
    saved_viewports: SavedViewportCache,
    /// The row that carries the earlier-history strip: the first loaded row
    /// while the host reports older messages. Tracked so the strip's height
    /// can be moved between rows without shifting what the reader sees.
    history_loader: Option<SharedString>,
    /// Mirrors the loader's in-flight state so a label change repaints.
    history_loading: bool,
    saved_history: Option<bool>,
    /// First row id an automatic load was last requested from. A page that
    /// adds nothing leaves it unchanged, which falls back to a manual click
    /// instead of requesting the same page forever.
    history_auto_from: Option<SharedString>,
    /// An anchored viewport waiting for the selected chat's async replay.
    pending_viewport: Option<SavedViewport>,
    /// Generation of the selected chat, guarding post-layout restoration
    /// callbacks across rapid A→B→A navigation.
    viewport_generation: u64,
    /// A restored item anchor needs one post-layout refresh of distance-based
    /// UI state; programmatic list scrolling never invokes `handle_scroll`.
    viewport_finalize_pending: bool,
    viewport_finalize_scheduled: bool,
    /// Bumped whenever sync or own-turn logic invalidates measured rows. The
    /// post-restore finalizer waits until one layout completes without another
    /// invalidation, avoiding a stale jump-button decision.
    viewport_layout_revision: u64,
    /// One-shot "open at the latest content" for UNPINNED (frozen) override
    /// instances: rows land ASYNC after the tab opens (watch replay / blob
    /// fetch), so the end-scroll fires on the first non-empty sync, then
    /// never again — landing at the end and FOLLOWING it are different
    /// states, and the user owns the viewport from there. Pinned instances
    /// don't need it (the pin branch already opens at the end).
    land_end_pending: bool,
    folds: HashMap<SharedString, FoldState>,
    /// Rendered fold state of collapsible tool groups, for their tweens.
    tool_group_bodies: HashMap<SharedString, ToolGroupBody>,
    /// Workflow boards' interaction state (selected tile, expanded columns,
    /// script disclosure), by row id.
    workflow_boards: HashMap<SharedString, crate::workflow_board::BoardState>,
    /// Detail folds (output/diff) per chip, keyed `"{row_id}#d{ix}"` — full
    /// [`FoldState`]s so detail bodies tween open/closed exactly like the
    /// group fold. Render-local like `folds` — never part of the row
    /// fingerprint.
    tool_details: HashMap<SharedString, FoldState>,
    /// The last "toggle all tool details" press. Groups and chips without a
    /// later click of their own follow it; `None` until the first press.
    bulk_tool_details: Option<bool>,
    /// The find-in-chat bar, while open.
    find: Option<find::FindBar>,
    /// A search result still waiting for its message to load.
    landing: Option<find::Landing>,
    /// Expand/collapse state for user bubbles past [`USER_COLLAPSED_LINES`],
    /// keyed by row id. Render-local like `folds` — never part of the row
    /// fingerprint, so toggling one costs a repaint, not a rebuild.
    user_folds: HashMap<SharedString, FoldState>,
    /// Intern coordinator turns whose full prompt is shown, by row id.
    /// Collapsed by default; render-local, never part of the row fingerprint.
    intern_prompts_open: HashSet<SharedString>,
    /// Full laid-out text heights for long user bubbles. The text's paint
    /// canvas writes these cells without notifying or mutating the transcript;
    /// click handlers read them as exact endpoints for the RESIZE tween. This
    /// preserves smooth layout motion without a paint → notify feedback loop.
    user_heights: HashMap<SharedString, Rc<Cell<f32>>>,
    /// Parsed display text for visible user bubbles, reused across repaints.
    user_markdown: HashMap<SharedString, (SharedString, Arc<BlockTree>)>,
    /// Pending long-press toggle. A single task is enough because only one
    /// pointer can own a hold gesture at a time; a token invalidates stale
    /// timers when the pointer is released or moves into a text selection.
    user_hold_task: Option<Task<()>>,
    user_hold_token: u64,
    user_collapse_scroll: Option<UserCollapseScroll>,
    /// Tracks the queued frame, even when its animation is canceled/replaced.
    /// Only that callback clears it, so rapid input cannot fork frame drivers.
    user_collapse_scroll_scheduled: bool,
    /// Streaming fade veils, one per live markdown row (dropped on completion).
    veils: HashMap<SharedString, Rc<RefCell<RowVeil>>>,
    /// Messages arriving while the chat is open, easing in.
    entrances: entrance::Entrances,
    /// Cross-frame flatten/shape-input cache (see [`RenderCache`]): fade
    /// frames reuse settled blocks' text+runs; the incremental parser's stable
    /// boundary invalidates only the live tail per commit.
    render_cache: Rc<RefCell<RenderCache>>,
    workspace_link: Option<render::LinkUi>,
    /// File-link roots per linking chat, valid for one
    /// `AppState::link_roots_revision`: every rendered row asks for them.
    file_link_roots: (
        u64,
        HashMap<SharedString, Rc<Vec<crate::workspace_links::FileLinkRoot>>>,
    ),
    /// Inline code spans that name an existing file, rewritten into the
    /// Markdown links they stand for per text part (see
    /// [`crate::markdown::inline_code_links`]). Reset with the same
    /// link-roots revision that resets `file_link_roots`.
    inline_code_links: crate::markdown::inline_code_links::InlineCodeLinkCache,
    rendered_rows: HashSet<SharedString>,
    /// Recently rendered rows kept warm in `render_cache` / `user_markdown`
    /// across short back-and-forth scrolls while keeping memory bounded.
    recent_cache_order: VecDeque<SharedString>,
    recent_cache_set: HashSet<SharedString>,
    /// Bumped whenever `row_model` rows splice or the attached chat changes,
    /// invalidating memoized rail tick positions.
    rows_generation: u64,
    /// Last UI typography generation reflected in `list` item measurements.
    /// Family and size changes can alter prose wrapping without changing row
    /// identity, so the virtual list must explicitly discard cached heights.
    typography_generation: u32,
    content_width: f32,
    /// Review fixture: every work group renders open.
    #[cfg(feature = "browser-fixture")]
    fixture_open_groups: bool,
    /// Last global code-fence layout generation applied to this transcript.
    /// Each instance owns separate scroll handles and list measurements, so
    /// every one must reset itself after a global Fit-mode transition.
    code_fences_generation: u64,
    split_diffs: bool,
    /// Compact mode as last applied to this instance's row split. Render
    /// polls the setting each frame; a flip rebuilds every row.
    compact_mode: bool,
    /// Last live elapsed (seconds) per assistant entry, used if `duration_ms`
    /// has not landed on the doc yet when the turn settles.
    compact_last_elapsed: HashMap<String, i64>,
    /// Natural heights of compact-fold body rows, written by each row's
    /// prepaint probe without notifying. The work fold's TOOL_FOLD tween
    /// clips the sibling rows against one shared budget without knowing
    /// their layout up front.
    compact_fold_heights: HashMap<SharedString, Rc<Cell<f32>>>,
    /// Post-tween sweep that drops a closed work fold's retained body rows.
    compact_fold_settle: Option<Task<()>>,
    highlights: HighlightStore,
    show_jump_button: bool,
    /// Distance from the bottom at the last observation (wheel event or spring
    /// tick) — restick and escape are direction-aware
    /// (see [`Transcript::should_restick`]).
    last_scroll_distance: f32,
    /// The stick-to-bottom pin. Broken only by user input (wheel/touch up);
    /// re-engaged inside the 70px band, after an own-send first overflows, and
    /// on the jump button.
    pinned: bool,
    /// A locally-sent prompt currently held near the viewport top while its
    /// reply grows into the empty space below it.
    own_turn: Option<OwnTurnAnchor>,
    /// Queue rows authored in this window. They become own-turn anchors only
    /// after the host promotes their stable id into a transcript message.
    pending_queued_turns: PendingQueuedTurns,
    /// The own-turn prompt is a new chat's first message, which the server
    /// may record under another id than the stand-in shown at send: when the
    /// anchored copy goes, the anchor moves to the chat's first message
    /// instead of retiring (see [`Self::on_own_first_send`]).
    own_turn_follows_first: bool,
    /// A layout-affecting change needs one post-layout own-turn measurement.
    own_turn_kick: bool,
    /// One own-turn `on_next_frame` callback in flight at most.
    own_turn_scheduled: bool,
    /// Wall-clock of the previous entry-glide tick (`None` = not gliding).
    own_turn_last_tick: Option<Instant>,
    spring: StickSpring,
    /// Wall-clock of the previous spring tick (`None` = parked).
    spring_last_tick: Option<Instant>,
    /// When the spring last landed on the bottom (settle-grace bookkeeping).
    spring_settled_at: Option<Instant>,
    /// A doc commit / wake happened before layout measured it — run at least
    /// one spring tick even though the pre-layout distance still reads 0.
    spring_kick: bool,
    /// One `on_next_frame` callback in flight at most.
    spring_scheduled: bool,
    scroll_anim: Option<Task<()>>,
    /// Last pointer sample while markdown selection owns a left-button drag.
    selection_drag_position: Option<Point<Pixels>>,
    selection_focus: gpui::FocusHandle,
    annotation: Option<annotation::SelectionAnnotation>,
    /// One-shot timer rescheduled only while the pointer remains in an edge
    /// zone. Dropping it on mouse-up stops all selection scroll work.
    selection_scroll_task: Option<Task<()>>,
    /// MessageRail width gate (set by the shell from the container width).
    rail_enabled: bool,
    /// Height of the shell's composer/status/terminal stack overlaying the
    /// transcript's bottom (measured last frame): the last row pads past it
    /// so pinned content rests above the glass chrome it scrolls under.
    bottom_clearance: f32,
    /// Main conversations scroll under the window titlebar, unlike embedded panes.
    under_titlebar: bool,
    /// Only a floating composer overlaps the bottom of the transcript.
    chrome_fade_bottom: Option<f32>,
    /// The rail's outline list (see `crate::rail`).
    outline_menu: crate::rail::OutlineMenu,
    /// `(row id, entry id)` under the pointer — reveals the entry's timestamp
    /// strip (zuse chat-view.tsx `group-hover`; the rows report hover
    /// themselves). Keyed by ROW so a row→row move within one entry can't
    /// clear the reveal when the old row's leave event arrives after the new
    /// row's enter (enter/leave order across rows is not guaranteed).
    hovered_entry: Option<(SharedString, SharedString)>,
    /// Code block showing "Copied" feedback: `(row id, block ix)`, cleared by
    /// the companion task after ~1.2s.
    copied_code: Option<(SharedString, usize)>,
    copied_clear: Option<Task<()>>,
    /// Per-visible-fence horizontal offsets and scrollbar hover/drag state.
    /// Keys use the transcript's stable row identity, so streaming → settled
    /// rerenders keep their local scroll position without leaking state for
    /// blocks no longer present in the selected chat.
    code_fences: HashMap<SharedString, render::CodeFenceRuntime>,
    /// Entry whose hover action is showing transient copied-check feedback.
    copied_message: Option<SharedString>,
    copied_message_clear: Option<Task<()>>,
    /// Transcript attachment being viewed full-size (click a user thumbnail).
    attachment_preview: Option<crate::attachments::PreviewImage>,
    sent_pdf: Option<SentPdfPreview>,
    sent_pdf_generation: u64,
    sent_pdf_opening: bool,
    /// Retain only the most recently loaded PDF to avoid fetching it twice.
    recent_pdf: Option<RecentPdf>,
    /// Focused while the lightbox is open so Escape reaches it.
    attachment_preview_focus: gpui::FocusHandle,
    attachment_preview_return_focus: Option<gpui::FocusHandle>,
    /// The images the lightbox can step through (a message's attachments),
    /// and which one it shows. Empty for a single-image preview.
    attachment_gallery: Vec<GalleryEntry>,
    attachment_gallery_index: usize,
    gallery_swipe: Rc<std::cell::Cell<crate::image_viewer::Swipe>>,
    /// A gallery was opened and waits for its first image to load.
    gallery_opening: bool,
    /// Opened in a tab if the opening gallery's first image cannot be read
    /// (a linked file that moved, or a machine that went offline).
    /// The path and the chat session that linked it, so the tab opens
    /// through that chat even if the transcript moved on meanwhile.
    gallery_failure_fallback: Option<(String, Option<String>)>,
    /// Mermaid fences drawn as diagrams in settled Markdown blocks. Each
    /// row's media handler requests its fences while laying out, so only
    /// painted diagrams are rendered (see [`MermaidCache`]).
    diagrams: Rc<RefCell<MermaidCache>>,
    /// The media handler over `diagrams`, built once and shared by every row.
    diagram_media: Option<render::MediaUi>,
    /// The single serialized diagram render loop, while requests remain.
    diagram_worker: Option<Task<()>>,
    /// Prepared diagram shown in the lightbox: its natural size frames the
    /// enlarged raster, which is released when the lightbox closes.
    diagram_zoom: Option<crate::image_media::MediaImage>,
    /// Expanded tool chips' image previews; freed shortly after collapse.
    tool_images: crate::tool_images::ToolImages,
    /// Right-click menu over any transcript image (Copy path / Copy image).
    image_menu: crate::popover::Popup<ImageMenu>,
    image_menu_focus: gpui::FocusHandle,
    /// A reply's Fork menu, anchored to its footer button.
    fork_menu: crate::popover::Popup<ForkMenu>,
    reaction_menu: Option<SharedString>,
    saving_reactions: HashSet<String>,
    fork_menu_focus: gpui::FocusHandle,
    image_copy: Option<Task<()>>,
    /// In-flight ReadAttachmentChunk loads, keyed by device, path and validation
    /// policy; results land in the global attachment cache.
    attachment_loads: HashMap<crate::attachments::AttachmentKey, Task<()>>,
    // Content IDs survive the staged → uploaded path rewrite. None records
    // unsupported formats so we fall back to GPUI without retrying every frame.
    strip_images: HashMap<u64, Option<Arc<gpui::RenderImage>>>,
    strip_decodes: HashMap<u64, Task<()>>,
    strip_paths: HashMap<String, u64>,
    /// Whether a computer was attached at the last state change; files wait
    /// for one and load when it attaches.
    engine_attached: bool,
    /// Inline `show_visual` visuals, keyed by row id.
    visuals: HashMap<SharedString, Entity<crate::visuals::VisualFrame>>,
    html_visuals: HashMap<SharedString, Entity<crate::html_visual::HtmlVisual>>,
    mcp_apps: mcp_apps::McpApps,
    /// Native embedded pages stay hidden and uncreated while a stage covers
    /// this transcript even though it remains mounted.
    embedded_pages_hidden: bool,
    /// Inline `show_ui` blocks, keyed by row id.
    ui_blocks: HashMap<SharedString, Entity<zuse_viewport::ui_block::UiBlockView>>,
    /// Follows the app's plugins once a block shows live plugin cards.
    plugin_watch: Option<Subscription>,
    /// Follows setup chats' image proposals once a card shows one.
    machine_setup_watch: Option<Subscription>,
    /// Live pull request cards by row id, like [`Self::visuals`].
    pull_request_cards: HashMap<SharedString, Entity<crate::pull_request_card::PullRequestCard>>,
    /// Scheduled retry wake-ups for errored sources (the 2s→15s ladder).
    attachment_retries: HashMap<(String, String), Task<()>>,
    /// Sidecar blob fetches keyed by doc ref (`chatId/partId[.diff]`,
    /// chat2-sync A3). `Ready` holds the UPGRADED detail, built once on
    /// arrival — render swaps it in per chip; rows never rebuild for it.
    /// Deliberately NOT cleared on chat switch: refs are chat-qualified and a
    /// fetched blob stays valid.
    blob_details: HashMap<SharedString, BlobFetch>,
    /// Monotonic fetch order per blob ref: when a tool has BOTH a diff and
    /// an output blob fetched, the chip shows the one requested most
    /// recently (click "Show full output" after a diff → see the output).
    blob_fetch_order: HashMap<SharedString, u64>,
    blob_fetch_counter: u64,
    _observe: Subscription,
    _text_changes: Subscription,
}

/// One sidecar blob fetch's lifecycle.
enum BlobFetch {
    Loading(#[allow(dead_code)] Task<()>),
    /// Failed with the affordance re-armed as a retry.
    Failed,
    Ready(Arc<ToolDetail>),
}

/// Shell-facing events (the transcript itself hosts no surfaces).
#[derive(Debug, Clone)]
pub enum TranscriptEvent {
    LoadEarlierHistory,
    /// Staged alongside other context in the composer that owns this transcript.
    StageContext(crate::context_items::ContextItem),
    /// A spawn chip's "Open subagent" affordance: open the subagent's
    /// transcript as a right-pane tab. `chat_id` is the doc the chip lives
    /// in (the frozen blob is keyed `{chat_id}/{doc_id}`); `frozen` means
    /// the subagent finished — try the blob before watching the doc.
    OpenSubagent {
        chat_id: String,
        doc_id: String,
        title: String,
        frozen: bool,
    },
    /// A Zuse MCP child-chat spawn chip: open that child chat in the right pane.
    OpenChildChat {
        chat_id: String,
    },
    /// A thread's report in an Intern's chat: open that thread beside the
    /// chat, as a subagent opens.
    OpenInternThread {
        thread: String,
        title: String,
    },
    /// A "Created automation" row: open that automation on the Intern's
    /// page, where it is reviewed and turned on.
    OpenInternAutomation {
        automation_id: String,
    },
    /// A workflow board's agent row: open that agent in the right pane.
    /// `row_id` names the board row in the emitting transcript.
    OpenWorkflowAgent {
        row_id: SharedString,
        agent_index: u32,
        title: String,
    },
    /// An assistant message's Fork menu: branch `chat_id` into `target`.
    /// The engine copies the conversation through its latest completed
    /// response (it has no per-message fork point).
    ForkChat {
        chat_id: String,
        target: ForkTarget,
    },
    /// The find bar closed; focus returns to the composer.
    FindClosed,
    /// A UI block's form or follow-up: send `text` as the user's next
    /// message through this transcript's composer, then report back with
    /// [`Transcript::ui_block_reply_sent`].
    SendUiBlockReply {
        row_id: SharedString,
        text: String,
    },
    /// A plugin card's button (connect, manage, browse, sign in).
    UiBlockPlugin(zuse_viewport::ui_block::PluginAction),
    /// The refused note's click: the draft the message went back to takes
    /// focus.
    FocusRefusedDraft,
    /// The pencil under a message you sent: go back to just before it.
    EditFromHere(String),
    /// Retry under a sent message that ended badly: run it again.
    RetryMessage(String),
    /// Dismiss there.
    DismissMessage(String),
    /// Copy diagnostics there.
    DiagnoseMessage(String),
}

/// Where a reply's Fork menu sends the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForkTarget {
    /// A new conversation tab in this thread, in the same checkout.
    Conversation,
    /// A thread of its own, in a fresh worktree where the project has git.
    Thread,
}

impl ForkTarget {
    /// Local chat fork rows, in order: label and tooltip.
    pub(crate) const LOCAL_MENU: [(ForkTarget, &'static str, &'static str); 2] = [
        (
            ForkTarget::Conversation,
            "Fork in same worktree",
            "Continue from here in a new tab on these same files",
        ),
        (
            ForkTarget::Thread,
            "Fork in new worktree",
            "Continue from here in a new thread with its own isolated worktree",
        ),
    ];

    /// Cloud machine fork rows, in order: label and tooltip.
    pub(crate) const CLOUD_MENU: [(ForkTarget, &'static str, &'static str); 2] = [
        (
            ForkTarget::Conversation,
            "Fork in same machine",
            "Continue from here in a new tab inside this cloud machine",
        ),
        (
            ForkTarget::Thread,
            "Fork in new machine",
            "Continue from here in a fresh cloud machine",
        ),
    ];

    pub(crate) fn menu(is_cloud: bool) -> [(ForkTarget, &'static str, &'static str); 2] {
        if is_cloud {
            Self::CLOUD_MENU
        } else {
            Self::LOCAL_MENU
        }
    }
}

/// The open Fork menu: the reply it hangs off and the keyboard highlight.
struct ForkMenu {
    entry_id: SharedString,
    chat_id: String,
    active: Option<usize>,
}

impl gpui::EventEmitter<TranscriptEvent> for Transcript {}

impl Transcript {
    pub(crate) fn set_workspace_link_handler(&mut self, handler: render::LinkUi) {
        self.workspace_link = Some(handler);
    }

    pub(crate) fn link_ui(&mut self, cx: &mut Context<Self>) -> Option<render::LinkUi> {
        let source = self
            .workspace_link
            .as_ref()
            .and_then(|link| link.source_session.clone())
            .or_else(|| self.chat_id.clone())?;
        self.link_ui_for(&SharedString::from(source), cx)
    }

    /// The workspace-link handler bound to `source_chat_id`: the linking
    /// chat's own checkout resolves first, then its parent's and this
    /// device's project roots, and the roots come along for the trailing
    /// open glyph and the file menu.
    fn link_ui_for(
        &mut self,
        source_chat_id: &SharedString,
        cx: &mut Context<Self>,
    ) -> Option<render::LinkUi> {
        let roots = self.file_link_roots(source_chat_id, cx);
        let source_local = self.state.read(cx).chat_is_local(source_chat_id);
        let owner = cx.weak_entity();
        self.workspace_link.clone().map(|mut link| {
            link.source_session = Some(source_chat_id.to_string());
            link.source_local = source_local;
            link.file_roots = Some(roots);
            // Links to files on the chat's machine are read from that machine:
            // images open in the viewer here, everything else falls through to
            // the shell's file preview. Web links pass straight through.
            let probe = link.clone();
            let inner = link.handler.clone();
            link.handler = Rc::new(move |activation, window, cx| {
                if let Some(file) = linked_file(&probe, activation)
                    && owner
                        .update(cx, |this, cx| {
                            this.open_linked_file(
                                file,
                                activation.source_session.clone(),
                                window,
                                cx,
                            )
                        })
                        .unwrap_or(false)
                {
                    return render::LinkOutcome::Internal;
                }
                inner(activation, window, cx)
            });
            link
        })
    }

    /// Open a file link the transcript can serve itself. `false` hands the
    /// link on to the shell, which opens it in a tab. A cloud chat whose
    /// computer is asleep always takes the tab: it opens at once with a
    /// waking state, wakes the computer, and shows the file once it is up.
    fn open_linked_file(
        &mut self,
        file: LinkedFile,
        source_session: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.read(cx).cloud_computer_asleep() {
            return false;
        }
        match file {
            LinkedFile::Image { path, chat } => {
                self.open_linked_image(path, chat.as_deref(), source_session, window, cx)
            }
            LinkedFile::Other(_) => false,
        }
    }

    /// The one machine a linked file is read from: the device of `chat`
    /// (the chat owning the file's checkout), else the linking chat's. No
    /// fallback to this desktop — a same-named local file must never stand
    /// in for the chat's. A chat row not synced yet falls back to the
    /// engine's own device, which is the chat's for a cloud computer.
    fn linked_file_device(&self, chat: Option<&str>, cx: &gpui::App) -> Option<String> {
        let state = self.state.read(cx);
        let row = match chat {
            Some(id) => state.chats.iter().find(|row| row.id == id),
            // An override (subagent) transcript has no chat row of its own.
            None if self.doc_override.is_some() => return None,
            None => state.selected_chat_row(),
        };
        row.map(|row| row.device_id.clone())
            .or_else(|| state.local_device_id.clone())
    }

    /// An inline Markdown image's file: resolved through the chat's roots
    /// like a link, so a relative source joins the checkout that owns it.
    /// A source no root resolves is read as written from the chat's machine.
    fn inline_image_file(&mut self, source: &str, cx: &mut Context<Self>) -> LinkedFile {
        let activation = render::LinkActivation {
            target: render::LinkTarget::new("", source),
            action: render::LinkAction::Primary,
            source_session: None,
        };
        match self
            .link_ui(cx)
            .and_then(|link| linked_file(&link, &activation))
        {
            Some(LinkedFile::Image { path, chat }) => LinkedFile::Image { path, chat },
            Some(LinkedFile::Other(path)) => LinkedFile::Image { path, chat: None },
            None => LinkedFile::Image {
                path: source.to_owned(),
                chat: None,
            },
        }
    }

    /// Show an image the chat linked to, read from the chat's own machine —
    /// never from this desktop's disk unless the chat runs here. An image
    /// that cannot be read opens in a tab instead, which explains why and
    /// offers a retry, so the click never ends in a dead end.
    fn open_linked_image(
        &mut self,
        path: String,
        chat: Option<&str>,
        source_session: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(device) = self.linked_file_device(chat, cx) else {
            return false;
        };
        let devices = vec![device];
        self.open_gallery_with_fallback(
            vec![GalleryEntry {
                source: Some((devices, path.clone())),
                preview: None,
            }],
            0,
            Some((path, source_session)),
            window,
            cx,
        );
        true
    }

    /// The chat session this transcript's links come from.
    fn link_source_session(&self) -> Option<String> {
        self.workspace_link
            .as_ref()
            .and_then(|link| link.source_session.clone())
            .or_else(|| self.chat_id.as_ref().map(|chat| chat.to_string()))
    }

    /// Hand a file on to the shell's tab, as an unhandled link would be:
    /// the tab reads it from the chat's machine (waking a sleeping cloud
    /// computer first) and shows any failure inline with a retry. Deferred,
    /// because the shell's handler may reach back into this transcript.
    fn open_in_file_tab(
        &mut self,
        path: String,
        source_session: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(link) = self.workspace_link.clone() else {
            return;
        };
        let source_session = source_session.or_else(|| self.link_source_session());
        // The path is already resolved; escape it so the link resolver's one
        // decode restores it exactly (a literal `%20` or `#` stays as is).
        let target = crate::workspace_links::percent_encode_path(&path);
        let activation = render::LinkActivation {
            target: render::LinkTarget::new(file_badge_name(&path), target.as_str()),
            action: render::LinkAction::Primary,
            source_session,
        };
        window.defer(cx, move |window, cx| {
            let _ = (link.handler)(&activation, window, cx);
        });
    }

    /// The ordered checkouts a file link from `chat_id` may open against:
    /// the chat's own, its parent's, then this device's project roots. The
    /// memo keeps row rendering from rebuilding them every frame; a state
    /// change that can move a root clears it.
    fn file_link_roots(
        &mut self,
        chat_id: &SharedString,
        cx: &gpui::App,
    ) -> Rc<Vec<crate::workspace_links::FileLinkRoot>> {
        let state = self.state.read(cx);
        let (revision, memo) = &mut self.file_link_roots;
        if *revision != state.link_roots_revision {
            *revision = state.link_roots_revision;
            memo.clear();
        }
        memo.entry(chat_id.clone())
            .or_insert_with(|| Rc::new(state.file_link_roots(chat_id)))
            .clone()
    }

    /// The row's text with every inline code span that names an existing
    /// file rewritten into the Markdown link it stands for (see
    /// [`crate::markdown::inline_code_links`]). The walk is memoized per part
    /// and link-roots revision; a revision change also drops the flatten
    /// cache, whose entries were shaped with the previous roots' styling.
    fn inline_code_tree(
        &mut self,
        tree: &Arc<BlockTree>,
        ui: Option<&render::LinkUi>,
        cx: &gpui::App,
    ) -> Arc<BlockTree> {
        let Some(ui) = ui else {
            return tree.clone();
        };
        let Some(roots) = ui.file_roots.as_deref() else {
            return tree.clone();
        };
        let revision = self.state.read(cx).link_roots_revision;
        if self.inline_code_links.set_revision(revision) {
            self.render_cache.borrow_mut().clear();
        }
        self.inline_code_links
            .linked_tree(tree, roots, ui.source_local)
    }

    /// File badges on tool chips open through the same workspace-link route
    /// as Markdown file links, so only chats with a link handler get
    /// clickable badges.
    fn tool_file_opener(&mut self, cx: &mut Context<Self>) -> Option<ToolFileOpener> {
        self.link_ui(cx).map(|link| ToolFileOpener { link })
    }

    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        Self::build(state, None, true, cx)
    }

    /// Shared by local, remote and cloud chats in the main conversation area.
    pub(crate) fn primary(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut transcript = Self::new(state, cx);
        transcript.under_titlebar = true;
        transcript
    }

    /// Hide (or restore) embedded HTML visuals and MCP apps while a full-pane
    /// stage covers this transcript. Existing pages stay alive as `Hidden` and
    /// no new `Live` pages are created while covered.
    pub(crate) fn set_embedded_pages_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.embedded_pages_hidden == hidden {
            return;
        }
        self.embedded_pages_hidden = hidden;
        for frame in self.html_visuals.values() {
            frame.update(cx, |frame, cx| frame.set_hidden(hidden, cx));
        }
        self.mcp_apps.set_hidden(hidden, cx);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn embedded_pages_count(&self) -> (usize, usize) {
        (self.html_visuals.len(), self.mcp_apps.len())
    }

    #[cfg(test)]
    pub(crate) fn embedded_pages_hidden(&self) -> bool {
        self.embedded_pages_hidden
    }

    #[cfg(test)]
    pub(crate) fn seed_html_visual_for_test(
        &mut self,
        row_id: &str,
        path: &str,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.clone();
        let frame = cx.new(|cx| {
            crate::html_visual::HtmlVisual::new(path.to_owned(), "chat-1".into(), state, cx)
        });
        self.html_visuals.insert(row_id.to_owned().into(), frame);
    }

    /// Let go of the embedded pages: the chat is off screen.
    pub(crate) fn release_embedded_pages(&mut self, cx: &mut Context<Self>) {
        for (_, frame) in self.html_visuals.drain() {
            frame.update(cx, |frame, cx| frame.close(cx));
        }
        self.mcp_apps.clear(cx);
    }

    /// A read-only transcript over one SUBAGENT doc (right-pane tab). The
    /// caller starts the feed (`watch_subagent_doc` or the frozen snapshot);
    /// this instance only renders whatever lands under `doc_id`. `follow` =
    /// the doc is live: engage the end-follow pin from the start. Either
    /// way the tab OPENS at the latest content — a frozen transcript lands
    /// at the end once, unpinned, and free-scrolls from there.
    pub fn for_doc(
        state: Entity<AppState>,
        doc_id: String,
        follow: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(state, Some(doc_id), follow, cx)
    }

    fn build(
        state: Entity<AppState>,
        doc_override: Option<String>,
        follow: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        // FollowMode stays Normal: the tail pin is ours (a per-frame spring),
        // not the list's per-layout hard snap.
        //
        // Override instances align TOP: a subagent transcript reads like a
        // fresh notes page — entries anchored at the top, streaming growing
        // into the empty space below, never rising from the pane's bottom.
        // Top alignment gets that structurally (a short list rests at the
        // top with no reservation pad), and the PIN machinery still runs on
        // top of it for end-follow: the spring is purely distance-based, and
        // the glue trap it was built around is Bottom-only — layout
        // materializes a Top list's past-end offset to a CONCRETE position
        // every frame (gpui list.rs: only `Bottom` re-glues to the `None`
        // sentinel), so a parked spring can't re-glue and hard-track growth.
        let alignment = if doc_override.is_some() {
            ListAlignment::Top
        } else {
            ListAlignment::Bottom
        };
        let list = ListState::new(0, alignment, px(OVERDRAW_PX));
        let weak = cx.weak_entity();
        list.set_scroll_handler(move |_: &ListScrollEvent, _window, cx| {
            weak.update(cx, |this: &mut Transcript, cx| this.handle_scroll(cx))
                .ok();
        });
        let observe = cx.observe(&state, |this: &mut Self, state, cx| {
            // Files waiting for the computer load once it attaches.
            let attached = state.read(cx).engine().is_some();
            if attached != this.engine_attached {
                this.engine_attached = attached;
                cx.notify();
            }
            this.sync(cx)
        });
        cx.on_release(|this: &mut Self, cx| {
            this.close_diagram_zoom(cx);
            crate::image_media::release_media(this.diagrams.borrow_mut().drain(), cx);
            this.tool_images.clear(cx);
            this.clear_strip_images(cx);
        })
        .detach();
        let text_changes = cx.subscribe(
            &state,
            |this: &mut Self, state, event: &crate::state::TranscriptTextChanged, cx| {
                let doc_id = this
                    .doc_override
                    .as_deref()
                    .or_else(|| state.read(cx).selected_chat.as_deref());
                if doc_id == Some(event.doc_id.as_str()) {
                    this.sync(cx);
                }
            },
        );
        // The rail is sized for the conversation column; a narrow right-pane
        // tab has no width gate driving it, so override instances skip it.
        let rail_enabled = doc_override.is_none();
        // `follow` is the initial pin: the primary transcript always opens
        // pinned; an override instance pins only while its doc is LIVE (a
        // frozen transcript reads top-down, free-scrolling). Short content
        // is at-end by definition (distance 0), so the pin is invisible
        // until streaming overflows the pane — then it follows, releases on
        // wheel-up, and resticks/jumps exactly like the main transcript.
        let pinned = follow;
        let mut this = Self {
            state,
            list,
            row_model: RowModel::default(),
            last_source: None,
            // Pre-set so `sync` never sees an attach edge — an override
            // instance must not reset (or re-pin) on selection changes.
            chat_id: doc_override.clone(),
            retain_on_deselect: false,
            land_end_pending: doc_override.is_some() && !follow,
            doc_live: doc_override.is_some() && follow,
            turn_source: None,
            message_notes: HashMap::new(),
            last_line: Line::None,
            last_notice: None,
            doc_override,
            saved_viewports: SavedViewportCache::default(),
            history_loader: None,
            history_loading: false,
            saved_history: None,
            history_auto_from: None,
            pending_viewport: None,
            viewport_generation: 0,
            viewport_finalize_pending: false,
            viewport_finalize_scheduled: false,
            viewport_layout_revision: 0,
            folds: HashMap::new(),
            tool_group_bodies: HashMap::new(),
            workflow_boards: HashMap::new(),
            tool_details: HashMap::new(),
            bulk_tool_details: None,
            find: None,
            landing: None,
            user_folds: HashMap::new(),
            intern_prompts_open: HashSet::new(),
            user_heights: HashMap::new(),
            user_markdown: HashMap::new(),
            user_hold_task: None,
            user_hold_token: 0,
            user_collapse_scroll: None,
            user_collapse_scroll_scheduled: false,
            veils: HashMap::new(),
            entrances: entrance::Entrances::default(),
            render_cache: Rc::new(RefCell::new(RenderCache::default())),
            workspace_link: None,
            file_link_roots: Default::default(),
            inline_code_links: Default::default(),
            rendered_rows: HashSet::new(),
            recent_cache_order: VecDeque::new(),
            recent_cache_set: HashSet::new(),
            rows_generation: 0,
            typography_generation: crate::typography::generation(cx),
            content_width: crate::settings::transcript_width(cx),
            #[cfg(feature = "browser-fixture")]
            fixture_open_groups: false,
            code_fences_generation: crate::settings::code_fences_generation(cx),
            split_diffs: crate::settings::split_diffs(cx),
            compact_mode: crate::settings::transcript_compact_mode(cx),
            compact_last_elapsed: HashMap::new(),
            compact_fold_heights: HashMap::new(),
            compact_fold_settle: None,
            highlights: HighlightStore::default(),
            show_jump_button: false,
            last_scroll_distance: 0.0,
            pinned,
            own_turn: None,
            pending_queued_turns: PendingQueuedTurns::default(),
            own_turn_follows_first: false,
            own_turn_kick: false,
            own_turn_scheduled: false,
            own_turn_last_tick: None,
            spring: StickSpring::new(),
            spring_last_tick: None,
            spring_settled_at: None,
            spring_kick: false,
            spring_scheduled: false,
            scroll_anim: None,
            selection_drag_position: None,
            selection_focus: cx.focus_handle(),
            annotation: None,
            selection_scroll_task: None,
            rail_enabled,
            bottom_clearance: 0.0,
            under_titlebar: false,
            chrome_fade_bottom: None,
            outline_menu: crate::rail::OutlineMenu::new(cx),
            hovered_entry: None,
            copied_code: None,
            copied_clear: None,
            code_fences: HashMap::new(),
            copied_message: None,
            copied_message_clear: None,
            attachment_preview: None,
            sent_pdf: None,
            sent_pdf_generation: 0,
            sent_pdf_opening: false,
            recent_pdf: None,
            attachment_preview_focus: cx.focus_handle(),
            attachment_preview_return_focus: None,
            attachment_gallery: Vec::new(),
            attachment_gallery_index: 0,
            gallery_swipe: Rc::default(),
            gallery_opening: false,
            gallery_failure_fallback: None,
            diagrams: Rc::default(),
            diagram_media: None,
            diagram_worker: None,
            diagram_zoom: None,
            tool_images: Default::default(),
            image_menu: Default::default(),
            image_menu_focus: cx.focus_handle(),
            fork_menu: Default::default(),
            reaction_menu: None,
            saving_reactions: HashSet::new(),
            fork_menu_focus: cx.focus_handle(),
            image_copy: None,
            attachment_loads: HashMap::new(),
            strip_images: HashMap::new(),
            strip_decodes: HashMap::new(),
            strip_paths: HashMap::new(),
            engine_attached: false,
            visuals: HashMap::new(),
            html_visuals: HashMap::new(),
            mcp_apps: Default::default(),
            embedded_pages_hidden: false,
            ui_blocks: HashMap::new(),
            plugin_watch: None,
            machine_setup_watch: None,
            pull_request_cards: HashMap::new(),
            attachment_retries: HashMap::new(),
            blob_details: HashMap::new(),
            blob_fetch_order: HashMap::new(),
            blob_fetch_counter: 0,
            _observe: observe,
            _text_changes: text_changes,
        };
        this.sync(cx);
        // gpui activates the observer above at the end of this effect
        // cycle, after any notify of `state` already queued in it: a
        // transcript made while its state changes (another computer's
        // conversation opened as its state is made and its chat selected)
        // would miss that change, and a quiet state (a cloud computer still
        // starting) sends no other. Read it once more once the observer is
        // live, so a new Intern's chat shows its thinking row at once.
        // (ZAP-30)
        let this_view = cx.weak_entity();
        cx.defer(move |cx| {
            this_view.update(cx, |this, cx| this.sync(cx)).ok();
        });
        this
    }

    // ---- rail plumbing (rendering lives in crate::rail) ----

    /// Review fixture: show `entry_id`'s hover footer (timestamp, copy,
    /// fork) as if the pointer rested on it.
    #[cfg(feature = "browser-fixture")]
    pub fn fixture_hover_entry(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        self.hovered_entry = Some((entry_id.to_owned().into(), entry_id.to_owned().into()));
        self.fixture_open_groups = true;
        cx.notify();
    }

    /// Open the Fork menu on `entry_id`'s footer (it shows while hovered).
    #[cfg(feature = "browser-fixture")]
    pub fn fixture_fork_menu(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        let Some(chat_id) = self.chat_id.clone() else {
            return;
        };
        self.fixture_hover_entry(entry_id, cx);
        self.fork_menu.open(ForkMenu {
            entry_id: entry_id.to_owned().into(),
            chat_id,
            active: Some(0),
        });
        cx.notify();
    }

    /// Read the chat's turn activity from `source` instead of the app state
    /// alone (a cloud conversation's); `None` from it falls back.
    pub(crate) fn set_turn_source(
        &mut self,
        source: impl Fn(&gpui::App) -> Option<TurnActivity> + 'static,
    ) {
        self.turn_source = Some(Rc::new(source));
    }

    /// The working line under the last message, for this transcript's chat
    /// or the subagent doc it follows.
    fn working_line(&self, cx: &gpui::App) -> Line {
        if let Some(doc_id) = &self.doc_override {
            // A subagent doc has no Session row: the chat's activity would
            // read the PARENT chat's live state into this tab. Liveness rides
            // the doc itself instead: the sink's assistant entry streams
            // until the subagent settles (run teardown finalizes abandoned
            // sinks), and a trailing USER entry is a steer still awaiting its
            // reply segment. Frozen snapshots never spin, whatever they claim.
            if !self.doc_live {
                return Line::None;
            }
            let state = self.state.read(cx);
            let last = state.sub_transcript(doc_id).last();
            // An Intern's thread on a computer that never started: its task
            // is a trailing user entry nobody will answer.
            if last.is_some_and(|last| last.role == MessageRole::User)
                && let Some(why) = state.start_refused(cx)
            {
                return Line::NotStarted(why);
            }
            return last
                .filter(|last| {
                    last.status == Some(MessageStatus::Streaming) || last.role == MessageRole::User
                })
                .map_or(Line::None, |last| Line::Working {
                    since: chrono::DateTime::from_timestamp_millis(last.created_at),
                    notice: None,
                });
        }
        let Some(chat_id) = self.chat_id.as_deref() else {
            return Line::None;
        };
        self.turn_source
            .as_ref()
            .and_then(|source| source(cx))
            .unwrap_or_else(|| {
                TurnActivity::local(self.state.read(cx), chat_id, chrono::Utc::now())
            })
            .line
    }

    pub fn set_rail_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.rail_enabled != enabled {
            self.rail_enabled = enabled;
            cx.notify();
        }
    }

    pub(crate) fn rail_enabled(&self) -> bool {
        self.rail_enabled
    }

    /// Match the primary scrolling layer's fade to the shell's measured chrome.
    pub(crate) fn set_chrome_fade_bottom(&mut self, band: f32, cx: &mut Context<Self>) {
        if self.chrome_fade_bottom != Some(band) {
            self.chrome_fade_bottom = Some(band);
            cx.notify();
        }
    }

    /// Shell-driven: the measured height of the bottom chrome stack the
    /// transcript scrolls under. Sub-pixel jitter is ignored so steady-state
    /// frames don't re-notify.
    pub fn set_bottom_clearance(&mut self, height: f32, cx: &mut Context<Self>) {
        if (self.bottom_clearance - height).abs() > 0.5 {
            self.bottom_clearance = height;
            // The last row carries the clearance as its bottom pad: measure it
            // again whenever the stack under the transcript changes (a question
            // card opening, a banner), or its content stays behind the card
            // (2026-12-21, a team Intern's newest message drawn under its
            // question card). A transcript at the bottom stays there.
            self.remeasure_last_row();
            if self.own_turn.is_some() {
                self.own_turn_kick = true;
            } else if self.pinned {
                self.list.scroll_to_end();
            }
            cx.notify();
        }
    }

    pub(crate) fn outline_menu(&self) -> &crate::rail::OutlineMenu {
        &self.outline_menu
    }

    pub(crate) fn outline_menu_mut(&mut self) -> &mut crate::rail::OutlineMenu {
        &mut self.outline_menu
    }

    pub(crate) fn rows(&self) -> &[Row] {
        self.row_model.rows()
    }

    pub(crate) fn rows_generation(&self) -> u64 {
        self.rows_generation
    }

    pub(crate) fn list_state(&self) -> &ListState {
        &self.list
    }

    /// Snapshot the outgoing primary chat before its rows and ListState are
    /// reset. Empty rows never overwrite an older snapshot: during a rapid
    /// A→B→A switch, B's replay may not have arrived before leaving it again.
    fn remember_current_viewport(&mut self) {
        // Rows can already contain optimistic echoes while an older snapshot
        // is still waiting for the authoritative replay. Leaving again in
        // that window must preserve the older snapshot, not replace it with
        // the partial echo-only viewport.
        if self.pending_viewport.is_some() {
            return;
        }
        let Some(chat_id) = self.chat_id.clone() else {
            return;
        };
        let distance_from_bottom = if self.pinned {
            0.0
        } else {
            self.distance_from_bottom()
        };
        let Some(viewport) = SavedViewport::capture(
            &self.row_model.rows(),
            self.list.logical_scroll_top(),
            self.pinned,
            distance_from_bottom,
            self.own_turn.as_ref(),
        ) else {
            return;
        };
        self.saved_viewports.insert(chat_id, viewport);
    }

    /// Restore an exact optimistic row while replay is pending, enable stable
    /// fallbacks only after a populated reset, and retire snapshots proven
    /// absent by an empty reset. `scroll_to` remains valid while the virtual
    /// list measures restored rows on the following layout pass.
    fn restore_pending_viewport(&mut self, replay: TranscriptReplayState) -> bool {
        if self.pending_viewport.is_none() {
            return false;
        }
        if !self.row_model.rows().is_empty()
            && let Some(restored) = self
                .pending_viewport
                .as_ref()
                .and_then(|saved| saved.resolve(&self.row_model.rows(), replay.allows_fallback()))
        {
            self.pending_viewport = None;
            self.list.scroll_to(restored.offset);
            self.own_turn = restored.own_turn;
            self.own_turn_kick = self.own_turn.is_some();
            self.own_turn_last_tick = None;
            if self.own_turn.is_some() {
                // Replay readiness can change while echo rows stay identical,
                // so the no-diff path may install a runway without splicing.
                self.remeasure_last_row();
            }
            self.last_scroll_distance = restored.distance_from_bottom;
            self.show_jump_button = restored.distance_from_bottom > SCROLL_BUTTON_THRESHOLD_PX;
            self.viewport_finalize_pending = true;
            return true;
        }

        if !replay.authoritative_empty() {
            return false;
        }
        // The reset's document rows, not the combined rows, define
        // authoritative emptiness. A matching optimistic row above remains
        // valid, but an unrelated echo must never become an index fallback
        // for old history.
        self.discard_pending_viewport();
        if self.own_turn.is_none() {
            self.pinned = true;
            self.last_scroll_distance = 0.0;
            self.show_jump_button = false;
            self.list.scroll_to_end();
        }
        true
    }

    /// Explicit user/navigation intent supersedes a replay-delayed restore.
    /// Replace its cache entry with tail-follow until current rows can be
    /// snapshotted normally on the next chat switch.
    pub(crate) fn discard_pending_viewport(&mut self) {
        if self.pending_viewport.take().is_some()
            && let Some(chat_id) = self.chat_id.clone()
        {
            self.saved_viewports
                .insert(chat_id, SavedViewport::FollowTail);
        }
    }

    /// What of the conversation is in view, on the window.
    #[cfg(all(test, feature = "release-gate"))]
    pub(crate) fn gate_viewport(&self) -> Bounds<Pixels> {
        self.list.viewport_bounds()
    }

    pub(crate) fn state_entity(&self) -> &Entity<AppState> {
        &self.state
    }

    /// Hand viewport ownership to explicit rail/navigation input before its
    /// reduced-motion or animated branch moves the list.
    pub(crate) fn begin_scroll_navigation(&mut self) {
        self.discard_pending_viewport();
        self.cancel_user_hold();
        self.user_collapse_scroll = None;
        self.stop_automatic_scrolling();
    }

    fn stop_automatic_scrolling(&mut self) {
        // Navigation and selection within the session release the hold but keep the
        // runway (user spec: only leaving and revisiting the session clears
        // it) — scrolling back down re-arms the hold like any restick.
        self.release_own_turn_hold();
        self.pinned = false;
        self.spring.reset();
        self.spring_last_tick = None;
        self.spring_settled_at = None;
        self.spring_kick = false;
        self.scroll_anim = None;
    }

    /// Store the animation after [`Self::begin_scroll_navigation`].
    pub(crate) fn set_scroll_task(&mut self, task: Task<()>) {
        self.scroll_anim = Some(task);
    }

    /// Give the viewport to the user/navigation without dropping the
    /// reservation: the pad stays, the hold stands down until a restick.
    fn release_own_turn_hold(&mut self) {
        if let Some(anchor) = self.own_turn.as_mut() {
            anchor.held = false;
        }
        self.own_turn_last_tick = None;
    }

    fn remeasure_last_row(&mut self) {
        if let Some(last) = self.row_model.rows().len().checked_sub(1) {
            self.list.remeasure_items(last..last + 1);
            self.viewport_layout_revision = self.viewport_layout_revision.wrapping_add(1);
        }
    }

    /// Space above a row's content: its top gap plus the earlier-history
    /// strip when it carries one. Moving the strip or the first-row gap
    /// between rows changes this, never the content's own height.
    fn row_lead(&self, ix: usize) -> f32 {
        let Some(row) = self.row_model.rows().get(ix) else {
            return 0.0;
        };
        let strip = if self.history_loader.as_ref() == Some(&row.id) {
            HISTORY_LOADER_HEIGHT
        } else {
            0.0
        };
        self.row_top_gap(ix, row) + strip
    }

    /// The viewport spans the full window (under the titlebar): the first
    /// row's gap adds the titlebar's height so a top-scrolled transcript
    /// rests below the chrome it fades under. The right pane already pads
    /// for the titlebar, so an override instance keeps the ordinary gap.
    fn row_top_gap(&self, ix: usize, row: &Row) -> f32 {
        if ix == 0 {
            let gap = if self.doc_override.is_some() {
                Theme::SPACE_LG
            } else {
                FIRST_ROW_TOP_GAP_PX + self.intern_top_clearance()
            };
            gap + self.find_bar_room()
        } else {
            top_gap_for(
                ix.checked_sub(1).and_then(|i| self.row_model.rows().get(i)),
                row,
            )
        }
    }

    /// The reader's position by row identity, with that row's lead, so
    /// history inserted above can be absorbed without moving what is on
    /// screen. Only taken while earlier history is in play.
    fn history_anchor(&self, has_more: bool) -> Option<HistoryAnchor> {
        if !(has_more || self.history_loader.is_some())
            || self.pinned
            || self.own_turn.is_some()
            || self.pending_viewport.is_some()
        {
            return None;
        }
        let top = self.list.logical_scroll_top();
        self.row_model
            .rows()
            .get(top.item_ix)
            .map(|row| HistoryAnchor {
                row: row.id.clone(),
                offset: top.offset_in_item,
                lead: self.row_lead(top.item_ix),
            })
    }

    /// Keep the earlier-history strip on the first loaded row. `anchor` and
    /// `old_first` describe the rows as they were before this change; the
    /// reader is restored to the same row with its lead change absorbed, so
    /// neither the strip moving nor older rows arriving shifts the view.
    /// Returns whether anything changed.
    fn place_history_loader(
        &mut self,
        has_more: bool,
        anchor: Option<HistoryAnchor>,
        old_first: Option<SharedString>,
    ) -> bool {
        let position = |rows: &[Row], id: &SharedString| rows.iter().position(|row| &row.id == id);
        let first = self.row_model.rows().first().map(|row| row.id.clone());
        let next = if has_more { first.clone() } else { None };
        if next == self.history_loader && old_first == first {
            return false;
        }
        let previous = std::mem::replace(&mut self.history_loader, next.clone());
        // Rows whose lead changed: the strip's old and new owners, and the
        // old first row, which lost the first-row gap.
        let mut stale: Vec<usize> = [&previous, &next, &old_first]
            .into_iter()
            .flatten()
            .filter_map(|id| position(&self.row_model.rows(), id))
            .collect();
        stale.sort_unstable();
        stale.dedup();
        for ix in stale {
            self.list.remeasure_items(ix..ix + 1);
        }
        let Some(anchor) = anchor else {
            return true;
        };
        let Some(ix) = position(&self.row_model.rows(), &anchor.row) else {
            return true;
        };
        let offset = anchor.offset + px(self.row_lead(ix) - anchor.lead);
        let top = self.list.logical_scroll_top();
        if top.item_ix != ix || top.offset_in_item != offset {
            self.list.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: offset,
            });
        }
        true
    }

    /// The strip above the first loaded row while older messages exist. The
    /// list renders rows inside its overdraw band, so drawing this means the
    /// reader is near the top: request the next page. A click is needed only
    /// when the previous request added nothing.
    fn render_history_loader(
        &mut self,
        first_row: &SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let auto = !self.history_loading && self.history_auto_from.as_ref() != Some(first_row);
        if auto {
            self.history_auto_from = Some(first_row.clone());
            self.request_earlier_history(cx);
        }
        let strip = div()
            .id("load-earlier-messages")
            .h(px(HISTORY_LOADER_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .text_xs()
            .text_color(theme.text_faint);
        if self.history_loading || auto {
            return strip
                .child(crate::loaders::retro_loader(
                    "history-loader-ring",
                    12.0,
                    theme.loader_glyph(),
                ))
                .child(tr(cx, msg::chat::cloud_history_loading))
                .into_any_element();
        }
        let hover = theme.text;
        strip
            .cursor_pointer()
            .hover(move |style| style.text_color(hover))
            .child(tr(cx, msg::chat::cloud_history_load_earlier))
            .on_click(cx.listener(|this, _, _, cx| this.request_earlier_history(cx)))
            .into_any_element()
    }

    pub(crate) fn set_saved_history(&mut self, status: Option<bool>, cx: &mut Context<Self>) {
        if self.saved_history != status {
            self.saved_history = status;
            self.sync(cx);
            cx.notify();
        }
    }

    fn request_earlier_history(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).engine().is_none() && self.saved_history.is_some() {
            let transcript = cx.entity();
            cx.defer(move |cx| {
                transcript.update(cx, |_, cx| cx.emit(TranscriptEvent::LoadEarlierHistory))
            });
            return;
        }

        let state = self.state.clone();
        let doc = self.doc_override.clone();
        // Called while rendering rows: update app state after this frame.
        cx.defer(move |cx| {
            state.update(cx, |state, cx| {
                state.load_earlier_native(doc.as_deref(), cx)
            });
        });
    }

    pub(crate) fn distance_from_bottom(&self) -> f32 {
        let max = f32::from(self.list.max_offset_for_scrollbar().y);
        let cur = f32::from(self.list.scroll_px_offset_for_scrollbar().y);
        (max + cur).max(0.0)
    }

    /// Whether a user scroll should re-engage the bottom pin: inside the 70px
    /// stick band *and* moving toward the bottom. Direction matters — a small
    /// wheel-up notch near the bottom stays inside the band, and re-sticking
    /// on it would snap the view straight back, making the pin unbreakable.
    pub fn should_restick(distance: f32, previous_distance: f32) -> bool {
        distance <= STICK_THRESHOLD_PX && distance < previous_distance
    }

    fn handle_scroll(&mut self, cx: &mut Context<Self>) {
        // Cancel synchronously, before a queued animation frame can undo the
        // wheel/touch input. Neither operation reads the borrowed ListState.
        self.user_collapse_scroll = None;
        self.cancel_user_hold();
        // Nor may a search result, once loaded, take the reader back.
        self.landing = None;
        let released_own_turn = self.own_turn.as_ref().is_some_and(|anchor| anchor.held);
        self.release_own_turn_hold();
        if self.own_turn.is_some() {
            // Cancel any tail spring synchronously too; the deferred input
            // decision below may re-engage it after reading the new offset.
            self.pinned = false;
            self.spring.reset();
            self.spring_last_tick = None;
        }
        // The list invokes this handler ONLY from its wheel/touch input path
        // (programmatic scroll_by/scroll_to never re-enter it), while holding
        // its internal RefCell borrow — reading the ListState back
        // synchronously panics with "already mutably borrowed". Defer to the
        // end of the effect cycle, after the list has released its borrow.
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            this.update(cx, |this: &mut Transcript, cx| {
                this.discard_pending_viewport();
                // Input owns the viewport immediately, including wheel-down
                // after background streaming. A held turn can be stale while
                // frame callbacks are paused; reasserting its old prompt here
                // made scrolling down impossible until an upward gesture.
                if this.own_turn.is_some() {
                    let distance = this.distance_from_bottom();
                    let previous = this.last_scroll_distance;
                    this.last_scroll_distance = distance;
                    // Reaching the end preserves normal tail-follow intent
                    // without reasserting a possibly stale prompt hold.
                    this.pinned =
                        distance <= AT_BOTTOM_PX || Self::should_restick(distance, previous);
                    this.spring.reset();
                    this.spring_last_tick = None;
                    // Re-stick only when returning to a short turn's actual
                    // hold. An off-screen prompt belongs to an overflowing
                    // reply, even if reservation refinement hasn't run yet.
                    let at_hold = this.own_turn_anchor_ix().is_some_and(|ix| {
                        this.list.bounds_for_item(ix).is_some_and(|bounds| {
                            f32::from(bounds.top() - this.list.viewport_bounds().top())
                                >= this.own_send_inset(ix) - OWN_SEND_SCROLL_SLACK_PX - 2.0
                        })
                    });
                    if !released_own_turn && at_hold && Self::should_restick(distance, previous) {
                        if let Some(anchor) = this.own_turn.as_mut() {
                            anchor.held = true;
                            anchor.positioned = false;
                        }
                        this.pinned = false;
                        this.own_turn_kick = true;
                    }
                    if this.pinned {
                        this.wake_spring();
                    }
                    this.show_jump_button = jump_visibility(this.show_jump_button, distance)
                        && !this.own_turn.as_ref().is_some_and(|a| a.held);
                    cx.notify();
                    return;
                }
                let distance = this.distance_from_bottom();
                let previous = this.last_scroll_distance;
                this.last_scroll_distance = distance;
                if distance > previous + 1.0 && distance > AT_BOTTOM_PX {
                    // User input moving away from the bottom breaks the pin.
                    // Content growth never lands here — it doesn't fire the
                    // scroll handler (mugen §1e: interrupt from input, not
                    // scrollbar position).
                    this.pinned = false;
                    this.spring.reset();
                    this.spring_last_tick = None;
                } else if distance <= AT_BOTTOM_PX || Self::should_restick(distance, previous) {
                    // Returning toward the bottom inside the 70px band (or
                    // arriving at it) re-engages the pin with a glide.
                    if !this.pinned {
                        this.pinned = true;
                        this.wake_spring();
                    }
                }
                let show = jump_visibility(this.show_jump_button, distance) && !this.pinned;
                if show != this.show_jump_button {
                    this.show_jump_button = show;
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn on_selection_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.dragging() || !crate::markdown::selection::is_dragging() {
            self.stop_selection_scroll();
            return;
        }
        self.selection_drag_position = Some(event.position);
        if render::update_drag_at(event.position) {
            cx.notify();
        }
        self.schedule_selection_scroll(cx);
    }

    fn on_selection_mouse_down(
        &mut self,
        event: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Text listeners claim the drag before it bubbles here. Stop following
        // immediately: a stream commit can otherwise virtualize the anchor
        // before the first mouse move. Keep the user bubble's long-press timer.
        if !crate::markdown::selection::is_dragging() {
            return;
        }
        self.dismiss_selection_annotation(cx);
        window.focus(&self.selection_focus, cx);
        self.selection_drag_position = Some(event.position);
        self.discard_pending_viewport();
        self.user_collapse_scroll = None;
        self.stop_automatic_scrolling();
        self.materialize_scroll_anchor();
        cx.notify();
    }

    fn on_selection_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_selecting = self.selection_drag_position.is_some();
        self.stop_selection_scroll();
        if let Some(_text) = crate::markdown::selection::end_active_drag() {
            // X11 middle-click paste parity, including the case where the
            // anchor row has virtualized away and cannot receive mouse-up.
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            cx.write_to_primary(ClipboardItem::new_string(_text));
        }
        if was_selecting {
            self.show_selection_annotation(cx);
            self.last_scroll_distance = self.distance_from_bottom();
            self.show_jump_button =
                jump_visibility(self.show_jump_button, self.last_scroll_distance);
            cx.notify();
        }
    }

    fn stop_selection_scroll(&mut self) {
        self.selection_drag_position = None;
        self.selection_scroll_task = None;
    }

    fn schedule_selection_scroll(&mut self, cx: &mut Context<Self>) {
        if self.selection_scroll_task.is_some() || !crate::markdown::selection::is_dragging() {
            return;
        }
        let Some(position) = self.selection_drag_position else {
            return;
        };
        if selection_scroll_step(self.list.viewport_bounds(), position) == 0.0 {
            return;
        }
        self.selection_scroll_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SELECTION_SCROLL_TICK_MS))
                .await;
            let _ = this.update(cx, |transcript, cx| {
                transcript.selection_scroll_task = None;
                transcript.step_selection_scroll(cx);
            });
        }));
    }

    fn step_selection_scroll(&mut self, cx: &mut Context<Self>) {
        if !crate::markdown::selection::is_dragging() {
            self.stop_selection_scroll();
            return;
        }
        let Some(position) = self.selection_drag_position else {
            return;
        };
        let step = selection_scroll_step(self.list.viewport_bounds(), position);
        if step == 0.0 {
            return;
        }

        // Resolve against the registry painted after the previous step before
        // moving it again. This is what lets a stationary edge pointer consume
        // successive virtualized rows.
        render::update_drag_at(position);
        self.begin_scroll_navigation();
        self.list.scroll_by(px(step));
        self.last_scroll_distance = self.distance_from_bottom();
        self.show_jump_button = jump_visibility(self.show_jump_button, self.last_scroll_distance);
        cx.notify();
        self.schedule_selection_scroll(cx);
    }

    /// Reserve the reply's space below a locally-sent prompt — EVERY send,
    /// not just the first (a steer or a post-turn send used to collapse the
    /// previous reservation and drop the messages back down — user report).
    /// [`Self::step_own_turn`] sizes the reservation and eases the prompt to
    /// its top inset. Replacing a previous anchor starts a new glide.
    pub fn on_own_send(&mut self, chat_id: String, message_id: String, cx: &mut Context<Self>) {
        self.user_collapse_scroll = None;
        self.cancel_user_hold();
        self.discard_pending_viewport();
        self.pinned = false;
        self.show_jump_button = false;
        self.spring.reset();
        self.spring_last_tick = None;
        self.spring_settled_at = None;
        self.spring_kick = false;
        self.scroll_anim = None;
        // A glued offset re-snaps to the end on EVERY layout — the pad would
        // land and the viewport hard-track its bottom in the same frame,
        // skipping the glide entirely (rig-traced). Pin the offset to a
        // CONCRETE visible item first; the pad then reads as scrollable
        // distance for the glide to cover.
        self.materialize_scroll_anchor();
        let prompt_ix = self
            .row_model
            .rows()
            .iter()
            .position(|row| row.turn_start && row.entry_id == message_id.as_str());
        self.own_turn = Some(OwnTurnAnchor {
            chat_id,
            message_id: SharedString::from(message_id),
            held: true,
            positioned: false,
            seen_prompt: prompt_ix.is_some(),
        });
        self.own_turn_last_tick = None;
        self.own_turn_kick = true;
        self.own_turn_follows_first = false;
        self.remeasure_last_row();
        cx.notify();
    }

    /// [`Self::on_own_send`] for a new chat's first message. Its stand-in
    /// is replaced by the server's copy, possibly more than once and under
    /// other ids (an admitted row, then the computer's own record): the
    /// anchor follows the chat's first message through each, so it never
    /// drops to the bottom.
    pub fn on_own_first_send(
        &mut self,
        chat_id: String,
        message_id: String,
        cx: &mut Context<Self>,
    ) {
        self.on_own_send(chat_id, message_id, cx);
        self.own_turn_follows_first = true;
        // The launch view already showed the message at the top: hold it
        // there from the first frame instead of gliding up from below.
        if let Some(anchor) = self.own_turn.as_mut() {
            anchor.positioned = true;
        }
    }

    /// The prompt an own send is anchored to was replaced by the server's
    /// copy under another id: keep the anchor on it, with no jump.
    pub fn retarget_own_send(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        if let Some(anchor) = self.own_turn.as_mut()
            && anchor.message_id.as_ref() == from
        {
            anchor.message_id = SharedString::from(to.to_owned());
            cx.notify();
        }
    }

    /// Remember a locally-authored queue row without touching the active
    /// runway. If host promotion won the race with the QueueMessage reply, the
    /// matching prompt is already present and can be anchored immediately.
    pub fn on_own_queued_send(
        &mut self,
        chat_id: String,
        message_id: String,
        cx: &mut Context<Self>,
    ) {
        let materialized = self.chat_id.as_deref() == Some(chat_id.as_str())
            && self
                .row_model
                .rows()
                .iter()
                .any(|row| row.turn_start && row.entry_id == message_id.as_str());
        if materialized {
            self.on_own_send(chat_id, message_id, cx);
        } else {
            self.pending_queued_turns.register(chat_id, message_id);
        }
    }

    /// Promote a queued row only after its real transcript bubble exists.
    /// Materializations first observed while attaching to a chat are consumed
    /// without taking viewport ownership: navigation must not create a hidden
    /// auto-follow merely because queued work ran while the chat was away.
    fn promote_materialized_queued_turn(&mut self, attached: bool, cx: &mut Context<Self>) {
        let Some(chat_id) = self.chat_id.clone() else {
            return;
        };
        let Some(message_id) = self
            .pending_queued_turns
            .take_latest_materialized(&chat_id, &self.row_model.rows())
        else {
            return;
        };
        if !attached {
            self.on_own_send(chat_id, message_id, cx);
        }
    }

    /// Convert a glued scroll offset (`None`/past-the-end — layout re-snaps
    /// it to the end each frame) into a concrete `{item, offset}` anchored at
    /// the first visible row, which layout holds still.
    fn materialize_scroll_anchor(&mut self) {
        if !self.is_glued() {
            return;
        }
        let vp_top = f32::from(self.list.viewport_bounds().top());
        for ix in 0..self.list.item_count() {
            if let Some(bounds) = self.list.bounds_for_item(ix)
                && f32::from(bounds.bottom()) > vp_top + 0.5
            {
                self.list.scroll_to(ListOffset {
                    item_ix: ix,
                    offset_in_item: px(vp_top - f32::from(bounds.top())),
                });
                return;
            }
        }
        // Bottom-aligned short lists expose no item bounds. Materialize
        // their actual end position using the measured height tree instead.
        // Preserve a negative first-row offset for the blank space above a
        // short chat; clamping it to zero would jump as the minimum is added.
        if self.list.item_count() > 0 {
            let viewport_height = f32::from(self.list.viewport_bounds().size.height);
            self.list.scroll_by(px(-1.0));
            let content_height = -f32::from(self.list.scroll_px_offset_for_scrollbar().y) + 1.0;
            if content_height < viewport_height {
                self.list.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: px(content_height - viewport_height),
                });
            } else {
                self.list.scroll_by(px(1.0 - viewport_height));
            }
        }
    }

    // Intern bubbles have a visible top edge. Keep both the first row
    // and later prompts pinned below the titlebar's entire fade band.
    fn intern_top_clearance(&self) -> f32 {
        if self.last_source.as_ref().is_some_and(|source| source.3) {
            Theme::TRANSCRIPT_FADE_BAND
        } else {
            0.
        }
    }

    /// The held prompt's top offset from the viewport top. Row 0 already
    /// carries the titlebar chrome inside its own box (the first row's
    /// top gap), so the hold adds nothing — adding the inset on top parked
    /// a new chat's first prompt a double-chrome ~66px low (user report).
    fn own_send_inset(&self, anchor_ix: usize) -> f32 {
        if anchor_ix == 0 {
            0.0
        } else {
            OWN_SEND_TOP_INSET_PX + self.intern_top_clearance()
        }
    }

    fn own_turn_anchor_ix(&self) -> Option<usize> {
        let anchor = self.own_turn.as_ref()?;
        self.row_model
            .rows()
            .iter()
            .position(|row| row.turn_start && row.entry_id == anchor.message_id)
    }

    fn reconcile_own_turn_prompt(&mut self) {
        let Some(message_id) = self
            .own_turn
            .as_ref()
            .map(|anchor| anchor.message_id.clone())
        else {
            return;
        };
        let exists = self
            .row_model
            .rows()
            .iter()
            .any(|row| row.turn_start && row.entry_id == message_id);
        if !exists && self.own_turn_follows_first {
            let first = self
                .row_model
                .rows()
                .iter()
                .find(|row| row.turn_start && matches!(row.kind, RowKind::User { .. }))
                .map(|row| row.entry_id.clone());
            if let (Some(first), Some(anchor)) = (first, self.own_turn.as_mut()) {
                anchor.message_id = first;
                anchor.seen_prompt = true;
                self.own_turn_kick = true;
                return;
            }
        }
        let keep = self
            .own_turn
            .as_mut()
            .is_some_and(|anchor| anchor.observe_prompt(exists));
        if keep {
            return;
        }

        self.own_turn = None;
        self.own_turn_follows_first = false;
        self.own_turn_kick = false;
        self.own_turn_last_tick = None;
        self.remeasure_last_row();
        self.last_scroll_distance = self.distance_from_bottom();
        self.show_jump_button = jump_visibility(self.show_jump_button, self.last_scroll_distance);
        self.viewport_finalize_pending = true;
    }

    /// Install the reservation before list layout. Its height follows the
    /// current viewport in that same pass, including window resizes.
    fn update_runway_minimum(&mut self, cx: &gpui::App) {
        if let Some(ix) = self.own_turn_anchor_ix() {
            // Revealing the prompt adds reading space; only reply growth
            // consumes the runway. Include the same expansion tween in the
            // reservation before layout, including its reverse on Show less.
            let expansion =
                self.user_folds
                    .get(&self.row_model.rows()[ix].id)
                    .map_or(0.0, |fold| {
                        let target = if fold.open == Some(true) {
                            fold.user_expansion_height
                        } else {
                            0.0
                        };
                        match fold.toggled_at {
                            Some(at) if !motion::reduced_motion(cx) && fold.duration_ms > 0 => {
                                let raw = (at.elapsed().as_secs_f32() * 1000.0
                                    / fold.duration_ms as f32)
                                    .clamp(0.0, 1.0);
                                let progress =
                                    user_resize_spec(fold.user_expansion_height).progress(raw);
                                motion::lerp(fold.user_expansion_height - target, target, progress)
                            }
                            _ => target,
                        }
                    });
            self.list.set_tail_reservation(Some((
                ix,
                px(self.own_send_inset(ix) - OWN_SEND_SCROLL_SLACK_PX - expansion),
            )));
        } else if self.own_turn.is_none() {
            self.list.set_tail_reservation(self.resting_reservation());
        }
    }

    /// Once a turn's hold retires, its prompt keeps the space below it: a
    /// short conversation rests at the top instead of sinking to the
    /// composer, and a later resize (sidebar toggle, window drag) cannot drop
    /// the last prompt back down (user report). Content taller than the
    /// viewport consumes it, so long transcripts are unchanged.
    fn resting_reservation(&self) -> Option<(usize, Pixels)> {
        if self.doc_override.is_some() {
            return None;
        }
        let ix = self
            .row_model
            .rows()
            .iter()
            .rposition(|row| row.turn_start && matches!(row.kind, RowKind::User { .. }))?;
        Some((ix, px(self.own_send_inset(ix) - OWN_SEND_SCROLL_SLACK_PX)))
    }

    fn scroll_own_turn_by(&self, delta: f32) {
        let offset = self.list.logical_scroll_top();
        if offset.item_ix == 0 && offset.offset_in_item < px(0.0) {
            self.list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: offset.offset_in_item + px(delta),
            });
        } else {
            self.list.scroll_by(px(delta));
        }
    }

    /// Advance the prompt glide or hand a filled reservation to tail-follow.
    /// Reservation sizing happens in the list layout, never in this callback.
    fn step_own_turn(&mut self, cx: &mut Context<Self>) {
        if self.route_exit_pending(cx) {
            return;
        }
        self.own_turn_kick = false;
        // Layout moves the bottom too (pad refinement, streaming growth):
        // refresh the wheel handler's escape baseline every frame so only a
        // WHEEL's own delta registers as user intent. Without this, the pad
        // growing at turn-completion between two wheel events read as
        // "scrolled away" and silently released the hold — the next wheels
        // then sank unopposed deep into the runway blank (rig-traced).
        self.last_scroll_distance = self.distance_from_bottom();
        let Some(anchor_ix) = self.own_turn_anchor_ix() else {
            // The optimistic echo may arrive on the next state notification.
            return;
        };
        if let Some(anchor) = self.own_turn.as_mut() {
            anchor.seen_prompt = true;
        }
        let viewport = self.list.viewport_bounds();
        let viewport_height = f32::from(viewport.size.height);
        if viewport_height <= 0.0 {
            self.own_turn_kick = true;
            cx.notify();
            return;
        }
        let inset = self.own_send_inset(anchor_ix);
        // A new chat's first message is held at the top from its first frame
        // (it never glides), so it needs no glide runway.
        if !self.own_turn_follows_first
            && self.is_glued()
            && self.own_turn.as_ref().is_some_and(|anchor| anchor.held)
        {
            self.list.scroll_by(px(-viewport_height));
        }
        let anchor_bounds = self.list.bounds_for_item(anchor_ix);
        // The list consumes the reservation in the same layout that measures
        // new rows. The height tree remains available when the prompt or tail
        // is outside the viewport, so neither can block the handoff.
        if self.list.tail_reservation_filled() {
            let held = self.own_turn.take().is_some_and(|a| a.held);
            self.own_turn_last_tick = None;
            self.list.set_tail_reservation(None);
            if held
                || self.pinned
                || (self.selection_drag_position.is_none()
                    && self.distance_from_bottom() <= AT_BOTTOM_PX)
            {
                self.engage_pin(cx);
            } else {
                cx.notify();
            }
            return;
        }

        // ---- entry glide, then absolute hold -------------------------------
        let (held, positioned) = self
            .own_turn
            .as_ref()
            .map_or((false, false), |a| (a.held, a.positioned));
        if !held {
            return;
        }
        if positioned {
            // Landed: re-assert the prompt's position after every layout.
            // scroll_to is absolute and bounds-independent, so neither glue
            // re-snaps, pad-sizing lag, nor a splice's unmeasured flicker can
            // carry the view off the prompt (each broke the spring-held
            // variants of this — rig-traced). ONE-SIDED: only upward drift
            // (view above the hold) is corrected. The scroll slack under the
            // reservation is legal resting space — wheel-down sinks into it
            // and stops hard at the list's own clamp; snapping back up from
            // there made the bottom bounce/stutter on every scroll event
            // (user report). Way-below-slack (impossible short of a bug)
            // still re-asserts.
            let moved = match anchor_bounds {
                Some(b) => {
                    let err = f32::from(b.top()) - (f32::from(viewport.top()) + inset);
                    // The legal rest zone below the hold is the epsilon plus
                    // rounding; anything deeper is a transient-collision sink
                    // and rubber-bands back.
                    err > 0.5 || err < -(OWN_SEND_SCROLL_SLACK_PX + 2.0)
                }
                // Bounds vanish in the glued representation (dissolved
                // above, so at most for this one frame) and through splice
                // flicker. Near the stop that is dead-band space — no
                // assert (asserting on None here was the bottom bounce);
                // far from it the position is unknowable flicker: re-assert.
                None => self.distance_from_bottom() > OWN_SEND_SCROLL_SLACK_PX + 8.0,
            };
            if moved {
                // Correct with the entry glide's ease, not a snap: the only
                // in-band escapes are one-frame commit transients and splice
                // flicker, and an eased ~200ms return reads as native
                // rubber-banding where an instant re-assert read as stutter
                // (user report). Bounds-less flicker still snaps — there is
                // nothing to ease against.
                match anchor_bounds {
                    // A new chat's first message stays exactly where the
                    // launch view showed it: snap, never ease into place.
                    _ if self.own_turn_follows_first => {
                        self.list.scroll_to(ListOffset {
                            item_ix: anchor_ix,
                            offset_in_item: px(-inset),
                        });
                        self.own_turn_last_tick = None;
                    }
                    Some(b) => {
                        let err = f32::from(b.top()) - (f32::from(viewport.top()) + inset);
                        let now = Instant::now();
                        let frames = match self.own_turn_last_tick {
                            Some(last) => (now.duration_since(last).as_secs_f32() * 1000.0
                                / SPRING_FRAME_MS)
                                .min(SPRING_MAX_CATCHUP_FRAMES),
                            None => 1.0,
                        };
                        self.own_turn_last_tick = Some(now);
                        let ease = 1.0 - OWN_SEND_GLIDE_RETAIN.powf(frames);
                        if err.abs() <= OWN_SEND_GLIDE_SNAP_PX {
                            self.list.scroll_by(px(err));
                            self.own_turn_last_tick = None;
                        } else {
                            self.scroll_own_turn_by(err * ease);
                        }
                        self.own_turn_kick = true;
                    }
                    None => {
                        self.list.scroll_to(ListOffset {
                            item_ix: anchor_ix,
                            offset_in_item: px(-inset),
                        });
                        self.own_turn_last_tick = None;
                    }
                }
                cx.notify();
            } else {
                self.own_turn_last_tick = None;
            }
            return;
        }
        let now = Instant::now();
        let frames = match self.own_turn_last_tick {
            Some(last) => (now.duration_since(last).as_secs_f32() * 1000.0 / SPRING_FRAME_MS)
                .min(SPRING_MAX_CATCHUP_FRAMES),
            None => 1.0,
        };
        self.own_turn_last_tick = Some(now);
        let ease = 1.0 - OWN_SEND_GLIDE_RETAIN.powf(frames);
        // Prefer the prompt geometry. When it is being remeasured but is
        // already the scroll anchor, its logical offset is equally exact.
        // Otherwise approach through the unmeasured rows, capping every step
        // at the prompt so the provisional minimum can never cause overshoot.
        let (err, anchored) = match anchor_bounds {
            Some(bounds) => (
                f32::from(bounds.top()) - (f32::from(viewport.top()) + inset),
                true,
            ),
            None if self.list.logical_scroll_top().item_ix == anchor_ix => (
                -f32::from(self.list.logical_scroll_top().offset_in_item) - inset,
                true,
            ),
            None => {
                // Remeasurement retains preceding row heights as hints. Read
                // the prompt's coordinate from that same height tree rather
                // than aiming at the provisional minimum's (larger) bottom.
                let current = f32::from(self.list.scroll_px_offset_for_scrollbar().y);
                let target = -f32::from(self.list.offset_for_item(anchor_ix)) + inset;
                (current - target, false)
            }
        };
        let glide_max = GLIDE_MAX_VIEWPORTS * viewport_height;
        let err = if err > glide_max {
            self.list.scroll_by(px(err - glide_max));
            glide_max
        } else {
            err
        };
        let land = |list: &ListState| {
            list.scroll_to(ListOffset {
                item_ix: anchor_ix,
                offset_in_item: px(-inset),
            });
        };
        if motion::reduced_motion(cx) {
            land(&self.list);
            if let Some(anchor) = self.own_turn.as_mut() {
                anchor.positioned = true;
            }
            self.own_turn_last_tick = None;
        } else if anchored
            && err <= OWN_SEND_GLIDE_SNAP_PX
            && err >= -(OWN_SEND_SCROLL_SLACK_PX + 2.0)
        {
            // At the hold — or resting inside the slack under it (a restick
            // that fired at the true bottom): land WITHOUT pulling the view
            // up. Only a still-above position gets the snap.
            if err > 0.5 {
                land(&self.list);
            }
            if let Some(anchor) = self.own_turn.as_mut() {
                anchor.positioned = true;
            }
            self.own_turn_last_tick = None;
        } else if !anchored && err <= OWN_SEND_GLIDE_SNAP_PX {
            // The height hints put us at the prompt. Land by row identity
            // so its final measurement cannot leave us in the reservation.
            land(&self.list);
            if let Some(anchor) = self.own_turn.as_mut() {
                anchor.positioned = true;
            }
            self.own_turn_last_tick = None;
        } else {
            self.scroll_own_turn_by(err * ease);
            if own_turn_glide_crossed(self.list.logical_scroll_top(), anchor_ix, inset) {
                land(&self.list);
            }
        }
        self.own_turn_kick = true;
        cx.notify();
    }

    /// Whether the transcript is currently pinned to the bottom.
    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    /// Whether the shell should float the "Scroll to bottom" pill (scrolled
    /// more than [`SCROLL_BUTTON_THRESHOLD_PX`] off the end, unpinned).
    pub fn jump_button_shown(&self) -> bool {
        self.show_jump_button
    }

    /// Review fixtures: show the jump-to-latest pill as if scrolled up.
    #[cfg(feature = "browser-fixture")]
    pub fn fixture_show_jump_button(&mut self, cx: &mut Context<Self>) {
        self.show_jump_button = true;
        cx.notify();
    }

    /// The scroll-to-bottom pill's click: glide back to the end and re-pin.
    pub fn jump_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.user_collapse_scroll = None;
        self.cancel_user_hold();
        self.discard_pending_viewport();
        // An expanded prompt can be taller than the viewport. Its reservation
        // is retained, but jumping should reveal the reply below that prompt.
        if self.own_turn_anchor_ix().is_some_and(|ix| {
            self.user_folds
                .get(&self.row_model.rows()[ix].id)
                .is_some_and(|fold| fold.open == Some(true))
        }) {
            self.release_own_turn_hold();
            self.engage_pin(cx);
            return;
        }
        // With a live runway, "bottom" IS the held position (the reservation
        // makes prompt-at-top and pad-bottom the same place): re-arm the hold
        // and glide back instead of destroying the runway (user spec — only
        // navigating away and back clears it).
        if let Some(anchor) = self.own_turn.as_mut() {
            anchor.held = true;
            anchor.positioned = false;
            self.own_turn_last_tick = None;
            self.own_turn_kick = true;
            self.show_jump_button = false;
            cx.notify();
            return;
        }
        self.engage_pin(cx);
    }

    /// Re-engage the bottom pin with a glide. Long jumps teleport to within
    /// [`GLIDE_MAX_VIEWPORTS`] of the end first (mugen `springToBottom`);
    /// reduced motion snaps.
    fn engage_pin(&mut self, cx: &mut Context<Self>) {
        self.pinned = true;
        self.show_jump_button = false;
        if motion::reduced_motion(cx) {
            self.list.scroll_to_end();
            cx.notify();
            return;
        }
        let viewport = f32::from(self.list.viewport_bounds().size.height);
        let distance = self.distance_from_bottom();
        let glide_max = GLIDE_MAX_VIEWPORTS * viewport;
        if viewport > 0.0 && distance > glide_max {
            self.list.scroll_by(px(distance - glide_max));
        }
        self.wake_spring();
        cx.notify();
    }

    /// Arm the per-frame spring driver — `render` schedules the next frame
    /// while [`Self::spring_should_run`].
    fn wake_spring(&mut self) {
        if self.spring_settled_at.is_some_and(|settled| {
            settled.elapsed() >= Duration::from_millis(SPRING_SETTLE_GRACE_MS)
        }) {
            self.spring.reset();
            self.spring_last_tick = None;
        }
        self.spring_settled_at = None;
        self.spring_kick = true;
    }

    /// A layout kick needs one observation; otherwise only unfinished motion
    /// needs another frame. The settle grace retains state without repainting.
    fn spring_should_run(&self) -> bool {
        self.spring_kick || StickSpring::needs_frame(self.distance_from_bottom())
    }

    /// Whether the scroll offset is in a bottom-glued representation (`None`
    /// or anchored past the end) — states where the next layout hard-snaps to
    /// the new end instead of holding a pixel position.
    pub(crate) fn is_glued(&self) -> bool {
        self.list.logical_scroll_top().item_ix >= self.list.item_count()
    }

    /// One spring frame: observe target growth, step the stepper, apply the
    /// delta, and park on landing. Runs from `window.on_next_frame`,
    /// i.e. after layout — measurements are fresh.
    fn step_spring(&mut self, cx: &mut Context<Self>) {
        if self.route_exit_pending(cx) {
            return;
        }
        self.spring_kick = false;
        if !self.pinned {
            self.spring_last_tick = None;
            return;
        }
        let now = Instant::now();
        if self.spring_settled_at.is_some_and(|settled| {
            now.duration_since(settled) >= Duration::from_millis(SPRING_SETTLE_GRACE_MS)
        }) {
            self.spring.reset();
            self.spring_last_tick = None;
            self.spring_settled_at = None;
        }
        let frames = match self.spring_last_tick {
            Some(last) => (now.duration_since(last).as_secs_f32() * 1000.0 / SPRING_FRAME_MS)
                .min(SPRING_MAX_CATCHUP_FRAMES),
            None => 1.0,
        };
        self.spring_last_tick = Some(now);

        let target = f32::from(self.list.max_offset_for_scrollbar().y);
        let mut distance = self.distance_from_bottom();
        // Long jumps (chat switch mid-history, huge pastes) teleport first.
        let viewport = f32::from(self.list.viewport_bounds().size.height);
        let glide_max = GLIDE_MAX_VIEWPORTS * viewport;
        if viewport > 0.0 && distance > glide_max {
            self.list.scroll_by(px(distance - glide_max));
            distance = glide_max;
        }
        let pos = target - distance;
        let next = self.spring.step(pos, target, frames);
        if next > pos {
            self.list.scroll_by(px(next - pos));
        }
        self.last_scroll_distance = (target - next).max(0.0);

        if target - next <= 0.5 {
            // Land on the final item, not the scrollbar's estimated pixel
            // total. Remeasuring virtual rows can otherwise move that total
            // after every landing and restart the glide indefinitely.
            self.list.scroll_to_end();
            self.spring_settled_at.get_or_insert(now);
        } else {
            self.spring_settled_at = None;
        }
        // A stationary spring used to repaint throughout the 500ms grace.
        // Repeated layout kicks kept that loop alive for entire streams even
        // at distance=0, velocity=0. Preserve the final movement's paint and
        // every moving frame; a settled spring wakes on the next layout kick.
        if next > pos || StickSpring::needs_frame(self.last_scroll_distance) {
            cx.notify();
        }
    }

    pub(crate) fn retain_for_route_exit(&mut self) {
        self.retain_on_deselect = true;
    }

    fn route_exit_pending(&self, cx: &gpui::App) -> bool {
        self.retain_on_deselect
            && self.doc_override.is_none()
            && self.state.read(cx).selected_chat.is_none()
            && self.chat_id.is_some()
    }

    pub(crate) fn finish_route_exit(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).selected_chat.is_none() && self.chat_id.is_some() {
            self.retain_on_deselect = false;
            self.sync(cx);
            self.retain_on_deselect = true;
        }
    }

    /// Rebuild rows from app state; splice minimal ranges into the list.
    fn sync(&mut self, cx: &mut Context<Self>) {
        if self.retain_on_deselect
            && self.doc_override.is_none()
            && self.state.read(cx).selected_chat.is_none()
            && self.chat_id.is_some()
        {
            // A quick return can reuse this entity before the exit finishes.
            // Its next snapshot is still a replay, not newly arriving tools.
            self.row_model.await_replay();
            return;
        }
        let (selected, replay) = {
            let s = self.state.read(cx);
            match &self.doc_override {
                // Pinned to a subagent doc: `selected` equals `chat_id` by
                // construction, so the attach/reset branch below never fires,
                // and echoes stay empty (nothing is ever sent from here).
                Some(doc_id) => (Some(doc_id.clone()), TranscriptReplayState::Populated),
                None => {
                    let replay = if !s.transcript_replayed {
                        TranscriptReplayState::Pending
                    } else if s.transcript.is_empty() {
                        TranscriptReplayState::Empty
                    } else {
                        TranscriptReplayState::Populated
                    };
                    (s.selected_chat.clone(), replay)
                }
            }
        };

        let history = if self.doc_override.is_none() && self.state.read(cx).engine().is_none() {
            self.saved_history
        } else {
            self.state
                .read(cx)
                .native_history_status(self.doc_override.as_deref())
        };
        let history_loading = history == Some(true);
        if history_loading != self.history_loading {
            self.history_loading = history_loading;
            cx.notify();
        }
        // The working row reads the session's reconnect notice; a change to
        // it alone moves no transcript revision, so repaint for it here.
        let notice = self
            .chat_id
            .as_deref()
            .filter(|_| self.doc_override.is_none())
            .and_then(|id| self.state.read(cx).session_for(id))
            .and_then(|session| session.notice.clone());
        if notice != self.last_notice {
            self.last_notice = notice;
            cx.notify();
        }
        self.sync_message_notes(cx);
        // The Intern registry can arrive after the transcript on reconnect.
        let coordinator = self.doc_override.is_none()
            && self.state.read(cx).selected_chat_is_intern_coordinator();
        let source = (
            selected.clone(),
            replay,
            self.state.read(cx).transcript_revision,
            coordinator,
            self.state.read(cx).answer_in_flight.clone(),
            history.is_some(),
        );
        if self.last_source.as_ref() == Some(&source) {
            // Paging metadata can change without a transcript revision.
            let anchor = self.history_anchor(history.is_some());
            let first = self.row_model.rows().first().map(|row| row.id.clone());
            if self.place_history_loader(history.is_some(), anchor, first) {
                cx.notify();
            }
            return;
        }
        self.last_source = Some(source);

        let attached = selected != self.chat_id;
        // Arm the replay baseline before classifying tool arrivals. Selection
        // and replay may arrive in one sync; a retained same-chat entity can
        // also see a fresh pending subscription without changing chat_id.
        if attached || replay == TranscriptReplayState::Pending {
            self.row_model.restart_replay();
        }
        if attached {
            // Read the incoming snapshot before inserting the outgoing one:
            // a full bounded cache may evict its oldest entry, which can be
            // exactly the chat the user is reopening.
            let saved_viewport = selected
                .as_ref()
                .and_then(|chat_id| self.saved_viewports.get_cloned_and_touch(chat_id));
            self.remember_current_viewport();
            let keep_own_turn = self
                .own_turn
                .as_ref()
                .is_some_and(|anchor| selected.as_deref() == Some(anchor.chat_id.as_str()));
            if !keep_own_turn {
                self.own_turn = None;
                self.own_turn_kick = false;
                self.own_turn_last_tick = None;
            }
            self.dismiss_selection_annotation(cx);
            crate::markdown::selection::clear_surface(cx.entity_id().as_u64());
            self.release_embedded_pages(cx);
            self.clear_strip_images(cx);
            self.chat_id = selected;
            self.leave_search_result(cx);
            self.recent_pdf = None;
            self.row_model = RowModel::default();
            self.tool_images.clear(cx);
            self.folds.clear();
            self.tool_group_bodies.clear();
            self.user_folds.clear();
            self.user_heights.clear();
            self.user_markdown.clear();
            self.recent_cache_order.clear();
            self.recent_cache_set.clear();
            self.outline_menu.clear_cache();
            self.rows_generation = self.rows_generation.wrapping_add(1);
            self.compact_fold_heights.clear();
            self.compact_fold_settle = None;
            self.user_hold_token = self.user_hold_token.wrapping_add(1);
            self.user_hold_task = None;
            self.user_collapse_scroll = None;
            self.veils.clear();
            self.entrances.reset();
            self.render_cache.borrow_mut().clear();
            self.highlights.entries.clear();
            self.copied_message = None;
            self.copied_message_clear = None;
            self.fork_menu = Default::default();
            self.reaction_menu = None;
            self.list.reset(0);
            self.history_loader = None;
            self.history_auto_from = None;
            self.pending_viewport = None;
            self.viewport_generation = self.viewport_generation.wrapping_add(1);
            self.viewport_finalize_pending = false;
            if self.own_turn.is_some() {
                // A kept own-turn hold (send-created chat) owns the viewport.
                self.pinned = false;
                self.last_scroll_distance = 0.0;
                self.show_jump_button = false;
            } else if let Some(SavedViewport::Anchored {
                anchor,
                distance_from_bottom,
                own_turn,
            }) = saved_viewport
            {
                // Keep a possible runway pending until replay confirms that
                // its optimistic prompt still exists. Installing it on this
                // empty attach frame can leave a failed send's stale anchor
                // intercepting scroll-to-bottom forever.
                self.pinned = false;
                self.last_scroll_distance = distance_from_bottom;
                self.show_jump_button = distance_from_bottom > SCROLL_BUTTON_THRESHOLD_PX;
                self.pending_viewport = Some(SavedViewport::Anchored {
                    anchor,
                    distance_from_bottom,
                    own_turn,
                });
            } else {
                // New chats and chats that were following their tail retain
                // the existing open-at-bottom behavior.
                self.pinned = true;
                self.last_scroll_distance = 0.0;
                self.show_jump_button = false;
            }
            self.spring.reset();
            self.spring_last_tick = None;
            self.spring_settled_at = None;
            self.spring_kick = false;
            self.scroll_anim = None;
            self.stop_selection_scroll();
        }

        // Capture these before the model replaces the rows. When the user is
        // truly live-following, retaining the end anchor keeps the in-flow
        // working trailer at the same viewport position as transcript lines
        // grow above it.
        let was_empty = self.row_model.rows().is_empty();
        let old_last = self.row_model.rows().len().checked_sub(1);
        let history_anchor = self.history_anchor(history.is_some());
        let old_first = self.row_model.rows().first().map(|row| row.id.clone());
        let (change, live_following) = {
            let state = self.state.clone();
            let state = state.read(cx);
            let entries = match &self.doc_override {
                Some(doc_id) => state.sub_transcript(doc_id),
                None => state.transcript.as_slice(),
            };
            let tail_streaming = entries
                .last()
                .is_some_and(|e| e.status == Some(MessageStatus::Streaming));
            let live_following =
                should_anchor_live_stream(self.pinned, self.distance_from_bottom(), tail_streaming);
            let (folds, bulk) = (&self.folds, self.bulk_tool_details);
            let fold_open = |id: &SharedString| {
                let fold = folds.get(id).copied().unwrap_or_default();
                // A closing fold keeps its body mounted through the TOOL_FOLD
                // tween; the shell's settle sweep drops the rows afterwards.
                fold.open.or(bulk) == Some(true)
                    || fold
                        .toggled_at
                        .is_some_and(|at| at.elapsed() < FOLD_TWEEN_WINDOW)
            };
            // A worker's transcript has no messages of this person.
            let unrun = match &self.doc_override {
                Some(_) => Vec::new(),
                None => state.unrun(history.is_some()),
            };
            let change = self.row_model.update(RowSource {
                entries,
                unrun: &unrun,
                // A pinned subagent doc never sends, so it has no echoes.
                echoes: match &self.doc_override {
                    Some(_) => &[],
                    None => state.pending_echoes(),
                },
                prepared: self
                    .chat_id
                    .as_ref()
                    .and_then(|id| state.prepared_transcripts.get(id))
                    .map(|prepared| &**prepared),
                baseline: self
                    .chat_id
                    .as_deref()
                    .and_then(|id| state.transcript_baseline(id)),
                coordinator,
                open_question_in_composer: self.doc_override.is_none(),
                answer_in_flight: state.answer_in_flight.as_ref(),
                compact: self.compact_mode,
                authoritative_empty: replay.authoritative_empty(),
                last_elapsed: &self.compact_last_elapsed,
                fold_open: &fold_open,
                now: Instant::now(),
            });
            (change, live_following)
        };
        if self.doc_override.is_none() {
            let state = self.state.read(cx);
            self.entrances.observe(
                state
                    .transcript
                    .iter()
                    .filter(|entry| entry.role == MessageRole::Assistant)
                    .map(|entry| (entry.id.as_str(), entry.created_at)),
                // The line the previous frame showed, when it was this chat's.
                !attached && self.last_line != Line::None,
                chrono::Utc::now().timestamp_millis(),
                Instant::now(),
            );
        }
        if change.replayed {
            // Retain explicit user pins, but never resume an old arrival or
            // closing animation when revisiting the retained transcript.
            self.tool_group_bodies.clear();
            for fold in self.folds.values_mut() {
                fold.toggled_at = None;
            }
        }
        for id in &change.settled_groups {
            if let Some(body) = self.tool_group_bodies.get_mut(id) {
                body.rendered_open = None;
            }
            if let Some(fold) = self.folds.get_mut(id) {
                fold.toggled_at = None;
            }
        }
        let model = &self.row_model;
        self.tool_group_bodies
            .retain(|id, _| model.arrival(id).is_some());
        // Veils live exactly as long as their live row — drop them on the
        // live→complete flip (any mid-fade chunk snaps to full, matching the
        // row's version splice).
        for id in &change.reseeded {
            self.veils.remove(id);
        }
        self.veils.retain(|id, _| model.is_live_markdown(id));

        // Runtime scroll handles follow the stable code rows exactly. A live
        // block keeps its handle through completion; deleted/reindexed tail
        // blocks and the previous chat cannot accumulate stale handles.
        if !self.code_fences.is_empty() {
            let active_code_fences: HashSet<SharedString> = model
                .rows()
                .iter()
                .flat_map(|row| match &row.kind {
                    RowKind::Markdown { tree, block_ix }
                    | RowKind::LiveMarkdown { tree, block_ix } => tree
                        .blocks
                        .get(*block_ix)
                        .map(|top| {
                            render::code_block_indices(&top.block, *block_ix)
                                .into_iter()
                                .map(|ix| format!("{}#code{ix}", row.id).into())
                                .collect()
                        })
                        .unwrap_or_default(),
                    _ => Vec::new(),
                })
                .collect();
            self.code_fences
                .retain(|key, _| active_code_fences.contains(key));
        }
        // Diagram source toggles follow the same stable row identity.
        if self.diagrams.borrow().has_source_toggles() {
            let row_ids: HashSet<&str> = model.rows().iter().map(|row| row.id.as_ref()).collect();
            self.diagrams.borrow_mut().retain_rows(&row_ids);
        }

        match change.splice {
            None => {
                // Hidden tool changes can update the Intern's activity line
                // without inserting or changing a visible message.
                if self.place_history_loader(history.is_some(), history_anchor, old_first)
                    || coordinator
                {
                    cx.notify();
                }
                self.refresh_protected_attachments(cx);
                self.release_departed_tool_images(cx);
                self.reconcile_own_turn_prompt();
                // Replay readiness is independent of row content: an empty
                // reset (or one identical to optimistic rows) still resolves
                // or retires the pending viewport.
                if self.restore_pending_viewport(replay) {
                    cx.notify();
                }
                self.promote_materialized_queued_turn(attached, cx);
                return;
            }
            Some((old_range, count)) => {
                self.rows_generation = self.rows_generation.wrapping_add(1);
                // Any replaced row's cached flatten results are stale — and
                // because live replies splice only the rows whose content hash
                // changed (the tail), this is O(changed rows) per commit, never
                // O(reply).
                for id in &change.replaced {
                    self.render_cache.borrow_mut().invalidate_row(id);
                }
                // A queued message arriving takes the viewport over below.
                // Fix the reader's place while every row on screen still has
                // its measured height.
                if !attached
                    && self.chat_id.as_deref().is_some_and(|chat_id| {
                        self.pending_queued_turns
                            .has_materialized(chat_id, &self.row_model.rows())
                    })
                {
                    self.materialize_scroll_anchor();
                }
                // Splice only the rows that came or went. The live→complete
                // flip changes the version of EVERY row of the streamed
                // message with identical ids, and a steer adds its prompt in
                // that same frame. `splice` would reset those items to
                // hint-less Unmeasured (heights read 0 until the next paint)
                // and, when the viewport-top item is inside the range, move
                // the scroll anchor to the range start — a jump to the top of
                // a long reply. `remeasure_items` keeps old sizes as hints
                // and holds the anchor across the remeasure.
                let new_range = old_range.start..old_range.start + count;
                let splices = structural_splices(
                    old_range.start,
                    &change.replaced,
                    &self.row_model.rows()[new_range.clone()],
                );
                // Last first, so earlier indexes stay valid.
                for (range, count) in splices.into_iter().rev() {
                    self.list.splice(range, count);
                }
                self.list.remeasure_items(new_range);
                self.viewport_layout_revision = self.viewport_layout_revision.wrapping_add(1);
            }
        }
        self.place_history_loader(history.is_some(), history_anchor, old_first);
        let rows = self.row_model.rows().len();
        if old_last != rows.checked_sub(1) {
            if let Some(ix) = old_last.filter(|&ix| ix < rows) {
                // Bottom chrome moves to the new tail too.
                self.list.remeasure_items(ix..ix + 1);
            }
            if was_empty && self.own_turn.is_some() && rows > 0 {
                // There was no concrete row to materialize at send time.
                // Start the echo at the bottom edge before adding its runway.
                self.list.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: -self.list.viewport_bounds().size.height,
                });
            }
        }
        self.refresh_protected_attachments(cx);
        self.release_departed_tool_images(cx);
        self.reconcile_own_turn_prompt();
        self.restore_pending_viewport(replay);
        self.promote_materialized_queued_turn(attached, cx);
        if self.land_end_pending && rows > 0 {
            // First content for an unpinned override tab: land at the end.
            // `scroll_to_end` is ITEM-anchored (past-the-end offset that the
            // next layout materializes) — a pixel scroll off `max_offset`
            // would land short here, since the freshly-spliced rows are
            // still unmeasured. Short content clamps back to the top under
            // Top alignment, so "end" and "top" coincide there.
            self.land_end_pending = false;
            self.list.scroll_to_end();
        }
        if self.own_turn.is_some() {
            self.own_turn_kick = true;
        }
        if self.pinned {
            if live_following || change.baseline_changed {
                self.list.scroll_to_end();
                self.spring.reset();
                self.spring_last_tick = None;
                self.spring_settled_at = None;
                self.spring_kick = false;
                self.last_scroll_distance = 0.0;
            } else {
                if motion::reduced_motion(cx) || was_empty {
                    // First fill (chat open) lands at the bottom instantly
                    // (mugen initialScroll:'bottom'); reduced motion snaps.
                    self.list.scroll_to_end();
                } else if self.is_glued() {
                    // A glued offset (`None` / anchored past the end) makes
                    // the upcoming layout hard-snap to the new end — the
                    // per-commit stutter. Materialize a pixel anchor a hair
                    // above the bottom so layout holds position and the
                    // spring glides the growth.
                    self.list.scroll_by(px(-0.75));
                }
                self.spring_kick = true;
            }
        }
        cx.notify();
    }

    /// Fetch a sidecar blob (full tool output or diff) and build its upgraded
    /// [`ToolDetail`] once, off the render path. Re-entry while Loading/Ready
    /// is a no-op; Failed re-arms as a retry (the affordance label says so).
    fn spawn_blob_fetch(&mut self, blob_ref: SharedString, cx: &mut Context<Self>) {
        // Rank BEFORE the already-fetched guard: clicking a Ready ref is the
        // "show me this one again" toggle (recency bump + repaint, no
        // re-fetch) — with both a diff and an output fetched, the two
        // affordances must be able to trade places forever.
        self.blob_fetch_counter += 1;
        self.blob_fetch_order
            .insert(blob_ref.clone(), self.blob_fetch_counter);
        match self.blob_details.get(&blob_ref) {
            Some(BlobFetch::Ready(_)) => {
                cx.notify();
                return;
            }
            Some(BlobFetch::Loading(_)) => return,
            Some(BlobFetch::Failed) | None => {}
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let is_diff = blob_ref.ends_with(".diff");
        let source = blob_ref.split_once('/').map(|(chat, _)| chat);
        let target = {
            let state = self.state.read(cx);
            state
                .chats
                .iter()
                .find(|chat| Some(chat.id.as_str()) == source)
                .or_else(|| state.selected_chat_row())
                .map(|chat| chat.device_id.clone())
        };
        let ref_key = blob_ref.clone();
        let task = cx.spawn(async move |this, cx| {
            let reply = crate::attachments::call_with_timeout(
                &engine,
                cx.background_executor(),
                zuse_rpc::methods::FETCH_TOOL_BLOB,
                serde_json::json!({ "blobRef": ref_key.as_ref(), "targetDeviceId": target }),
                Duration::from_secs(20),
            )
            .await;
            let fetched = match reply {
                Ok(value) => {
                    let text = value
                        .get("text")
                        .and_then(|t| t.as_str())
                        .unwrap_or_default();
                    blob_detail(text, is_diff)
                        .map(|d| BlobFetch::Ready(Arc::new(d)))
                        .unwrap_or(BlobFetch::Failed)
                }
                Err(_) => BlobFetch::Failed,
            };
            this.update(cx, |this, cx| {
                this.blob_details.insert(ref_key, fetched);
                cx.notify();
            })
            .ok();
        });
        self.blob_details.insert(blob_ref, BlobFetch::Loading(task));
    }

    /// Expand/collapse one long user bubble. Heights come from the text's
    /// passive paint cache, never from transcript state, so this changes
    /// render-local fold state only and does not rebuild or splice rows.
    fn toggle_user_fold(
        &mut self,
        row_id: SharedString,
        row_ix: usize,
        collapsed_h: f32,
        full_h: f32,
        reduced_motion: bool,
    ) {
        let duration_ms = user_resize_duration_ms(full_h - collapsed_h);
        // A fold owns the viewport just like explicit navigation. Release
        // the sent-turn hold as well as the spring: otherwise growing beyond
        // the reserved space hands the still-held turn back to the bottom
        // pin and hides the beginning of the newly expanded prompt.
        self.begin_scroll_navigation();
        let entry = self.user_folds.entry(row_id).or_default();
        let currently_open = entry.open.unwrap_or(false);
        entry.from = if currently_open { full_h } else { collapsed_h };
        entry.open = Some(!currently_open);
        entry.epoch += 1;
        entry.toggled_at = Some(Instant::now());
        entry.duration_ms = duration_ms;
        entry.user_expansion_height = (full_h - collapsed_h).max(0.0);

        // Capture a screen-space anchor for the clicked row. We do not subtract
        // the removed height: that is only correct when the row's top is
        // exactly at the viewport bottom. At the top or middle of a long
        // message it overscrolls past the collapsed bubble. The same anchor is
        // used for expansion, with the full target height, so a bottom-pinned
        // prompt reveals its beginning below the top fade instead of above it.
        let Some(item_bounds) = self.list.bounds_for_item(row_ix) else {
            return;
        };
        let viewport = self.list.viewport_bounds();
        let initial_top = f32::from(item_bounds.top());
        // Keep a newly revealed bubble below the transcript's top fade band. A
        // 12px inset alone still leaves the first lines washed into the edge
        // fade when the expanded row started above view.
        let viewport_top = f32::from(viewport.top()) + Theme::TRANSCRIPT_FADE_BAND + 28.0;
        let target_height = if currently_open { collapsed_h } else { full_h };
        let viewport_bottom = f32::from(viewport.bottom()) - target_height - 12.0;
        let target_top = if viewport_bottom >= viewport_top {
            initial_top.clamp(viewport_top, viewport_bottom)
        } else {
            viewport_top
        };
        let needs_scroll = (target_top - initial_top).abs() > 0.5;

        if needs_scroll {
            if reduced_motion {
                if let Some(current) = self.list.bounds_for_item(row_ix) {
                    self.list
                        .scroll_by(px(f32::from(current.top()) - target_top));
                }
            } else {
                self.user_collapse_scroll = Some(UserCollapseScroll {
                    started_at: Instant::now(),
                    duration_ms,
                    height_delta: (full_h - collapsed_h).max(0.0),
                    row_ix,
                    initial_top,
                    target_top,
                });
            }
        }
    }

    fn cancel_user_hold(&mut self) {
        self.user_hold_token = self.user_hold_token.wrapping_add(1);
        self.user_hold_task = None;
    }

    /// Arm a long-press toggle instead of using double-click. Releasing before
    /// the threshold preserves an ordinary click/selection gesture; moving
    /// cancels the timer so drag selection never unexpectedly toggles the
    /// message.
    fn arm_user_hold(
        &mut self,
        row_id: SharedString,
        row_ix: usize,
        collapsed_h: f32,
        measured_h: Rc<Cell<f32>>,
        selection_key: Arc<str>,
        cx: &mut Context<Self>,
    ) {
        const USER_HOLD_DELAY: Duration = Duration::from_millis(360);
        self.cancel_user_hold();
        self.user_hold_token = self.user_hold_token.wrapping_add(1);
        let token = self.user_hold_token;
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(USER_HOLD_DELAY).await;
            this.update(cx, |this, cx| {
                if this.user_hold_token != token {
                    return;
                }
                this.user_hold_task = None;
                crate::markdown::selection::clear_if_owner(&selection_key);
                this.toggle_user_fold(
                    row_id,
                    row_ix,
                    collapsed_h,
                    measured_h.get().max(collapsed_h),
                    motion::reduced_motion(cx),
                );
                cx.notify();
            })
            .ok();
        });
        self.user_hold_task = Some(task);
    }

    fn step_user_collapse_scroll(&mut self, cx: &mut Context<Self>) {
        let Some(scroll) = self.user_collapse_scroll.as_ref() else {
            return;
        };
        let started_at = scroll.started_at;
        let duration_ms = scroll.duration_ms;
        let height_delta = scroll.height_delta;
        let row_ix = scroll.row_ix;
        let initial_top = scroll.initial_top;
        let target_top = scroll.target_top;
        let raw =
            (started_at.elapsed().as_secs_f32() / (duration_ms as f32 / 1000.0)).clamp(0.0, 1.0);
        let spec = user_resize_spec(height_delta);
        let progress = spec.progress(raw);
        let desired_top = motion::lerp(initial_top, target_top, progress);
        if let Some(current) = self.list.bounds_for_item(row_ix) {
            // `scroll_by(+x)` moves content up, so correcting current minus
            // desired keeps the row on the interpolated screen-space path.
            let correction = f32::from(current.top()) - desired_top;
            if correction.abs() > 0.1 {
                self.list.scroll_by(px(correction));
            }
        }
        if raw >= 1.0 {
            self.user_collapse_scroll = None;
            self.last_scroll_distance = self.distance_from_bottom();
            self.show_jump_button =
                jump_visibility(self.show_jump_button, self.last_scroll_distance);
        }
        cx.notify();
    }

    /// A group fold with the last "toggle all" press standing in for rows the
    /// user has not toggled since.
    fn fold(&self, row_id: &str) -> FoldState {
        let mut fold = self.folds.get(row_id).copied().unwrap_or_default();
        fold.open = fold.open.or(self.bulk_tool_details);
        fold
    }

    /// Expand every tool group and tool detail in the chat, or collapse them
    /// all when the previous press expanded. Earlier clicks are forgotten so
    /// every row follows the new state.
    pub fn toggle_all_tool_details(&mut self, cx: &mut Context<Self>) {
        let open = !self.bulk_tool_details.unwrap_or(false);
        self.bulk_tool_details = Some(open);
        for fold in self
            .folds
            .values_mut()
            .chain(self.tool_details.values_mut())
        {
            fold.open = None;
        }
        // Compact work folds mount their bodies as rows, so re-split.
        self.last_source = None;
        self.sync(cx);
        self.list.remeasure();
        cx.notify();
    }

    fn toggle_fold(
        &mut self,
        row_id: SharedString,
        open_height: f32,
        auto_open: bool,
        cx: &mut Context<Self>,
    ) {
        let shell_ix = self.row_model.rows().iter().position(|row| {
            row.id == row_id
                && matches!(
                    row.kind,
                    RowKind::ToolGroup {
                        compact_shell: true,
                        ..
                    }
                )
        });
        // A compact shell tweens its sibling body rows, so the tween opens
        // from the body's CURRENT rendered height — including mid-tween
        // reversals — not the header's analytic chip height.
        let body_height = shell_ix.map(|ix| {
            let total = self.compact_fold_total(&row_id, ix);
            let fold = self.fold(&row_id);
            compact_body_height(fold, total, motion::reduced_motion(cx), Instant::now())
        });
        let bulk = self.bulk_tool_details;
        let now_open = {
            let entry = self.folds.entry(row_id.clone()).or_default();
            let currently_open = entry.open.or(bulk).unwrap_or(auto_open);
            entry.from = body_height.unwrap_or(if currently_open { open_height } else { 0.0 });
            entry.open = Some(!currently_open);
            entry.epoch += 1;
            entry.toggled_at = Some(Instant::now());
            !currently_open
        };
        if shell_ix.is_none() {
            return;
        }
        let reduce = motion::reduced_motion(cx);
        if now_open || reduce {
            if reduce && !now_open {
                // Instant transition — no tween, so nothing retains the body.
                if let Some(entry) = self.folds.get_mut(&row_id) {
                    entry.toggled_at = None;
                }
            }
            // Mount the folded rows so the tween has content to reveal —
            // or, under reduced motion, drop them immediately on close.
            self.last_source = None;
            self.sync(cx);
        } else {
            // The body stays mounted through the close tween; sweep it out
            // of the row list once the retention window elapses.
            self.compact_fold_settle = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(FOLD_TWEEN_WINDOW + Duration::from_millis(50))
                    .await;
                this.update(cx, |this, cx| {
                    this.last_source = None;
                    this.sync(cx);
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// A folded body row's natural height as measured by its prepaint probe;
    /// zero until the row's first paint lands the measurement.
    fn compact_fold_height(&self, row_id: &SharedString) -> f32 {
        self.compact_fold_heights
            .get(row_id)
            .map_or(0.0, |cell| cell.get())
    }

    /// Total natural height of the contiguous body rows following a compact
    /// shell header (`shell_ix` is the header's row index).
    fn compact_fold_total(&self, work_id: &SharedString, shell_ix: usize) -> f32 {
        self.row_model
            .rows()
            .iter()
            .skip(shell_ix + 1)
            .take_while(|row| row.compact_fold.as_ref() == Some(work_id))
            .map(|row| self.compact_fold_height(&row.id))
            .sum()
    }

    // ---- attachment read-back (user-attachments.tsx + transcript cache) ----

    /// Shield the open transcript's attachments from image-cache eviction —
    /// rebuilt on every row sync so a chat switch swaps the set. Without it,
    /// budget pressure evicted thumbnails still on screen (the list caches
    /// rendered rows, so a visible image's LRU tick goes stale).
    fn refresh_protected_attachments(&self, cx: &Context<Self>) {
        // The protected set is GLOBAL and replaced wholesale — an override
        // instance writing it would clobber the primary transcript's keys.
        if self.doc_override.is_some() {
            return;
        }
        for row in self.row_model.rows() {
            if let RowKind::User { attachments, .. } = &row.kind
                && !attachments.is_empty()
            {
                let paths: Vec<&str> = attachments.iter().map(|att| att.path.as_str()).collect();
                crate::attachments::show_sent(&row.entry_id, &paths);
            }
        }
        crate::attachments::protect_attachments(self.protected_attachment_keys(cx));
    }

    fn protected_attachment_keys(&self, cx: &Context<Self>) -> HashSet<(String, String)> {
        let devices = self.attachment_device_ids(cx);
        let mut keys = std::collections::HashSet::new();
        for row in self.row_model.rows() {
            if let RowKind::InputChip { answered, .. } = &row.kind {
                for file in answered.iter().flat_map(|item| &item.files) {
                    let here = crate::attachments::SENT_HERE;
                    for dev in devices.iter().map(String::as_str).chain([here]) {
                        keys.insert((dev.to_owned(), file.path.clone()));
                    }
                }
            }
            // Generated images use bounded LRU retention, not history-wide protection.
            if let RowKind::User {
                attachments,
                mentions,
                ..
            } = &row.kind
            {
                let chipped = mentions
                    .iter()
                    .filter(|span| span.kind == crate::composer::ChipKind::Image)
                    .filter_map(|span| span.upload.as_ref().map(|path| path.to_string()));
                for path in attachments
                    .iter()
                    .map(|att| att.path.clone())
                    .chain(chipped)
                {
                    for dev in &devices {
                        keys.insert((dev.clone(), path.clone()));
                    }
                    keys.insert((crate::attachments::SENT_HERE.to_owned(), path));
                }
            }
        }
        keys
    }

    /// Devices that may own a user message's attachment files: the chat's host
    /// device (uploads targeted it) plus this device (zuse's
    /// `uniqueIds([attachmentDeviceId, m.device_id])`).
    fn attachment_device_ids(&self, cx: &Context<Self>) -> Vec<String> {
        // `selected_chat_row` belongs to the PRIMARY transcript's chat — an
        // override instance has no chat row, so it claims no devices (its
        // thumbnails degrade to placeholders instead of guessing).
        if self.doc_override.is_some() {
            return Vec::new();
        }
        let state = self.state.read(cx);
        let mut ids = Vec::new();
        if let Some(chat) = state.selected_chat_row() {
            ids.push(chat.device_id.clone());
        }
        if let Some(local) = state.local_device_id.clone()
            && !ids.contains(&local)
        {
            ids.push(local);
        }
        ids
    }

    fn generated_attachment_device_ids(&self, owner: &str, cx: &Context<Self>) -> Vec<String> {
        let mut fallback = self.attachment_device_ids(cx);
        if let Some(local) = &self.state.read(cx).local_device_id {
            fallback.push(local.clone());
        }
        generated_image_devices(owner, &fallback)
    }

    /// Effective load state for one attachment across its candidate devices:
    /// first Loaded source wins; otherwise loads are (re)claimed and the
    /// snapshot degrades Loading → Error with a scheduled retry wake-up.
    fn attachment_state(
        &mut self,
        device_ids: &[String],
        path: &str,
        expected_raster_mime: Option<&str>,
        cx: &mut Context<Self>,
    ) -> crate::attachments::AttachmentSnapshot {
        use crate::attachments::{
            AttachmentKey, AttachmentSnapshot, attachment_snapshot_for, begin_load_for,
        };
        // A picture sent from here is here, whatever its computer does.
        let here = crate::attachments::SENT_HERE;
        for dev in device_ids.iter().map(String::as_str).chain([here]) {
            if let AttachmentSnapshot::Loaded(image) =
                attachment_snapshot_for(&AttachmentKey::new(dev, path, expected_raster_mime))
            {
                return AttachmentSnapshot::Loaded(image);
            }
        }
        // Only the attached computer serves a chat's files. Saved history
        // shows them as waiting for it, and they load once it attaches.
        if self.state.read(cx).engine().is_none() {
            return AttachmentSnapshot::Error {
                retry_in: Duration::MAX,
            };
        }
        let mut any_loading = false;
        let mut min_retry: Option<Duration> = None;
        for dev in device_ids {
            if begin_load_for(&AttachmentKey::new(dev, path, expected_raster_mime)) {
                self.spawn_attachment_load(
                    dev.clone(),
                    path.to_string(),
                    expected_raster_mime.map(str::to_owned),
                    cx,
                );
            }
            match attachment_snapshot_for(&AttachmentKey::new(dev, path, expected_raster_mime)) {
                AttachmentSnapshot::Loaded(image) => return AttachmentSnapshot::Loaded(image),
                AttachmentSnapshot::Loading => {
                    // Generated assets try the owner first, falling back only
                    // after failure. Repainting never launches duplicate reads.
                    if expected_raster_mime.is_some() {
                        return AttachmentSnapshot::Loading;
                    }
                    any_loading = true;
                }
                AttachmentSnapshot::Error { retry_in } => {
                    min_retry = Some(min_retry.map_or(retry_in, |m| m.min(retry_in)));
                }
            }
        }
        if any_loading {
            return AttachmentSnapshot::Loading;
        }
        match min_retry {
            Some(retry_in) => {
                if let Some(dev) = device_ids.first() {
                    self.schedule_attachment_retry((dev.clone(), path.to_string()), retry_in, cx);
                }
                AttachmentSnapshot::Error { retry_in }
            }
            // No candidate devices at all — the "unavailable" thumb, no retry.
            None => AttachmentSnapshot::Error {
                retry_in: Duration::MAX,
            },
        }
    }

    fn spawn_attachment_load(
        &mut self,
        device_id: String,
        path: String,
        expected_raster_mime: Option<String>,
        cx: &mut Context<Self>,
    ) {
        use crate::attachments::{
            AttachmentKey, read_attachment_image, store_error_for, store_loaded_for,
        };
        let key = AttachmentKey::new(&device_id, &path, expected_raster_mime.as_deref());
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            store_error_for(&key);
            return;
        };
        let local = self.state.read(cx).local_device_id.clone();
        // Relay-forward only for a genuinely remote owner; the local device's
        // files are served directly.
        let target = (local.as_deref() != Some(device_id.as_str())).then(|| device_id.clone());
        let claim = crate::attachments::AttachmentLoadGuard(key.clone());
        let task_key = key.clone();
        let chat = self.chat_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let _claim = claim;
            let loaded =
                if path.to_ascii_lowercase().ends_with(".pdf") && expected_raster_mime.is_none() {
                    match crate::attachments::read_attachment_bytes(
                        &engine,
                        cx.background_executor(),
                        target.as_deref(),
                        &path,
                        None,
                    )
                    .await
                    {
                        Some((name, _, bytes)) => {
                            let bytes = Arc::new(bytes);
                            let page_bytes = bytes.clone();
                            let page = cx
                                .background_executor()
                                .spawn(async move {
                                    crate::attachments::render_pdf_page(page_bytes, 0, 256.0)
                                })
                                .await;
                            page.map(|(png, _)| {
                                (
                                    name,
                                    Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png)),
                                    Some(bytes),
                                )
                            })
                        }
                        None => None,
                    }
                } else {
                    read_attachment_image(
                        &engine,
                        cx.background_executor(),
                        target.as_deref(),
                        &path,
                        expected_raster_mime.as_deref(),
                    )
                    .await
                    .map(|loaded| (loaded.name, loaded.image, None))
                };
            let mut recent_pdf = None;
            match loaded {
                Some((name, image, bytes)) => {
                    if let Some(bytes) = bytes {
                        recent_pdf = Some(RecentPdf {
                            chat_id: chat.clone(),
                            device_id,
                            path,
                            name: name.clone(),
                            bytes,
                        });
                    }
                    store_loaded_for(&task_key, name.into(), image);
                }
                None => store_error_for(&task_key),
            }
            this.update(cx, |transcript, cx| {
                if transcript.chat_id == chat && recent_pdf.is_some() {
                    transcript.recent_pdf = recent_pdf;
                }
                transcript.attachment_loads.remove(&task_key);
                cx.notify();
            })
            .ok();
        });
        self.attachment_loads.insert(key, task);
    }

    /// One wake-up per errored source: after the backoff elapses, a notify
    /// re-renders the thumb, whose `begin_load` then claims the retry.
    fn schedule_attachment_retry(
        &mut self,
        key: (String, String),
        delay: Duration,
        cx: &mut Context<Self>,
    ) {
        if delay == Duration::MAX || self.attachment_retries.contains_key(&key) {
            return;
        }
        let wake = key.clone();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(delay + Duration::from_millis(60))
                .await;
            this.update(cx, |transcript, cx| {
                transcript.attachment_retries.remove(&wake);
                cx.notify();
            })
            .ok();
        });
        self.attachment_retries.insert(key, task);
    }

    fn dismiss_sent_pdf(&mut self) {
        self.sent_pdf = None;
        self.sent_pdf_opening = false;
        self.sent_pdf_generation = self.sent_pdf_generation.wrapping_add(1);
    }

    /// Open a sent image chip's upload full size, as its thumbnail did. An
    /// image still loading opens on a later click.
    fn open_chip_image(
        &mut self,
        path: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let device_ids = self.attachment_device_ids(cx);
        if let crate::attachments::AttachmentSnapshot::Loaded(image) =
            self.attachment_state(&device_ids, path, None, cx)
        {
            let preview = crate::attachments::PreviewImage::new(image.name, image.image.clone());
            self.dismiss_sent_pdf();
            self.attachment_preview_return_focus = window.focused(cx);
            preview.viewer.reset();
            self.attachment_preview = Some(preview);
            window.focus(&self.attachment_preview_focus, cx);
            cx.notify();
        }
    }

    /// Open `items[index]` in the lightbox, able to step through the rest.
    fn open_gallery(
        &mut self,
        items: Vec<crate::attachments::PreviewImage>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = items
            .into_iter()
            .map(|preview| GalleryEntry {
                source: None,
                preview: Some(preview),
            })
            .collect();
        self.open_gallery_entries(entries, index, window, cx);
    }

    /// Open a gallery whose entries may still need their full image read.
    /// The lightbox appears once the chosen entry has loaded.
    fn open_gallery_entries(
        &mut self,
        entries: Vec<GalleryEntry>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_gallery_with_fallback(entries, index, None, window, cx);
    }

    /// Open the lightbox on `entries`. `failure_fallback`, when given, is the
    /// file to open in a tab if the first image cannot be read: the tab shows
    /// why with a retry, so the click is never silent.
    fn open_gallery_with_fallback(
        &mut self,
        entries: Vec<GalleryEntry>,
        index: usize,
        failure_fallback: Option<(String, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index >= entries.len() {
            return;
        }
        self.gallery_failure_fallback = failure_fallback;
        self.close_diagram_zoom(cx);
        self.dismiss_sent_pdf();
        self.attachment_preview = None;
        self.attachment_preview_return_focus = window.focused(cx);
        self.attachment_gallery = entries;
        self.attachment_gallery_index = index;
        self.gallery_opening = true;
        self.resolve_gallery(window, cx);
        cx.notify();
    }

    /// Show the gallery's current entry once its image is available, reading
    /// it if needed. Until then the lightbox keeps the previous image.
    fn resolve_gallery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A preview opened from elsewhere (or a closed lightbox) ends the
        // gallery, so a late load never replaces what the user looks at.
        let foreign = match &self.attachment_preview {
            Some(shown) => !self.attachment_gallery.iter().any(|entry| {
                entry
                    .preview
                    .as_ref()
                    .is_some_and(|item| Arc::ptr_eq(&item.image, &shown.image))
            }),
            None => !self.gallery_opening,
        };
        if foreign {
            self.attachment_gallery.clear();
            self.gallery_opening = false;
            self.gallery_failure_fallback = None;
            return;
        }
        let index = self.attachment_gallery_index;
        let Some(entry) = self.attachment_gallery.get(index) else {
            return;
        };
        let preview = match (&entry.preview, &entry.source) {
            (Some(preview), _) => preview.clone(),
            (None, Some((devices, path))) => {
                let (devices, path) = (devices.clone(), path.clone());
                match self.attachment_state(&devices, &path, None, cx) {
                    crate::attachments::AttachmentSnapshot::Loaded(image) => {
                        let preview =
                            crate::attachments::PreviewImage::new(image.name, image.image);
                        self.attachment_gallery[index].preview = Some(preview.clone());
                        preview
                    }
                    crate::attachments::AttachmentSnapshot::Loading => return,
                    // Nothing to show: an unopened gallery is dropped.
                    crate::attachments::AttachmentSnapshot::Error { .. } => {
                        if self.gallery_opening {
                            self.gallery_opening = false;
                            self.attachment_gallery.clear();
                            if let Some((path, session)) = self.gallery_failure_fallback.take() {
                                self.open_in_file_tab(path, session, window, cx);
                            }
                        }
                        return;
                    }
                }
            }
            (None, None) => return,
        };
        let current = self
            .attachment_preview
            .as_ref()
            .is_some_and(|shown| Arc::ptr_eq(&shown.image, &preview.image));
        if !current {
            preview.viewer.reset();
            self.attachment_preview = Some(preview);
            self.gallery_failure_fallback = None;
            if std::mem::take(&mut self.gallery_opening) {
                window.focus(&self.attachment_preview_focus, cx);
            }
            cx.notify();
        }
    }

    fn open_sent_pdf(
        &mut self,
        path: String,
        thumbnail: crate::attachments::PreviewImage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let engine = self.state.read(cx).engine().cloned();
        let devices = self.attachment_device_ids(cx);
        let local = self.state.read(cx).local_device_id.clone();
        let chat = self.chat_id.clone();
        self.close_diagram_zoom(cx);
        self.sent_pdf_generation = self.sent_pdf_generation.wrapping_add(1);
        let generation = self.sent_pdf_generation;
        self.sent_pdf = None;
        self.sent_pdf_opening = true;
        self.attachment_gallery.clear();
        self.attachment_preview_return_focus = window.focused(cx);
        self.attachment_preview = Some(thumbnail);
        window.focus(&self.attachment_preview_focus, cx);
        cx.notify();
        let cached = self.recent_pdf.as_ref().and_then(|pdf| {
            (pdf.chat_id == chat && pdf.path == path && devices.contains(&pdf.device_id))
                .then(|| (pdf.name.clone(), pdf.bytes.clone()))
        });
        cx.spawn(async move |this, cx| {
            let mut file = cached;
            if file.is_none()
                && let Some(engine) = engine
            {
                for device in devices {
                    let target =
                        (local.as_deref() != Some(device.as_str())).then_some(device.as_str());
                    if let Some((name, _, bytes)) = crate::attachments::read_attachment_bytes(
                        &engine,
                        cx.background_executor(),
                        target,
                        &path,
                        None,
                    )
                    .await
                    {
                        file = Some((name, Arc::new(bytes)));
                        break;
                    }
                }
            }
            if let Some((name, bytes)) = file {
                let name = crate::attachments::attachment_display_name(&name).to_owned();
                let render_bytes = bytes.clone();
                let rendered = cx
                    .background_executor()
                    .spawn(
                        async move { crate::attachments::render_pdf_page(render_bytes, 0, 1600.0) },
                    )
                    .await;
                if let Some((png, pages)) = rendered {
                    let _ = this.update(cx, |this, cx| {
                        if this.sent_pdf_generation != generation || this.chat_id != chat {
                            return;
                        }
                        let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, png);
                        this.attachment_preview = Some(crate::attachments::PreviewImage::new(
                            name.clone(),
                            Arc::new(image),
                        ));
                        this.sent_pdf = Some(SentPdfPreview {
                            name,
                            bytes,
                            index: 0,
                            pages,
                        });
                        this.sent_pdf_opening = false;
                        cx.notify();
                    });
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.sent_pdf_generation == generation && this.chat_id == chat {
                    crate::toast::show(
                        cx,
                        crate::toast::ToastKind::Error,
                        "Couldn't load the full PDF. Showing the thumbnail instead.",
                    );
                }
            });
        })
        .detach();
    }

    fn step_sent_pdf(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(pdf) = self.sent_pdf.as_mut() else {
            return;
        };
        let index = pdf.index as isize + step;
        if index < 0 || index >= pdf.pages as isize {
            return;
        }
        let (name, bytes, index) = (pdf.name.clone(), pdf.bytes.clone(), index as usize);
        self.sent_pdf_generation = self.sent_pdf_generation.wrapping_add(1);
        let generation = self.sent_pdf_generation;
        cx.spawn(async move |this, cx| {
            let rendered = cx
                .background_executor()
                .spawn(async move { crate::attachments::render_pdf_page(bytes, index, 1600.0) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.sent_pdf_generation != generation || this.sent_pdf.is_none() {
                    return;
                }
                if let Some((png, _)) = rendered {
                    this.sent_pdf.as_mut().unwrap().index = index;
                    let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, png);
                    this.attachment_preview =
                        Some(crate::attachments::PreviewImage::new(name, Arc::new(image)));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Move the open gallery by `step` images, stopping at either end.
    fn step_gallery(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.attachment_gallery_index as isize + step;
        if target < 0 || target as usize >= self.attachment_gallery.len() {
            return;
        }
        self.attachment_gallery_index = target as usize;
        self.resolve_gallery(window, cx);
        cx.notify();
    }

    /// Whether an attachment ref is still crossing to the chat's host, and
    /// how far along it is. Two ref shapes mean "still crossing": the queued
    /// flow's `pending://` (bytes ship engine-side after the send; the host
    /// rewrites the ref to an absolute path once they land and the run
    /// starts) and the legacy echo's synthetic `pending/`. Percent sources, in
    /// order: this attachment's own relay transfer (`WatchTransfers`, by the
    /// uploadId its ref names — the leg that actually takes time), else the
    /// send-wide staging/legacy upload percent. Neither → no number, so a
    /// ring never shows one that isn't a real transfer position (2026-08-20
    /// report: the staging-only percent blinked out in ~100ms and lied about
    /// the slow part).
    fn upload_status(&self, path: &str, cx: &Context<Self>) -> (bool, Option<u8>) {
        let sending = path.starts_with("pending://") || path.starts_with("pending/");
        let upload_id = path
            .strip_prefix("pending://")
            .and_then(|rest| rest.split_once('/'))
            .map(|(id, _)| id);
        let percent = upload_id
            .and_then(|id| self.state.read(cx).transfer_percent(id))
            .or_else(|| {
                sending
                    .then(|| self.state.read(cx).upload_progress_percent())
                    .flatten()
            });
        (sending, percent)
    }

    /// What a sent bubble's attachment chips show beyond their label: the
    /// progress of an upload still crossing to the host in place of the icon
    /// (the strip's thumbnails used to carry it), a warning for an image that
    /// can't be read back, and a click target opening a loaded image.
    fn chip_overlays(
        &mut self,
        row_id: &SharedString,
        mentions: &[crate::composer::SentMentionSpan],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<ChipOverlay> {
        use crate::attachments::AttachmentSnapshot;
        let is_link =
            |span: &crate::composer::SentMentionSpan| span.kind == crate::composer::ChipKind::Link;
        if mentions
            .iter()
            .all(|span| span.upload.is_none() && !is_link(span))
        {
            return Vec::new();
        }
        let device_ids = self.attachment_device_ids(cx);
        let mut overlays = Vec::new();
        for (ix, span) in mentions.iter().enumerate() {
            // A web link opens in the browser.
            if is_link(span) {
                overlays.push(ChipOverlay {
                    range: span.range.clone(),
                    open: Some(span.path.clone()),
                    status: None,
                    link: true,
                });
                continue;
            }
            let Some(upload) = &span.upload else {
                continue;
            };
            let (sending, percent) = self.upload_status(upload, cx);
            let mut status = sending.then(|| match percent {
                Some(pct) => crate::loaders::upload_progress_arc(
                    pct,
                    CHIP_STATUS_SIZE,
                    theme.text_muted.opacity(0.35),
                    theme.text,
                ),
                None => crate::loaders::mini_glyph_spinner(
                    format!("chip-sending-{row_id}-{ix}"),
                    2.0,
                    theme.loader_glyph(),
                    cx.entity_id(),
                    cx,
                )
                .into_any_element(),
            });
            let mut open = None;
            if span.kind == crate::composer::ChipKind::Image {
                // Loading here keeps the image ready for a click, as the
                // strip's thumbnail did.
                match self.attachment_state(&device_ids, upload, None, cx) {
                    AttachmentSnapshot::Loaded(_) => open = Some(upload.clone()),
                    AttachmentSnapshot::Error { .. } if !sending => {
                        status = Some(
                            crate::icons::icon(crate::icons::DANGER_TRIANGLE)
                                .size(px(CHIP_STATUS_SIZE - 2.0))
                                .text_color(theme.text_muted)
                                .into_any_element(),
                        );
                    }
                    _ => {}
                }
            }
            if open.is_some() || status.is_some() {
                overlays.push(ChipOverlay {
                    range: span.range.clone(),
                    open,
                    status,
                    link: false,
                });
            }
        }
        overlays
    }

    // ---- tool-call image previews + the image context menu ----

    fn tool_images_of(this: &mut Self) -> &mut crate::tool_images::ToolImages {
        &mut this.tool_images
    }

    /// The chat whose agent produced these rows (a subagent tab borrows the
    /// selected chat's host and cwd).
    fn image_host(&self, cx: &gpui::App) -> (Option<String>, Option<String>) {
        let state = self.state.read(cx);
        let chat = self
            .chat_id
            .as_deref()
            .and_then(|id| state.chats.iter().find(|chat| chat.id == id))
            .or_else(|| state.selected_chat_row());
        (
            chat.map(|chat| chat.device_id.clone()),
            chat.and_then(|chat| chat.cwd.clone()),
        )
    }

    /// Hold the previews of every chip whose body is mounted; release the
    /// rest. Returns `(absolute path, thumb)` lists per chip index.
    fn hold_tool_images(
        &mut self,
        row_id: &SharedString,
        tools: &[ToolItem],
        opens: &[bool],
        folds: &[FoldState],
        cx: &mut Context<Self>,
    ) -> Vec<Option<Vec<(String, crate::tool_images::Thumb)>>> {
        if !tools.iter().any(chip_has_images) {
            return vec![None; tools.len()];
        }
        let (device, cwd) = self.image_host(cx);
        let loader = crate::tool_images::Loader {
            engine: self.state.read(cx).engine().cloned(),
            local_device: self.state.read(cx).local_device_id.clone(),
        };
        tools
            .iter()
            .enumerate()
            .map(|(ix, tool)| {
                if !chip_has_images(tool) {
                    return None;
                }
                let chip = SharedString::from(format!("{row_id}#d{ix}"));
                let tweening = folds[ix].epoch > 0
                    && folds[ix]
                        .toggled_at
                        .is_some_and(|at| at.elapsed() < FOLD_TWEEN_WINDOW);
                if !opens[ix] && !tweening {
                    self.tool_images.release(&chip, Self::tool_images_of, cx);
                    return None;
                }
                let keys: Vec<_> = tool
                    .images
                    .iter()
                    .map(|path| crate::tool_images::ImageKey {
                        device: device.clone().unwrap_or_default(),
                        path: crate::tool_images::resolve_path(path, cwd.as_deref()),
                    })
                    .collect();
                let paths: Vec<String> = keys.iter().map(|key| key.path.clone()).collect();
                let loader = if device.is_some() {
                    &loader
                } else {
                    &crate::tool_images::Loader {
                        engine: None,
                        local_device: None,
                    }
                };
                let thumbs = self
                    .tool_images
                    .hold(&chip, keys, loader, Self::tool_images_of, cx);
                Some(paths.into_iter().zip(thumbs).collect())
            })
            .collect()
    }

    /// Rows left the transcript (compact fold settled, history rebuilt):
    /// their chips' previews start the release grace.
    fn release_departed_tool_images(&mut self, cx: &mut Context<Self>) {
        if self.tool_images.is_idle() {
            return;
        }
        let live: HashSet<&str> = self
            .row_model
            .rows()
            .iter()
            .filter(|row| {
                matches!(
                    row.kind,
                    RowKind::ToolGroup { .. }
                        | RowKind::ImageGeneration { .. }
                        | RowKind::Markdown { .. }
                        | RowKind::LiveMarkdown { .. }
                )
            })
            .map(|row| row.id.as_ref())
            .collect();
        self.tool_images
            .retain_rows(|row| live.contains(row), Self::tool_images_of, cx);
    }

    fn render_tool_image_strip(
        &self,
        chip: &SharedString,
        images: Vec<(String, crate::tool_images::Thumb)>,
        collapses: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::tool_images::Thumb;
        let devices: Rc<[String]> = self.image_host(cx).0.into_iter().collect();
        let paths: Rc<[String]> = images.iter().map(|(path, _)| path.clone()).collect();
        let frames = images.into_iter().enumerate().map(|(ix, (path, thumb))| {
            let name = SharedString::from(file_badge_name(&path).to_owned());
            let width = match &thumb {
                Thumb::Ready { aspect, .. } => {
                    (TOOL_IMAGE_HEIGHT * aspect).clamp(48.0, TOOL_IMAGE_MAX_WIDTH)
                }
                _ => TOOL_IMAGE_HEIGHT * 4.0 / 3.0,
            };
            let menu_devices = devices.clone();
            let gallery_devices = devices.clone();
            let gallery_paths = paths.clone();
            let ready = matches!(thumb, Thumb::Ready { .. });
            let frame = div()
                .id(SharedString::from(format!("{chip}-img{ix}")))
                .w(px(width))
                .h(px(TOOL_IMAGE_HEIGHT))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(16.0))
                .overflow_hidden()
                .border_1()
                .border_color(crate::theme::hairline(0.07))
                .bg(crate::theme::ink(0.035))
                .aria_label(name.clone())
                .when(ready, |frame| {
                    frame
                        .cursor_pointer()
                        .role(gpui::Role::Button)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            let entries = gallery_paths
                                .iter()
                                .map(|path| GalleryEntry {
                                    source: Some((gallery_devices.to_vec(), path.clone())),
                                    preview: None,
                                })
                                .collect();
                            this.open_gallery_entries(entries, ix, window, cx);
                        }))
                })
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_image_menu(
                            path.clone(),
                            menu_devices.to_vec(),
                            event.position,
                            window,
                            cx,
                        );
                    }),
                );
            match thumb {
                // Explicit dims: img layout honors intrinsic aspect over a
                // percent height (see the attachment strip).
                Thumb::Ready { image, .. } => frame.child(
                    img(image)
                        .w(px(width - 2.0))
                        .h(px(TOOL_IMAGE_HEIGHT - 2.0))
                        .rounded(px(15.0))
                        .object_fit(ObjectFit::Contain),
                ),
                Thumb::Loading => frame
                    .text_size(px(TOOL_TEXT_SIZE))
                    .text_color(theme.text_faint)
                    .child(tr(cx, msg::chat::image_gallery_loading)),
                Thumb::Failed => frame
                    .flex_col()
                    .gap(px(4.0))
                    .px(px(12.0))
                    .text_size(px(TOOL_TEXT_SIZE))
                    .text_color(theme.text_faint)
                    .child(tr(cx, msg::chat::image_gallery_unavailable))
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .child(SensitiveText::new(name)),
                    ),
            }
        });
        div()
            .h(px(TOOL_IMAGE_STRIP_HEIGHT))
            .flex_none()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(DETAIL_SEPARATOR))
                    .flex_none()
                    .when(!collapses, |line| line.bg(crate::theme::hairline(0.06))),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{chip}-images")))
                    .h(px(TOOL_IMAGE_HEIGHT + 2.0 * TOOL_IMAGE_PAD))
                    .py(px(TOOL_IMAGE_PAD))
                    .when(!collapses, |strip| strip.px(px(TOOL_IMAGE_PAD)))
                    .flex()
                    .flex_row()
                    .gap(px(TOOL_IMAGE_PAD))
                    .overflow_x_scroll()
                    .children(frames),
            )
            .into_any_element()
    }

    /// Open the image menu at the pointer. `devices` are the candidate owners
    /// of `path`, tried in order when copying the image.
    fn open_image_menu(
        &mut self,
        path: String,
        devices: Vec<String>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.image_menu.open(ImageMenu {
            path,
            devices,
            position,
            active: None,
        });
        window.focus(&self.image_menu_focus, cx);
        cx.notify();
    }

    fn close_image_menu(&mut self, cx: &mut Context<Self>) {
        if self.image_menu.begin_close() {
            crate::popover::reap_popup(cx, |this: &mut Self| &mut this.image_menu);
            cx.notify();
        }
    }

    fn image_menu_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        use crate::popover::MenuKey;
        let Some(menu) = self.image_menu.open_mut() else {
            return;
        };
        match crate::popover::classify_key(
            &event.keystroke.key,
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        ) {
            MenuKey::Escape => self.close_image_menu(cx),
            MenuKey::Up => menu.active = crate::popover::menu_step(menu.active, 2, -1),
            MenuKey::Down => menu.active = crate::popover::menu_step(menu.active, 2, 1),
            MenuKey::Enter => {
                if let Some(action) = menu.active {
                    self.dispatch_image_menu(action, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn dispatch_image_menu(&mut self, action: usize, cx: &mut Context<Self>) {
        let Some(menu) = self.image_menu.as_open() else {
            return;
        };
        let (path, devices) = (menu.path.clone(), menu.devices.clone());
        self.close_image_menu(cx);
        match action {
            0 => cx.write_to_clipboard(gpui::ClipboardItem::new_string(path)),
            1 => self.copy_image(path, devices, cx),
            _ => {}
        }
    }

    /// Copy the original file (not the preview) from its owning device.
    fn copy_image(&mut self, path: String, devices: Vec<String>, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let local = self.state.read(cx).local_device_id.clone();
        self.image_copy = Some(cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            for device in &devices {
                let target = (local.as_deref() != Some(device.as_str())).then_some(device.as_str());
                if let Some((_, mime, bytes)) = crate::attachments::read_attachment_bytes(
                    &engine, &executor, target, &path, None,
                )
                .await
                {
                    let format =
                        gpui::ImageFormat::from_mime_type(&mime).unwrap_or(gpui::ImageFormat::Png);
                    // SVG is markup an agent may have written: copy the parsed,
                    // re-serialized tree (no scripts or external resources),
                    // as previews render it.
                    let bytes = if format == gpui::ImageFormat::Svg {
                        let svg = executor.spawn(async move {
                            usvg::Tree::from_data(&bytes, &crate::image_media::svg_options())
                                .map(|tree| tree.to_string(&usvg::WriteOptions::default()))
                        });
                        let Ok(svg) = svg.await else {
                            return;
                        };
                        svg.into_bytes()
                    } else {
                        bytes
                    };
                    let image = gpui::Image::from_bytes(format, bytes);
                    this.update(cx, |this, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
                        this.image_copy = None;
                    })
                    .ok();
                    return;
                }
            }
        }));
    }

    fn toggle_reaction(
        &mut self,
        entry: &str,
        text: &str,
        on_reply: bool,
        emoji: &str,
        cx: &mut Context<Self>,
    ) {
        self.reaction_menu = None;
        cx.notify();
        let Some(chat_id) = self.chat_id.clone() else {
            return;
        };
        let key = format!("{chat_id}:{entry}");
        let state = self.state.read(cx);
        let Some(intern) = state.coordinator_for_chat(&chat_id) else {
            return;
        };
        let Some(engine) = state.engine().cloned() else {
            crate::toast::show(
                cx,
                crate::toast::ToastKind::Error,
                "Connect to your Intern to react.",
            );
            return;
        };
        if !self.saving_reactions.insert(key.clone()) {
            return;
        }
        let old = crate::settings::intern_reaction(&key, cx).map(str::to_owned);
        let next = (old.as_deref() != Some(emoji)).then(|| emoji.to_string());
        let mut params = serde_json::json!(zuse_protocol::interns::InternReaction {
            chat_id,
            entry_id: entry.to_owned(),
            emoji: next.clone(),
            excerpt: text.chars().take(160).collect(),
            on_reply,
        });
        params["targetDeviceId"] = serde_json::json!(intern.config.home_device_id);
        Self::save_reaction(&key, next, cx);
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(zuse_protocol::methods::SET_INTERN_REACTION, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.saving_reactions.remove(&key);
                if result.is_err() {
                    Self::save_reaction(&key, old, cx);
                    crate::toast::show(
                        cx,
                        crate::toast::ToastKind::Error,
                        "Couldn't sync your reaction with the Intern.",
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_reaction(key: &str, emoji: Option<String>, cx: &mut Context<Self>) {
        crate::settings::update(crate::settings::SavePolicy::Debounced, cx, |s| {
            if let Some(emoji) = emoji {
                s.intern_reactions.insert(key.to_owned(), emoji);
            } else {
                s.intern_reactions.remove(key);
            }
        });
    }

    fn intern_message_actions(
        &self,
        entry: SharedString,
        text: SharedString,
        on_reply: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, Option<AnyElement>) {
        let key = format!("{}:{entry}", self.chat_id.as_deref().unwrap_or_default());
        let current = crate::settings::intern_reaction(&key, cx).map(str::to_owned);
        let open = self.reaction_menu.as_ref() == Some(&entry);
        let action = |label: &'static str, glyph| {
            let fade = format!("intern-action-{label}-{entry}");
            div()
                .id(SharedString::from(format!("intern-{label}-{entry}")))
                .role(gpui::Role::Button)
                .aria_label(label)
                .tab_index(0)
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .bg(motion::hover_blend(
                    &fade,
                    gpui::transparent_black(),
                    theme.element_hover,
                ))
                .on_hover(motion::hover_listener(fade))
                .child(
                    crate::icons::icon(glyph)
                        .size(px(16.))
                        .text_color(theme.text_muted),
                )
        };
        let excerpt = text.clone();
        let reply = action("Reply", crate::icons::REPLY)
            .tip("Reply")
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(TranscriptEvent::StageContext(intern_reply_context(&text)));
            }));
        let target = entry.clone();
        let react = action("React", crate::icons::REACT)
            .aria_expanded(open)
            .when(!open, |d| d.tip("React"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.reaction_menu = (!open).then(|| target.clone());
                cx.notify();
            }));
        let menu = open.then(|| {
            let mut card = crate::popover::popover_card(&theme.for_popup())
                .id("intern-reactions")
                .role(gpui::Role::Menu)
                .aria_label("React")
                .flex()
                .flex_row()
                .items_center()
                .rounded(px(10.))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.reaction_menu = None;
                    cx.notify();
                }));
            for &(emoji, label) in zuse_protocol::interns::REACTIONS {
                let id = entry.clone();
                let text = excerpt.clone();
                let fade = format!("intern-reaction-{label}-{entry}");
                let rest = if current.as_deref() == Some(emoji) {
                    theme.muted_fill()
                } else {
                    gpui::transparent_black()
                };
                card = card.child(
                    div()
                        .id(label)
                        .role(gpui::Role::MenuItem)
                        .aria_label(label)
                        .tab_index(0)
                        .size(px(32.))
                        .rounded_full()
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(motion::hover_blend(&fade, rest, theme.element_hover))
                        .on_hover(motion::hover_listener(fade))
                        .child(crate::icons::reaction(emoji, 21.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_reaction(&id, &text, on_reply, emoji, cx);
                        })),
                );
            }
            crate::popover::anchored_menu_above_at(
                "intern-reaction-menu",
                gpui::point(px(-78.), px(0.)),
                card.into_any_element(),
                None,
            )
        });
        let badge = current.map(|emoji| {
            div()
                .id(SharedString::from(format!("reaction-{entry}")))
                .role(gpui::Role::Button)
                .aria_label("Remove reaction")
                .tip("Remove reaction")
                .cursor_pointer()
                .rounded_full()
                .bg(theme.muted_fill())
                .px(px(6.))
                .mr(px(6.))
                .h(px(22.))
                .flex()
                .items_center()
                .child(crate::icons::reaction(&emoji, 16.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_reaction(&entry, &excerpt, on_reply, &emoji, cx)
                }))
                .into_any_element()
        });
        (
            div()
                .flex()
                .items_center()
                .child(reply)
                .child(div().relative().child(react).children(menu)),
            badge,
        )
    }

    /// Open the Fork menu under a reply's button, or close it when that
    /// press found it open. The first row starts highlighted so Enter forks
    /// into a new tab.
    fn toggle_fork_menu(
        &mut self,
        entry_id: SharedString,
        chat_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fork_menu.take_press_was_open() {
            self.close_fork_menu(cx);
            return;
        }
        self.fork_menu.open(ForkMenu {
            entry_id,
            chat_id,
            active: Some(0),
        });
        window.focus(&self.fork_menu_focus, cx);
        cx.notify();
    }

    fn close_fork_menu(&mut self, cx: &mut Context<Self>) {
        if self.fork_menu.begin_close() {
            crate::popover::reap_popup(cx, |this: &mut Self| &mut this.fork_menu);
            cx.notify();
        }
    }

    fn fork_menu_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        use crate::popover::MenuKey;
        let is_cloud = self.state.read(cx).hosted_on_cloud_computer;
        let Some(menu) = self.fork_menu.open_mut() else {
            return;
        };
        let count = ForkTarget::menu(is_cloud).len();
        match crate::popover::classify_key(
            &event.keystroke.key,
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        ) {
            MenuKey::Escape => self.close_fork_menu(cx),
            MenuKey::Up => menu.active = crate::popover::menu_step(menu.active, count, -1),
            MenuKey::Down => menu.active = crate::popover::menu_step(menu.active, count, 1),
            MenuKey::Enter => {
                if let Some(index) = menu.active {
                    self.dispatch_fork_menu(index, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn dispatch_fork_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        let is_cloud = self.state.read(cx).hosted_on_cloud_computer;
        let Some(menu) = self.fork_menu.as_open() else {
            return;
        };
        let Some((target, ..)) = ForkTarget::menu(is_cloud).get(index).copied() else {
            return;
        };
        let chat_id = menu.chat_id.clone();
        self.close_fork_menu(cx);
        cx.emit(TranscriptEvent::ForkChat { chat_id, target });
    }

    /// The Fork menu's glass card, opening upward from the button: most
    /// forks start at the latest reply, just above the composer.
    fn render_fork_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.fork_menu.get()?;
        let is_cloud = self.state.read(cx).hosted_on_cloud_computer;
        let theme = Theme::of(cx).for_popup();
        let mut card = crate::popover::popover_card(&theme)
            .id("transcript-fork-menu-card")
            .debug_selector(|| "transcript-fork-menu".into())
            .track_focus(&self.fork_menu_focus)
            .role(gpui::Role::Menu)
            .aria_label(tr(cx, msg::native::fork_chat))
            .w(px(224.0))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event, _, cx| this.fork_menu_key(event, cx)))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_fork_menu(cx)))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (index, (_, label, tooltip)) in ForkTarget::menu(is_cloud).into_iter().enumerate() {
            let id = SharedString::from(format!("transcript-fork-menu-{index}"));
            card = card.child(
                crate::popover::menu_row(&theme, menu.active == Some(index), id.clone())
                    .id(id)
                    .role(gpui::Role::MenuItem)
                    .aria_label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dispatch_fork_menu(index, cx)
                    }))
                    .tip(tooltip)
                    .tooltip_show_delay(std::time::Duration::from_millis(500))
                    .child(
                        crate::icons::icon(crate::icons::FORK)
                            .size(px(16.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(label),
            );
        }
        Some(crate::popover::anchored_menu_above(
            "transcript-fork-menu",
            card.into_any_element(),
            self.fork_menu.closing_since(),
        ))
    }

    fn render_image_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.image_menu.get()?;
        let theme = Theme::of(cx).for_popup();
        let mut card = crate::popover::popover_card(&theme)
            .id("transcript-image-menu-card")
            .track_focus(&self.image_menu_focus)
            .role(gpui::Role::Menu)
            .w(px(190.0))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event, _, cx| this.image_menu_key(event, cx)))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_image_menu(cx)))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (index, (label, icon)) in [
            ("Copy path", crate::icons::COPY),
            ("Copy image", crate::icons::FILE_IMAGE),
        ]
        .into_iter()
        .enumerate()
        {
            let id = SharedString::from(format!("transcript-image-menu-{index}"));
            card = card.child(
                crate::popover::menu_row(&theme, menu.active == Some(index), id.clone())
                    .id(id)
                    .role(gpui::Role::MenuItem)
                    .aria_label(label)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.dispatch_image_menu(index, cx)),
                    )
                    .child(
                        crate::icons::icon(icon)
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    )
                    .child(label),
            );
        }
        Some(crate::popover::menu_at(
            "transcript-image-menu",
            menu.position,
            card.into_any_element(),
            self.image_menu.closing_since(),
        ))
    }

    fn render_user_markdown(
        &mut self,
        row_id: &SharedString,
        text: &SharedString,
        measured_h: Rc<Cell<f32>>,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cached = self
            .user_markdown
            .entry(row_id.clone())
            .or_insert_with(|| (text.clone(), Arc::new(parse_full(text))));
        if cached.0 != *text {
            *cached = (text.clone(), Arc::new(parse_full(text)));
            self.render_cache.borrow_mut().invalidate_row(row_id);
        }
        let tree = cached.1.clone();
        let link = self.link_ui(cx);
        let tree = self.inline_code_tree(&tree, link.as_ref(), cx);
        let mut code = HashMap::new();
        for (ix, top) in tree.blocks.iter().enumerate() {
            if let Some(uis) = self.code_uis_for(row_id, &top.block, ix, cx) {
                code.extend(uis);
            }
        }
        let opts = RenderOptions {
            transcript: true,
            intern_reply: self.coordinator_face(cx).is_some(),
            tasks: None,
            media: None,
            row_key: row_id.clone(),
            veil: None,
            cache: (!render_cache_disabled()).then(|| self.render_cache.clone()),
            now: Instant::now(),
            copy: Some(self.copy_ui_for(row_id, cx)),
            link,
            workspace_root: {
                let state = self.state.read(cx);
                self.chat_id
                    .as_deref()
                    .and_then(|id| state.chats.iter().find(|chat| chat.id == id))
                    .or_else(|| state.selected_chat_row())
                    .and_then(|chat| chat.cwd.as_deref())
                    .map(SharedString::from)
            },
            code: Some(code),
            centered: false,
        };
        let highlight = self.code_highlight_for(row_id, &tree, None, cx);
        let entity_id = cx.entity_id();
        div()
            .min_w_0()
            .child(render::render_tree(&tree, &opts, theme, window, &|ix| {
                highlight.get(&ix).cloned().flatten()
            }))
            // Measure the natural Markdown height even behind the collapsed
            // viewport. Paragraph gaps, headings and fences all affect it.
            .on_children_prepainted(move |bounds, _, cx| {
                if let Some(bounds) = bounds.first() {
                    let height = f32::from(bounds.size.height);
                    if (measured_h.get() - height).abs() > 0.5 {
                        measured_h.set(height);
                        cx.notify(entity_id);
                    }
                }
            })
            .into_any_element()
    }

    /// The inside of a user bubble: the prompt text, clipped to
    /// [`USER_COLLAPSED_LINES`] until expanded, plus the expander chevron for
    /// prompts past the cap. Returns the bubble's children in order.
    ///
    /// The collapsed form clips a normally-laid-out text element at exactly
    /// five line boxes. Do not use gpui's `line_clamp` here: on an auto-width
    /// flex item it answers intrinsic-width probes with the truncated layout,
    /// collapsing the bubble to min-content width (one character per line).
    /// A plain height clip preserves the original bubble width calculation and
    /// never feeds measured layout back into the virtualized list.
    fn render_user_body(
        &mut self,
        row_id: &SharedString,
        row_ix: usize,
        text: SharedString,
        mentions: Arc<Vec<crate::composer::SentMentionSpan>>,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chip_overlays = self.chip_overlays(row_id, &mentions, theme, cx);
        let fold = self.user_folds.get(row_id).copied().unwrap_or_default();
        let expanded = fold.open.unwrap_or(false);
        let line_height =
            f32::from(crate::typography::ui_rems(USER_LINE_HEIGHT).to_pixels(window.rem_size()));
        let collapsed_text_h = USER_COLLAPSED_LINES as f32 * line_height;
        // Include the continuation line in the resize endpoints so removing
        // it on expansion does not make the bubble jump by a line.
        let collapsed_h = collapsed_text_h + line_height;
        let measured_h = self
            .user_heights
            .entry(row_id.clone())
            .or_insert_with(|| Rc::new(Cell::new(0.0)))
            .clone();
        let measured = measured_h.get();
        let collapsible = if measured > 0.0 {
            measured > collapsed_text_h + 0.5
        } else {
            user_message_needs_collapse(&text)
        };
        let full_h = measured_h.get().max(collapsed_h);
        if let Some(fold) = self.user_folds.get_mut(row_id) {
            // Wrapping can change with the window width while expanded.
            fold.user_expansion_height = (full_h - collapsed_h).max(0.0);
        }

        let hold_key = row_id.clone();
        let hold_height = measured_h.clone();
        let hold_selection: Arc<str> = format!("{row_id}:u").into();
        // Mention chips use source byte ranges for painting and interaction.
        // Keep that path for chip-bearing prompts; ordinary user and forwarded
        // messages share the assistant's Markdown renderer.
        let content = if mentions.is_empty() {
            self.render_user_markdown(row_id, &text, measured_h.clone(), theme, window, cx)
        } else {
            user_bubble_text(
                row_id,
                text,
                mentions,
                theme,
                measured_h.clone(),
                cx.entity_id(),
                chip_overlays,
                Rc::new(cx.listener(|this, path: &SharedString, window, cx| {
                    this.open_chip_image(path, window, cx);
                })),
            )
        };
        let body = div()
            .id(SharedString::from(format!("{row_id}-body")))
            // A long press toggles instead of double-click. A normal release
            // remains available for text selection, and pointer movement
            // cancels the pending toggle before a drag can select text.
            .when(collapsible, |el| {
                let down_key = hold_key.clone();
                let down_height = hold_height.clone();
                let down_selection = hold_selection.clone();
                el.on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.arm_user_hold(
                            down_key.clone(),
                            row_ix,
                            collapsed_h,
                            down_height.clone(),
                            down_selection.clone(),
                            cx,
                        );
                    }),
                )
                .on_mouse_up(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, _, _| {
                        this.cancel_user_hold();
                    }),
                )
                .on_mouse_up_out(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, _, _| {
                        this.cancel_user_hold();
                    }),
                )
                .on_mouse_move(cx.listener(|this, _, _, _| {
                    this.cancel_user_hold();
                }))
            })
            .child(content);
        // Height motion uses the same ease-out curve as sidebars, tool folds,
        // and pane transitions, with duration scaled to travel distance. The
        // full text remains laid out behind the clip; only the viewport over it
        // changes, so glyph wrapping never shifts.
        let duration_ms = fold
            .duration_ms
            .max(user_resize_duration_ms(full_h - collapsed_h));
        let animating = collapsible
            && fold.epoch > 0
            && fold
                .toggled_at
                .is_some_and(|at| at.elapsed() < Duration::from_millis(duration_ms + 200))
            && !motion::reduced_motion(cx);
        let ellipsis = || div().h(px(line_height)).child("...");
        let body: AnyElement = if animating {
            let from = fold.from;
            let to = if expanded { full_h } else { collapsed_h };
            let resize = user_resize_spec(full_h - collapsed_h);
            let ellipsis_h = if expanded { 0.0 } else { line_height };
            div()
                .child(div().overflow_hidden().child(body).with_animation(
                    SharedString::from(format!("{row_id}-user-resize-{}", fold.epoch)),
                    resize.animation(),
                    move |el, t| el.h(px((motion::lerp(from, to, t) - ellipsis_h).max(0.0))),
                ))
                .when(!expanded, |el| el.child(ellipsis()))
                .into_any_element()
        } else if collapsible && !expanded {
            div()
                .child(div().h(px(collapsed_text_h)).overflow_hidden().child(body))
                .child(ellipsis())
                .into_any_element()
        } else {
            body.into_any_element()
        };
        div()
            .relative()
            .child(body)
            .when(collapsible, |el| {
                el.child(self.render_user_expander(
                    row_id,
                    row_ix,
                    expanded,
                    collapsed_h,
                    measured_h,
                    theme,
                    cx,
                ))
            })
            .into_any_element()
    }

    /// "Show full prompt" under an Intern coordinator turn, and the prompt
    /// itself once opened. Collapsed by default.
    fn render_intern_prompt(
        &mut self,
        row_id: &SharedString,
        row_ix: usize,
        full: SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.intern_prompts_open.contains(row_id);
        let key = row_id.clone();
        let glyph = if open {
            crate::icons::ALT_ARROW_UP
        } else {
            crate::icons::ALT_ARROW_DOWN
        };
        let toggle = div()
            .id(SharedString::from(format!("{row_id}-full-prompt")))
            .group("intern-prompt-toggle")
            .role(gpui::Role::Button)
            .aria_label(intern_prompt_label(open))
            .aria_expanded(open)
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(crate::typography::ui_rems(12.))
            .text_color(theme.text_muted)
            .cursor_pointer()
            .hover(|s| s.text_color(theme.text))
            .child(intern_prompt_label(open))
            .child(
                crate::icons::icon(glyph)
                    .size(px(11.0))
                    .text_color(theme.text_muted)
                    .group_hover("intern-prompt-toggle", |s| s.text_color(theme.text)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.intern_prompts_open.remove(&key) {
                    this.intern_prompts_open.insert(key.clone());
                }
                this.list.remeasure_items(row_ix..row_ix + 1);
                cx.notify();
            }));
        div()
            .pt(px(6.0))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(6.0))
            .child(toggle)
            .when(open, |d| {
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .pt(px(6.0))
                        .border_t_1()
                        .border_color(theme.border)
                        .text_size(crate::typography::ui_rems(12.))
                        .line_height(crate::typography::ui_rems(18.))
                        .text_color(theme.text_muted)
                        .child(SensitiveText::new(full)),
                )
            })
            .into_any_element()
    }

    /// A plain text link aligned with the message's left edge, following the
    /// continuation ellipsis when collapsed. No pill, border, or button wash.
    fn render_user_expander(
        &mut self,
        row_id: &SharedString,
        row_ix: usize,
        expanded: bool,
        collapsed_h: f32,
        measured_h: Rc<Cell<f32>>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let toggle_key = row_id.clone();
        let glyph = if expanded {
            crate::icons::ALT_ARROW_UP
        } else {
            crate::icons::ALT_ARROW_DOWN
        };
        let label = if expanded { "Show less" } else { "Show more" };
        let button = div()
            .id(SharedString::from(format!("{row_id}-expander")))
            .group("user-message-toggle")
            .role(gpui::Role::Button)
            .aria_label(if expanded {
                "Collapse message"
            } else {
                "Expand message"
            })
            .aria_expanded(expanded)
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(crate::typography::text_md())
            .line_height(crate::typography::ui_rems(USER_LINE_HEIGHT))
            .text_color(theme.text_muted)
            .cursor_pointer()
            .hover(|s| s.text_color(theme.text))
            .child(label)
            .child(
                crate::icons::icon(glyph)
                    .size(px(12.0))
                    .text_color(theme.text_muted)
                    .group_hover("user-message-toggle", |s| s.text_color(theme.text)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_user_fold(
                    toggle_key.clone(),
                    row_ix,
                    collapsed_h,
                    measured_h.get().max(collapsed_h),
                    motion::reduced_motion(cx),
                );
                cx.notify();
            }));
        div()
            .mt(px(USER_TOGGLE_GAP))
            .flex()
            .items_start()
            .child(button)
            .into_any_element()
    }

    /// Media wiring for settled Markdown: Mermaid fences become diagrams
    /// once rendered and keep their source until then (or on failure).
    /// Local inline images open through the attachment viewer on the chat's host.
    fn diagram_media(&mut self, cx: &Context<Self>) -> render::MediaUi {
        let cache = self.diagrams.clone();
        let owner = cx.weak_entity();
        let image_owner = owner.clone();
        let media = self.diagram_media.get_or_insert_with(|| render::MediaUi {
            inline: None,
            image: Some(Rc::new(move |image, id, theme| {
                let source = image.source.clone();
                let owner = image_owner.clone();
                inline_image_link(image, id, theme)
                    .on_click(move |_, window, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            // Web images retain normal validated web navigation.
                            // Local paths must be read on the chat's device, never
                            // interpreted as paths on the desktop running the UI.
                            if let Ok(url) = crate::browser::model::transcript_address(&source) {
                                let controller = this.state.read(cx).controller();
                                let chat = this.link_source_session().unwrap_or_default();
                                if !crate::port_forward::open_in_system_browser(
                                    controller.as_ref(),
                                    &chat,
                                    &url,
                                    cx,
                                ) {
                                    cx.open_url(&url);
                                }
                                return;
                            }
                            let file = this.inline_image_file(&source, cx);
                            let path = file.path().to_owned();
                            let session = this.link_source_session();
                            if !this.open_linked_file(file, session.clone(), window, cx) {
                                this.open_in_file_tab(path, session, window, cx);
                            }
                        });
                    })
                    .into_any_element()
            })),
            diagram: Some(Rc::new(move |code, id, _theme| {
                let lookup = cache.borrow_mut().request(code, &id);
                match lookup {
                    mermaid_cache::Lookup::Pending => render::DiagramView::Source,
                    mermaid_cache::Lookup::Failed(reason) => render::DiagramView::Failed(reason),
                    mermaid_cache::Lookup::Ready(media) => {
                        let show_source = cache.borrow().source_visible(&id);
                        let body = if show_source {
                            gpui::Empty.into_any_element()
                        } else {
                            let open = owner.clone();
                            let source = media.clone();
                            crate::image_media::preview_element(
                                &media,
                                format!("{id}-image").into(),
                                move |window, cx| {
                                    let _ = open.update(cx, |this, cx| {
                                        this.open_diagram_preview(source.clone(), window, cx)
                                    });
                                },
                            )
                        };
                        let toggle = owner.clone();
                        render::DiagramView::Diagram(render::DiagramUi {
                            body,
                            show_source,
                            toggle_source: Rc::new(move |_, cx| {
                                let _ = toggle.update(cx, |this, cx| {
                                    this.diagrams.borrow_mut().toggle_source(&id);
                                    let row = mermaid_cache::frame_row(&id).to_owned();
                                    this.diagram_layout_changed(&[row.into()], cx);
                                });
                            }),
                        })
                    }
                }
            })),
        });
        media.clone()
    }

    /// Render requested diagrams one at a time off the UI thread. The loop
    /// picks its next source between renders, so rows that scrolled away in
    /// the meantime are skipped rather than queued.
    fn ensure_diagram_worker(&mut self, cx: &mut Context<Self>) {
        if self.diagram_worker.is_some() || !self.diagrams.borrow_mut().take_new_requests() {
            return;
        }
        self.diagram_worker = Some(cx.spawn(async move |this, cx| {
            loop {
                let job = this.update(cx, |this, cx| {
                    let job = this.diagrams.borrow_mut().next_job();
                    if job.is_none() {
                        this.diagram_worker = None;
                    }
                    job.map(|code| {
                        (
                            code,
                            crate::markdown::mermaid::Palette::from_theme(Theme::of(cx)),
                            crate::theme::style_generation(),
                        )
                    })
                });
                let Ok(Some((code, palette, style))) = job else {
                    return;
                };
                let source = code.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let svg = crate::markdown::mermaid::render(&source, &palette)?;
                        crate::image_media::decode_image("image/svg+xml", svg.into_bytes())
                    })
                    .await;
                if this
                    .update(cx, |this, cx| this.finish_diagram(code, style, result, cx))
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    fn finish_diagram(
        &mut self,
        code: String,
        style: u32,
        result: Result<crate::image_media::MediaImage, String>,
        cx: &mut Context<Self>,
    ) {
        let Some((rows, released)) = self.diagrams.borrow_mut().finish(code, style, result) else {
            return;
        };
        crate::image_media::release_media(released, cx);
        self.diagram_layout_changed(&rows, cx);
    }

    /// A workflow run's board (see [`crate::workflow_board`]).
    fn render_workflow_run(
        &mut self,
        row_id: &SharedString,
        tool: &ToolItem,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::workflow_board::{BoardProps, RunStatus};
        let run = workflow_run_status(tool);
        let progress = tool.call.workflow_progress();
        let script_path = match &tool.call {
            ToolCall::Unknown {
                input: Some(input), ..
            } => input
                .get("scriptPath")
                .and_then(serde_json::Value::as_str)
                .map(|path| SharedString::from(path.to_owned())),
            _ => None,
        };
        let working = run == RunStatus::Working;
        let reduce_motion = cx.reduce_motion();
        if working {
            // Live elapsed timers and turning marks tick on the shared slow clock.
            motion::pulse_lease_slow(cx.entity_id(), cx);
        }
        let shimmer_started = (working && !reduce_motion).then(shimmer_epoch);
        let (base, peak) = (theme.text_muted, theme.text);
        let state = self
            .workflow_boards
            .get(row_id)
            .cloned()
            .unwrap_or_default();
        let name = tool
            .call
            .workflow_name()
            .map(|name| SharedString::from(name.to_owned()))
            .unwrap_or_else(|| "Workflow".into());
        let view = cx.entity().downgrade();
        let dispatch_row = row_id.clone();
        let dispatch: crate::workflow_board::BoardDispatch = Rc::new(move |action, _window, cx| {
            let row = dispatch_row.clone();
            let _ = view.update(cx, |this, cx| this.workflow_board_action(&row, action, cx));
        });
        let shimmer_key = format!("shimmer-wf-{row_id}");
        crate::workflow_board::render_board(
            BoardProps {
                row_id: row_id.clone(),
                name,
                run,
                progress: progress.as_ref(),
                script_path,
                state: &state,
                now_ms: crate::workflow_board::now_ms(),
                spin: (!reduce_motion).then(|| crate::workflow_board::spin_epoch().elapsed()),
                status_shimmer: Some(Box::new(move |text| {
                    shimmer_title(shimmer_key, text, shimmer_started, base, peak)
                })),
            },
            dispatch,
            theme,
        )
    }

    /// One agent of the workflow run on board row `row_id`, as it stands now.
    pub(crate) fn workflow_agent(
        &self,
        row_id: &str,
        index: u32,
    ) -> Option<crate::workflow_board::AgentSnapshot> {
        let tool = self
            .row_model
            .rows()
            .iter()
            .find_map(|row| match &row.kind {
                RowKind::WorkflowRun { tool } if row.id.as_ref() == row_id => Some(tool.clone()),
                _ => None,
            })?;
        let run = workflow_run_status(&tool);
        let progress = tool.call.workflow_progress();
        let (phase, agent) = crate::workflow_board::find_agent(progress.as_ref(), run, index)?;
        Some(crate::workflow_board::AgentSnapshot {
            workflow: tool
                .call
                .workflow_name()
                .map(|name| SharedString::from(name.to_owned()))
                .unwrap_or_else(|| "Workflow".into()),
            phase,
            run,
            agent,
        })
    }

    /// A board control was used: update its state and remeasure its row, or
    /// hand an agent to the shell to open in the right pane.
    fn workflow_board_action(
        &mut self,
        row_id: &SharedString,
        action: crate::workflow_board::BoardAction,
        cx: &mut Context<Self>,
    ) {
        if let crate::workflow_board::BoardAction::Open(index) = action {
            if let Some(snapshot) = self.workflow_agent(row_id, index) {
                cx.emit(TranscriptEvent::OpenWorkflowAgent {
                    row_id: row_id.clone(),
                    agent_index: index,
                    title: snapshot.agent.label,
                });
            }
            return;
        }
        let state = self.workflow_boards.entry(row_id.clone()).or_default();
        if state.apply(&action) {
            self.diagram_layout_changed(std::slice::from_ref(row_id), cx);
        }
        cx.notify();
    }

    /// A diagram replaced its source (or the reverse): remeasure the rows
    /// painting it and let the bottom pin and the own-turn runway absorb the
    /// height change, exactly like any other layout-affecting row update.
    fn diagram_layout_changed(&mut self, rows: &[SharedString], cx: &mut Context<Self>) {
        let mut changed = false;
        for (ix, row) in self.row_model.rows().iter().enumerate() {
            if rows.contains(&row.id) {
                self.list.remeasure_items(ix..ix + 1);
                changed = true;
            }
        }
        if !changed {
            return;
        }
        self.viewport_layout_revision = self.viewport_layout_revision.wrapping_add(1);
        if self.pinned {
            self.wake_spring();
        }
        if self.own_turn.is_some() {
            self.own_turn_kick = true;
        }
        cx.notify();
    }

    /// Open a diagram in the shared lightbox, rasterized for the window
    /// within the memory the retained diagrams leave available.
    fn open_diagram_preview(
        &mut self,
        source: crate::image_media::MediaImage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_diagram_zoom(cx);
        self.dismiss_sent_pdf();
        let viewport = window.viewport_size();
        let available = mermaid_cache::MAX_RETAINED_BYTES
            .saturating_sub(self.diagrams.borrow().retained_bytes());
        let enlarged = source.enlarged(
            (
                f32::from(viewport.width) * 0.9,
                f32::from(viewport.height) * 0.85,
            ),
            window.scale_factor(),
            available,
            None,
        );
        self.attachment_preview_return_focus = window.focused(cx);
        self.attachment_preview = Some(
            crate::attachments::PreviewImage::new("Mermaid diagram", enlarged.image)
                .with_plate(crate::markdown::mermaid::Palette::plate(Theme::of(cx))),
        );
        self.diagram_zoom = Some(source);
        window.focus(&self.attachment_preview_focus, cx);
        cx.notify();
    }

    /// Release a diagram lightbox's dedicated raster. The row's own preview
    /// stays with the diagram cache.
    fn close_diagram_zoom(&mut self, cx: &mut gpui::App) {
        let Some(source) = self.diagram_zoom.take() else {
            return;
        };
        if let Some(preview) = self.attachment_preview.take()
            && !Arc::ptr_eq(&preview.image, &source.image)
        {
            cx.defer(move |cx| gpui::ImageSource::Image(preview.image).evict(None, cx));
        }
    }

    fn render_generated_image(
        &mut self,
        row_id: &SharedString,
        owner: &str,
        path: &str,
        name: &str,
        mime_type: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::attachments::AttachmentSnapshot;
        let devices = self.generated_attachment_device_ids(owner, cx);
        let state = self.attachment_state(&devices, path, Some(mime_type), cx);
        let theme = Theme::of(cx).clone();
        let frame = div()
            .id(SharedString::from(format!("{row_id}-generated")))
            .w(px(512.0))
            .max_w_full()
            .h(px(320.0))
            .max_h(px(420.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(12.0))
            .overflow_hidden()
            .bg(crate::theme::ink(0.045));
        match state {
            AttachmentSnapshot::Loaded(loaded) => {
                let dimensions =
                    crate::appshots::png_dimensions(&loaded.image.bytes).unwrap_or((512, 320));
                let scale = (512.0 / dimensions.0 as f32)
                    .min(420.0 / dimensions.1 as f32)
                    .min(1.0);
                let preview =
                    crate::attachments::PreviewImage::new(name.to_owned(), loaded.image.clone());
                let menu_path = path.to_owned();
                frame
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_image_menu(
                                menu_path.clone(),
                                devices.clone(),
                                event.position,
                                window,
                                cx,
                            );
                        }),
                    )
                    .w(px(dimensions.0 as f32 * scale))
                    .h(px(dimensions.1 as f32 * scale))
                    .role(gpui::Role::Button)
                    .aria_label(tr(cx, msg::native::preview_generated_image))
                    .tab_index(0)
                    .cursor_pointer()
                    .focus_visible(move |style| style.border_2().border_color(theme.accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dismiss_sent_pdf();
                        this.attachment_preview_return_focus = window.focused(cx);
                        preview.viewer.reset();
                        this.attachment_preview = Some(preview.clone());
                        window.focus(&this.attachment_preview_focus, cx);
                        cx.notify();
                    }))
                    .child(
                        gpui::img(loaded.image)
                            .size_full()
                            // The frame's overflow clip is rectangular; round the image itself.
                            .rounded(px(12.0))
                            .object_fit(gpui::ObjectFit::Contain),
                    )
                    .into_any_element()
            }
            AttachmentSnapshot::Loading => frame
                .text_color(theme.text_muted)
                .child(tr(cx, msg::native::loading_generated_image))
                .into_any_element(),
            AttachmentSnapshot::Error { .. } => frame
                .text_color(theme.text_muted)
                .child(tr(cx, msg::native::generated_image_unavailable))
                .into_any_element(),
        }
    }

    /// Review fixtures: cards re-read their seeded data.
    pub fn fixture_reload_pull_request_cards(&mut self, cx: &mut Context<Self>) {
        for card in self.pull_request_cards.values() {
            card.update(cx, |card, cx| card.reload_fixture(cx));
        }
    }

    fn render_pull_request_card(
        &mut self,
        row_id: &SharedString,
        opened: &crate::pull_request_card::OpenedPullRequest,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(chat_id) = self.chat_id.clone().filter(|_| self.doc_override.is_none()) else {
            return gpui::Empty.into_any_element();
        };
        let card = match self.pull_request_cards.get(row_id) {
            Some(card) => {
                let card = card.clone();
                card.update(cx, |card, cx| card.set_opened(opened, cx));
                card
            }
            None => {
                let state = self.state.clone();
                let card = cx.new(|cx| {
                    crate::pull_request_card::PullRequestCard::new(state, chat_id, opened, cx)
                });
                let id = row_id.clone();
                cx.subscribe(
                    &card,
                    move |this, _, _: &crate::pull_request_card::CardLayoutChanged, cx| {
                        this.diagram_layout_changed(std::slice::from_ref(&id), cx);
                    },
                )
                .detach();
                self.pull_request_cards.insert(row_id.clone(), card.clone());
                card
            }
        };
        div().w_full().child(card).into_any_element()
    }

    fn render_visual(
        &mut self,
        row_id: &SharedString,
        owner: &str,
        path: &str,
        title: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let link_ui = self.link_ui(cx);
        let frame = match self.visuals.get(row_id) {
            Some(frame) => frame.clone(),
            None => {
                // The publisher first, then the devices a generated image
                // also falls back to. The frame reads through whatever
                // connection the chat has when it's there (a cloud chat's
                // history paints before its computer connects).
                let source = crate::visuals::VisualSource {
                    state: self.state.clone(),
                    path: path.to_owned(),
                    publisher: owner.to_owned(),
                    fallbacks: self.attachment_device_ids(cx),
                };
                let transcript = cx.weak_entity();
                let frame = cx.new(|cx| {
                    let mut frame = crate::visuals::VisualFrame::new(
                        row_id.clone(),
                        title.to_owned(),
                        source,
                        cx,
                    );
                    frame.set_open_pictures(Rc::new(move |pictures, index, window, cx| {
                        let _ = transcript.update(cx, |this, cx| {
                            this.open_gallery(pictures, index, window, cx)
                        });
                    }));
                    frame
                });
                // A visual whose tree changes shape (a tab switch, a load)
                // resizes its row, like a diagram finishing.
                let id = row_id.clone();
                cx.subscribe(
                    &frame,
                    move |this, _, _: &crate::visuals::VisualLayoutChanged, cx| {
                        this.diagram_layout_changed(std::slice::from_ref(&id), cx);
                    },
                )
                .detach();
                self.visuals.insert(row_id.clone(), frame.clone());
                frame
            }
        };
        frame.update(cx, |frame, _| frame.set_link_ui(link_ui));
        div().w_full().child(frame).into_any_element()
    }

    /// A `show_ui` block. Only blocks in the transcript's latest entry take
    /// input; a reply goes out through this chat's composer, which an
    /// archived chat has not.
    fn render_ui_block(
        &mut self,
        row_id: &SharedString,
        entry_id: &SharedString,
        spec: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let archived = |chat: &zuse_protocol::Chat| chat.archived;
        let interactive = self.doc_override.is_none()
            && !self
                .state
                .read(cx)
                .selected_chat_row()
                .is_some_and(archived)
            && self
                .row_model
                .rows()
                .last()
                .is_some_and(|row| &row.entry_id == entry_id);
        let palette = ui_block_palette(Theme::of(cx));
        // A replaced part keeps its row id; a new spec gets a fresh view.
        let cached = self
            .ui_blocks
            .get(row_id)
            .filter(|view| view.read(cx).source() == spec)
            .cloned();
        let view = match cached {
            Some(view) => view,
            None => {
                let view = cx.new(|cx| {
                    let mut view = zuse_viewport::ui_block::UiBlockView::new(
                        spec,
                        palette.clone(),
                        interactive,
                        cx,
                    );
                    // The reply column already supplies the gutter.
                    view.set_padded(false, cx);
                    view
                });
                let id = row_id.clone();
                let this_state = self.state.clone();
                cx.subscribe(
                    &view,
                    move |_, _, event: &zuse_viewport::ui_block::UiBlockEvent, cx| match event {
                        zuse_viewport::ui_block::UiBlockEvent::Send { text } => {
                            cx.emit(TranscriptEvent::SendUiBlockReply {
                                row_id: id.clone(),
                                text: text.clone(),
                            });
                        }
                        zuse_viewport::ui_block::UiBlockEvent::Plugin(action) => {
                            cx.emit(TranscriptEvent::UiBlockPlugin(action.clone()));
                        }
                        zuse_viewport::ui_block::UiBlockEvent::MachineSetup(action) => {
                            let cards = crate::machine_setup_cards::MachineSetupCards::shared(
                                this_state.clone(),
                                cx,
                            );
                            cards.update(cx, |cards, cx| cards.act(action, cx));
                        }
                    },
                )
                .detach();
                if view.read(cx).uses_plugins() && self.state.read(cx).engine().is_some() {
                    let plugins =
                        crate::settings::plugins::PluginsCard::shared(self.state.clone(), cx);
                    plugins.update(cx, |plugins, cx| plugins.refresh_for_chat(cx));
                }
                self.ui_blocks.insert(row_id.clone(), view.clone());
                view
            }
        };
        let plugins = view
            .read(cx)
            .uses_plugins()
            .then(|| self.plugin_directory(cx));
        let plugin_actions = self.doc_override.is_none();
        let proposals = view.read(cx).machine_setup_proposals();
        let machine_setup =
            (!proposals.is_empty()).then(|| self.machine_setup_directory(&proposals, cx));
        view.update(cx, |view, cx| {
            view.set_palette(palette, cx);
            view.set_interactive(interactive, cx);
            if let Some(plugins) = plugins {
                view.set_plugins(plugins, cx);
                view.set_plugin_actions(plugin_actions, cx);
            }
            if let Some(directory) = machine_setup {
                view.set_machine_setup(directory, cx);
                view.set_plugin_actions(plugin_actions, cx);
            }
        });
        div().w_full().child(view).into_any_element()
    }

    /// The machine image proposals this chat shows, oldest first: a setup
    /// chat's draft history, for the bar above its composer.
    pub fn machine_setup_proposals(&self) -> Vec<String> {
        self.row_model
            .rows()
            .iter()
            .filter_map(|row| match &row.kind {
                RowKind::UiBlock { spec } if spec.contains("MachineImageProposal") => {
                    Some(zuse_viewport::ui_block::spec_proposals(spec))
                }
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// Setup chats' proposals for live image cards: reads each shown
    /// proposal once and pushes every change to the cards showing one.
    fn machine_setup_directory(
        &mut self,
        proposals: &[String],
        cx: &mut Context<Self>,
    ) -> std::rc::Rc<zuse_viewport::ui_block::MachineSetupDirectory> {
        use crate::machine_setup_cards::MachineSetupCards;
        // The cards read through the app's own engine: a cloud chat's
        // computer going to sleep leaves them readable.
        let cards = MachineSetupCards::shared(self.state.clone(), cx);
        if !cards.read(cx).available(cx) {
            return std::rc::Rc::new(zuse_viewport::ui_block::MachineSetupDirectory {
                unavailable: true,
                ..Default::default()
            });
        }
        if self.machine_setup_watch.is_none() {
            self.machine_setup_watch = Some(cx.observe(&cards, |this, cards, cx| {
                let directory = std::rc::Rc::new(cards.read(cx).directory());
                let views: Vec<_> = this
                    .ui_blocks
                    .iter()
                    .map(|(row, view)| (row.clone(), view.clone()))
                    .collect();
                let mut rows = Vec::new();
                for (row, view) in views {
                    if !view.read(cx).machine_setup_proposals().is_empty() {
                        view.update(cx, |view, cx| view.set_machine_setup(directory.clone(), cx));
                        rows.push(row);
                    }
                }
                // A loaded or rebuilt card changes height: remeasure its row.
                if !rows.is_empty() {
                    this.diagram_layout_changed(&rows, cx);
                }
            }));
        }
        let wanted = proposals.to_vec();
        cards.update(cx, |cards, cx| cards.ensure(&wanted, cx));
        std::rc::Rc::new(cards.read(cx).directory())
    }

    /// The app's plugins for live plugin cards. The first card starts
    /// following the shared plugin state, pushing every change to each
    /// card's view (rows are cached, so they won't re-render on their own).
    fn plugin_directory(
        &mut self,
        cx: &mut Context<Self>,
    ) -> std::rc::Rc<zuse_viewport::ui_block::PluginDirectory> {
        use crate::settings::plugins::PluginsCard;
        // The app's one plugins entity follows the state it was made with,
        // so only a state with an engine may make it (an archive preview's
        // transcript has none). Until then cards show "Checking…".
        let plugins = match PluginsCard::existing(cx) {
            Some(plugins) => plugins,
            None if self.state.read(cx).engine().is_some() => {
                PluginsCard::shared(self.state.clone(), cx)
            }
            None => return std::rc::Rc::new(Default::default()),
        };
        if self.plugin_watch.is_none() {
            self.plugin_watch = Some(cx.observe(&plugins, |this, plugins, cx| {
                let directory = std::rc::Rc::new(plugins.read(cx).directory());
                let views: Vec<_> = this.ui_blocks.values().cloned().collect();
                for view in views {
                    if view.read(cx).uses_plugins() {
                        view.update(cx, |view, cx| view.set_plugins(directory.clone(), cx));
                    }
                }
            }));
        }
        std::rc::Rc::new(plugins.read(cx).directory())
    }

    /// The answer to [`TranscriptEvent::SendUiBlockReply`]: lock the
    /// block as sent, or unlock it with a toast when nothing went out.
    pub fn ui_block_reply_sent(
        &mut self,
        row_id: &SharedString,
        sent: bool,
        cx: &mut Context<Self>,
    ) {
        if self.mcp_apps.message_sent(row_id, sent, cx) {
            return;
        }
        let Some(view) = self.ui_blocks.get(row_id).cloned() else {
            return;
        };
        view.update(cx, |view, cx| {
            if sent {
                view.mark_sent(cx);
            } else {
                view.mark_send_failed(cx);
            }
        });
        if !sent {
            crate::toast::show(
                cx,
                crate::toast::ToastKind::Error,
                "Couldn't send your response.",
            );
        }
    }

    fn clear_strip_images(&mut self, cx: &mut gpui::App) {
        self.strip_decodes.clear();
        self.strip_paths.clear();
        for image in self.strip_images.drain().filter_map(|(_, image)| image) {
            cx.drop_image(image, None);
        }
    }

    fn strip_image(
        &mut self,
        source: &Arc<gpui::Image>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::ImageSource> {
        let id = source.id;
        if let Some(image) = self.strip_images.get(&id) {
            return Some(match image {
                Some(thumb) => gpui::ImageSource::Render(thumb.clone()),
                None => gpui::ImageSource::Image(source.clone()),
            });
        }
        // Only visible rows request work. Each completion wakes the list to
        // fill the next slot rather than decoding a large batch all at once.
        if self.strip_decodes.len() < 2 && !self.strip_decodes.contains_key(&id) {
            let source = source.clone();
            let task = cx.spawn(async move |this, cx| {
                let thumb = cx
                    .background_executor()
                    .spawn(async move { crate::attachments::transcript_thumbnail(&source) })
                    .await;
                this.update(cx, |this, cx| {
                    this.strip_decodes.remove(&id);
                    this.strip_images.insert(id, thumb);
                    cx.notify();
                })
                .ok();
            });
            self.strip_decodes.insert(id, task);
        }
        None
    }

    /// The thumbnails of a message above its bubble, or of an answer.
    fn render_user_attachments(
        &mut self,
        row_id: &SharedString,
        atts: &[crate::attachments::UserImageAttachment],
        files: &[SharedString],
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use crate::attachments::AttachmentSnapshot;
        let glyph = Theme::of(cx).glyph;
        let device_ids = self.attachment_device_ids(cx);
        let mut strip = crate::attachments::tile_row();
        for (fix, path) in files.iter().enumerate() {
            let name = path.rsplit('/').next().unwrap_or(path.as_ref());
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("{row_id}#mention{fix}")))
                    .max_w_full()
                    .min_w_0()
                    .flex()
                    .tip(path.clone())
                    .child(user_file_pill(
                        SharedString::from(format!("{row_id}#mention-pill{fix}")),
                        name,
                        Theme::of(cx),
                    )),
            );
        }
        // Every loaded image of this message, in order: the lightbox steps
        // through them.
        let gallery: Vec<crate::attachments::PreviewImage> = atts
            .iter()
            .filter(|att| crate::attachments::is_image_path(&att.path))
            // Nothing is asked for a file that is only named.
            .filter(|att| !att.path.starts_with(crate::attachments::ONLY_NAMED))
            .filter_map(
                |att| match self.attachment_state(&device_ids, &att.path, None, cx) {
                    AttachmentSnapshot::Loaded(image) => Some(
                        crate::attachments::PreviewImage::new(image.name, image.image),
                    ),
                    _ => None,
                },
            )
            .collect();
        for (aix, att) in atts.iter().enumerate() {
            let only_named = att.path.starts_with(crate::attachments::ONLY_NAMED);
            // Its contents may be gone: the name, unless it is a picture sent
            // from here.
            if only_named
                && !matches!(
                    self.attachment_state(&[], &att.path, None, cx),
                    AttachmentSnapshot::Loaded(_)
                )
            {
                strip = strip.child(user_file_pill(
                    SharedString::from(format!("{row_id}#named{aix}")),
                    &att.name,
                    Theme::of(cx),
                ));
                continue;
            }
            if !crate::attachments::is_image_path(&att.path) {
                let (sending, progress) = self.upload_status(&att.path, cx);
                let theme = Theme::of(cx).clone();
                let name = crate::attachments::attachment_display_name(&att.name).to_string();
                let pdf = name.to_ascii_lowercase().ends_with(".pdf");
                let state = if !pdf {
                    None
                } else if sending {
                    device_ids.iter().find_map(|device| {
                        match crate::attachments::attachment_snapshot(device, &att.path) {
                            AttachmentSnapshot::Loaded(image) => {
                                Some(AttachmentSnapshot::Loaded(image))
                            }
                            _ => None,
                        }
                    })
                } else {
                    Some(self.attachment_state(&device_ids, &att.path, None, cx))
                };
                let mut tile = div()
                    .id(SharedString::from(format!("{row_id}#file{aix}")))
                    .size(px(crate::composer::STRIP_THUMB))
                    .flex_none()
                    .relative()
                    .rounded(px(8.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(crate::theme::hairline(0.10))
                    .bg(crate::theme::ink(0.04))
                    .tip(name.clone());
                if let Some(AttachmentSnapshot::Loaded(image)) = state {
                    let path = att.path.clone();
                    let preview =
                        crate::attachments::PreviewImage::new(name.clone(), image.image.clone());
                    let accent = theme.accent;
                    tile = tile
                        .when(!sending, |tile| {
                            tile.cursor_pointer()
                                .role(gpui::Role::Button)
                                .aria_label(format!("Preview {name}"))
                                .tab_index(0)
                                .focus_visible(move |style| style.border_2().border_color(accent))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_sent_pdf(path.clone(), preview.clone(), window, cx);
                                }))
                        })
                        .child(
                            img(image.image)
                                .size(px(crate::composer::STRIP_THUMB - 2.0))
                                .object_fit(ObjectFit::Contain),
                        );
                } else {
                    tile = tile.flex().items_center().justify_center().child(
                        crate::file_icons::icon(
                            crate::file_icons::FileIconIdentity::file(&name),
                            theme.appearance,
                        )
                        .size(px(20.0)),
                    );
                }
                tile = tile.child(crate::attachments::file_type_badge(&name));
                if sending {
                    tile = tile.child(
                        div()
                            .absolute()
                            .inset_0()
                            .bg(crate::popover::scrim_alpha(0.5))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(match progress {
                                Some(percent) => {
                                    crate::loaders::upload_progress_ring(percent, 20.0)
                                }
                                None => crate::loaders::mini_glyph_spinner(
                                    format!("file-sending-{row_id}-{aix}"),
                                    2.0,
                                    glyph,
                                    cx.entity_id(),
                                    cx,
                                )
                                .into_any_element(),
                            }),
                    );
                }
                strip = strip.child(tile);
                continue;
            }
            let state = self.attachment_state(&device_ids, &att.path, None, cx);
            // The in-flight send's progress belongs ON the thumbnail
            // (2026-08-18 user request). No percent → the indeterminate
            // spinner (staged-but-waiting, retry backoff, or
            // committed-awaiting-rewrite); see `upload_status`.
            let (sending, uploading) = self.upload_status(&att.path, cx);
            if let Some(appshot) = &att.appshot {
                let has_image = matches!(&state, AttachmentSnapshot::Loaded(_));
                let theme = Theme::of(cx).clone();
                let accent = theme.accent;
                let width = 240.0;
                let mut card = div()
                    .id(SharedString::from(format!("{row_id}-appshot-{aix}")))
                    .w(px(width))
                    .max_w_full()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .rounded(px(14.0))
                    .p(px(8.0))
                    .gap(px(6.0))
                    .hover(|style| style.bg(crate::theme::ink(0.045)));
                let image_frame = div()
                    .w_full()
                    .h(px(128.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .overflow_hidden();
                card = match state {
                    AttachmentSnapshot::Loaded(image) => {
                        let items = gallery.clone();
                        let index = gallery
                            .iter()
                            .position(|item| Arc::ptr_eq(&item.image, &image.image))
                            .unwrap_or(0);
                        card.role(gpui::Role::Button)
                            .aria_label(format!(
                                "Preview {} Appshot: {}",
                                appshot.app_name,
                                appshot.title()
                            ))
                            .tab_index(0)
                            .cursor_pointer()
                            .focus_visible(move |style| style.border_2().border_color(accent))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_gallery(items.clone(), index, window, cx);
                            }))
                            .child(
                                // Inherit the transcript's scroll fade. GPUI replaces
                                // rather than composes nested edge-fade scopes, so a
                                // decorative thumbnail fade would bypass the chrome fade.
                                image_frame.child(
                                    img(image.image)
                                        .w_full()
                                        .h(px(126.0))
                                        .rounded(px(5.0))
                                        .object_fit(ObjectFit::Contain),
                                ),
                            )
                    }
                    AttachmentSnapshot::Loading => card.child(
                        image_frame.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(if sending {
                                    "Uploading Appshot…"
                                } else {
                                    "Loading Appshot…"
                                }),
                        ),
                    ),
                    AttachmentSnapshot::Error { .. } => card.child(
                        image_frame.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(if sending {
                                    "Uploading Appshot…"
                                } else {
                                    "Appshot unavailable"
                                }),
                        ),
                    ),
                };
                card = card
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .max_w_full()
                            .child(
                                div()
                                    .size(px(24.0))
                                    .flex_none()
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(match crate::appshots::presentation_icon(appshot) {
                                        Some(icon) => img(icon)
                                            .size(px(24.0))
                                            .object_fit(ObjectFit::Contain)
                                            .into_any_element(),
                                        None => crate::icons::icon(crate::icons::MONITOR)
                                            .size(px(15.0))
                                            .text_color(theme.text_muted)
                                            .into_any_element(),
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(format!(
                                        "{} · Appshot",
                                        appshot.app_name
                                    ))),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_center()
                            .text_size(px(12.0))
                            .text_color(theme.text)
                            .child(SensitiveText::new(appshot.title().to_string())),
                    );
                if sending && (has_image || uploading.is_some()) {
                    card = card.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(
                                uploading
                                    .map(|pct| format!("Uploading {pct}%"))
                                    .unwrap_or_else(|| "Uploading…".into()),
                            )),
                    );
                }
                strip = strip.child(card);
                continue;
            }
            // Show sent images as the same compact tiles used in the composer.
            let theme = Theme::of(cx).clone();
            let waiting = matches!(state, AttachmentSnapshot::Error { .. })
                && !sending
                && self.state.read(cx).engine().is_none();
            let mut tile = div()
                .id(SharedString::from(format!("{row_id}#att{aix}")))
                .size(px(crate::composer::STRIP_THUMB))
                .flex_none()
                .relative()
                .rounded(px(13.0))
                .overflow_hidden()
                .bg(crate::theme::ink(0.08))
                .tip(if waiting {
                    format!(
                        "{} · shows when this chat's computer is connected",
                        att.name
                    )
                } else {
                    att.name.to_string()
                });
            tile = match state {
                AttachmentSnapshot::Loaded(image) => {
                    let items = gallery.clone();
                    let index = gallery
                        .iter()
                        .position(|item| Arc::ptr_eq(&item.image, &image.image))
                        .unwrap_or(0);
                    if self.strip_paths.get(&att.path) != Some(&image.image.id) {
                        self.strip_paths.insert(att.path.clone(), image.image.id);
                    }
                    let (menu_path, menu_devices) = (att.path.clone(), device_ids.clone());
                    tile.on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_image_menu(
                                menu_path.clone(),
                                menu_devices.clone(),
                                event.position,
                                window,
                                cx,
                            );
                        }),
                    )
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(format!("Preview {}", att.name))
                    .tab_index(0)
                    .focus_visible(move |style| style.border_2().border_color(theme.accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_gallery(items.clone(), index, window, cx);
                    }))
                    .children(self.strip_image(&image.image, cx).map(|source| {
                        img(source)
                            .size(px(crate::composer::STRIP_THUMB))
                            .rounded(px(13.0))
                            .object_fit(ObjectFit::Cover)
                    }))
                }
                AttachmentSnapshot::Error { .. } if waiting => tile
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(6.0))
                    .text_center()
                    .text_size(px(10.0))
                    .line_height(px(12.0))
                    .text_color(theme.text_muted)
                    .child("Connect to view"),
                AttachmentSnapshot::Error { .. } if !sending => tile
                    .border_1()
                    .border_dashed()
                    .border_color(crate::theme::hairline(0.14))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        crate::icons::icon(crate::icons::FILE_IMAGE)
                            .size(px(20.0))
                            .text_color(theme.text_muted),
                    ),
                // A reread of the original must not blank an already painted tile.
                AttachmentSnapshot::Loading => {
                    let previous = self
                        .strip_paths
                        .get(&att.path)
                        .and_then(|id| self.strip_images.get(id))
                        .and_then(Option::as_ref);
                    tile.children(previous.map(|thumb| {
                        img(thumb.clone())
                            .size(px(crate::composer::STRIP_THUMB))
                            .rounded(px(13.0))
                    }))
                }
                _ => tile,
            };
            if sending {
                tile = tile.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(crate::popover::scrim_alpha(0.5))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(match uploading {
                            Some(pct) => crate::loaders::upload_progress_ring(pct, 20.0),
                            None => crate::loaders::mini_glyph_spinner(
                                format!("att-sending-{row_id}-{aix}"),
                                2.0,
                                glyph,
                                cx.entity_id(),
                                cx,
                            )
                            .into_any_element(),
                        }),
                );
            }
            strip = strip.child(tile);
        }
        strip
    }

    // ---- rendering ----

    /// The working loader, INSIDE the conversation flow: appended under the
    /// last row while the run is live (moved out of the shell's status strip
    /// — user request), so it reads as part of the streaming reply and
    /// scrolls away with it. The spinner drives this entity's frames, which
    /// keeps the elapsed timer ticking through delta-quiet tool runs.
    /// The failed-send retry (trailer affordance): re-kick every delivery
    /// road engine-side (fresh chat2 socket, host nudge, delivery escorts)
    /// and restart the grace clock so the trailer returns to Sending/Queued
    /// while the retry runs.
    fn retry_send(&mut self, cx: &mut Context<Self>) {
        let Some(chat_id) = self.chat_id.clone() else {
            return;
        };
        let engine = self.state.read(cx).engine().cloned();
        self.state.update(cx, |s, cx| {
            s.retry_pending_send(&chat_id, chrono::Utc::now());
            s.watch_pending_send(&chat_id, cx);
            cx.notify();
        });
        if engine.is_none() {
            // A cloud computer whose wake failed: its waiting message asks
            // again, the way the user's message first did.
            crate::state::AppState::wake_computer(self.state.clone(), cx);
        }
        if let Some(engine) = engine {
            cx.spawn(async move |_, _| {
                let params = serde_json::json!({ "chatId": chat_id });
                if let Err(err) = engine
                    .client()
                    .call(zuse_rpc::methods::RETRY_DELIVERY, params)
                    .await
                {
                    tracing::warn!(error = %err, "delivery retry RPC failed");
                }
            })
            .detach();
        }
    }

    /// Take over what is said under each sent message, and measure the rows
    /// where that changed. A record moves no transcript
    /// revision, so this is not for [`Self::sync`]'s row update to notice.
    fn sync_message_notes(&mut self, cx: &mut Context<Self>) {
        let now = &self.state.read(cx).message_notes;
        if *now == self.message_notes {
            return;
        }
        let before = std::mem::replace(&mut self.message_notes, now.clone());
        for (ix, row) in self.row_model.rows().iter().enumerate() {
            let id = row.entry_id.as_ref();
            if before.get(id) != self.message_notes.get(id) {
                self.list.remeasure_items(ix..ix + 1);
            }
        }
        cx.notify();
    }

    /// Under a sent message that ended badly: what happened, and Retry.
    fn render_failed_note(
        &self,
        id: &str,
        failed: &crate::state::FailedNote,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        type Said = fn(String) -> TranscriptEvent;
        let retry: (_, _, Said) = ("retry-message", "Retry", TranscriptEvent::RetryMessage);
        let dismiss: (_, _, Said) = (
            "dismiss-message",
            "Dismiss",
            TranscriptEvent::DismissMessage,
        );
        let diagnose: (_, _, Said) = (
            "diagnose-message",
            "Copy diagnostics",
            TranscriptEvent::DiagnoseMessage,
        );
        let offered = failed.can_retry.then_some(retry);
        let offered = offered.into_iter().chain(
            failed
                .open
                .then_some([dismiss, diagnose])
                .into_iter()
                .flatten(),
        );
        let actions: Vec<_> = offered
            .map(|(name, label, event)| {
                let message = id.to_owned();
                crate::composer::tray::tray_text_action(format!("{name}-{id}"), label, None, theme)
                    .debug_selector(move || name.into())
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(event(message.clone()))))
            })
            .collect();
        div()
            .debug_selector({
                let id = id.to_owned();
                move || format!("message-failed-{id}")
            })
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(4.0))
            .pt(px(4.0))
            .text_size(crate::typography::text_xs())
            .text_color(theme.text_muted)
            .child(
                div()
                    .min_w_0()
                    .child(SensitiveText::new(failed.said.clone())),
            )
            .children(actions)
    }

    /// The refused note ([`Line::Refused`]): one faint line at the chat's
    /// right edge; its click focuses the draft.
    fn render_refused_note(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let (faint, muted) = (theme.text_muted.opacity(0.7), theme.text_muted);
        div()
            .w_full()
            .flex()
            .flex_row()
            .justify_end()
            .pt(px(Theme::SPACE_SM))
            .child(
                div()
                    .id("refused-note")
                    .debug_selector(|| "refused-note".into())
                    .role(gpui::Role::Button)
                    .aria_label("Your last message didn't send. Go to your draft")
                    .cursor_pointer()
                    .text_size(crate::typography::text_xs())
                    .text_color(faint)
                    .hover(move |s| s.text_color(muted))
                    .child(SharedString::from(
                        "Your last message didn't send \u{2014} it's back in your draft \u{2193}",
                    ))
                    .on_click(
                        cx.listener(|_, _, _, cx| cx.emit(TranscriptEvent::FocusRefusedDraft)),
                    ),
            )
            .into_any_element()
    }

    /// The day and time an Intern's chat started, centred over its first
    /// message ("Today 12:37 PM"): from its chat row, else its first message,
    /// else now (a new Intern before its computer lists its chat or says
    /// anything heads its thinking row with it, so the first reply lands
    /// under a label already there).
    fn intern_opening_label(&self, cx: &gpui::App) -> Option<AnyElement> {
        self.coordinator_face(cx)?;
        let id = self.chat_id.as_deref()?;
        let state = self.state.read(cx);
        let now = chrono::Utc::now();
        let started = state
            .chats
            .iter()
            .find(|chat| chat.id == id)
            .map(|chat| chat.created_at.timestamp_millis())
            .or_else(|| state.transcript.first().map(|entry| entry.created_at))
            .unwrap_or_else(|| now.timestamp_millis());
        let label = day_time_label(started, now, &chrono::Local)?;
        let theme = Theme::of(cx);
        Some(
            div()
                .debug_selector(|| "intern-opening-label".into())
                .w_full()
                .flex()
                .justify_center()
                .pb(px(Theme::SPACE_MD))
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_faint)
                .child(SharedString::from(label))
                .into_any_element(),
        )
    }

    fn coordinator_face(&self, cx: &gpui::App) -> Option<InternFace> {
        if self.doc_override.is_some() {
            return None;
        }
        let id = self.chat_id.as_deref()?;
        let state = self.state.read(cx);
        if state.interns.is_empty() || !state.interns_enabled(cx) {
            return None;
        }
        state.coordinator_for_chat(id).map(InternFace::of)
    }

    fn render_working_trailer(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let now = chrono::Utc::now();
        let elapsed = |since: Option<chrono::DateTime<chrono::Utc>>| {
            since.map_or(0, |t| now.signed_duration_since(t).num_seconds().max(0))
        };
        let key = |since: Option<chrono::DateTime<chrono::Utc>>| {
            since.map_or(0, |t| t.timestamp_millis())
        };
        // `turn` (the turn's start, ms) keys the rolling word and timer, so a
        // new turn's labels appear fresh instead of rolling from the last
        // turn's final values. While sending, the session row still carries
        // the PREVIOUS turn: the bridge keys on its own send instead, so it
        // never rolls out of that turn's word or an earlier send's.
        let (sending, queued, waiting, elapsed_secs, turn, notice) = match self.working_line(cx) {
            Line::None => return None,
            Line::Refused => return Some(self.render_refused_note(cx)),
            Line::NotStarted(why) => {
                return Some(
                    div()
                        .debug_selector(|| "not-started".into())
                        .pt(px(Theme::SPACE_LG))
                        .text_size(crate::typography::text_xs())
                        .text_color(Theme::of(cx).danger)
                        .child(SharedString::from(why))
                        .into_any_element(),
                );
            }
            // Past the grace window or rejected by the host: show the reason
            // (when known) and the retry affordance.
            Line::NotDelivered { reason } => {
                let theme = Theme::of(cx).clone();
                let retry = div()
                    .id("undelivered-retry")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(Theme::SPACE_SM))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.danger)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .on_click(cx.listener(|this, _, _, cx| this.retry_send(cx)))
                    .child(SharedString::from("Not delivered — click to retry"));
                return Some(match reason {
                    Some(reason) => div()
                        .flex()
                        .flex_col()
                        .gap(px(Theme::SPACE_XS))
                        .pt(px(Theme::SPACE_LG))
                        .child(
                            div()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.danger)
                                .child(SensitiveText::new(reason)),
                        )
                        .child(retry)
                        .into_any_element(),
                    None => retry.pt(px(Theme::SPACE_LG)).into_any_element(),
                });
            }
            Line::Stage(label) => {
                return Some(self.render_activity_line(label, None, None, false, cx));
            }
            Line::Sending { since } => (true, false, 0, 0, since.timestamp_millis(), None),
            Line::Queued { since } => (true, true, 0, 0, since.timestamp_millis(), None),
            Line::Subagents { count, since } => (false, false, count, 0, key(since), None),
            Line::Working { since, notice } => {
                (false, false, 0, elapsed(since), key(since), notice)
            }
        };
        if self.compact_mode && !sending && !queued && waiting == 0 && elapsed_secs > 0 {
            let entry_id = if let Some(doc_id) = &self.doc_override {
                self.state
                    .read(cx)
                    .sub_transcript(doc_id)
                    .last()
                    .map(|e| e.id.clone())
            } else {
                self.state
                    .read(cx)
                    .transcript
                    .iter()
                    .rev()
                    .find(|e| e.role == MessageRole::Assistant)
                    .map(|e| e.id.clone())
            };
            if let Some(entry_id) = entry_id {
                self.compact_last_elapsed.insert(entry_id, elapsed_secs);
            }
        }
        // A transient status the agent reported (its model connection dropped
        // and it is reconnecting) replaces the word until it streams again;
        // the engine clears it on the next event or when the turn settles.
        if let Some(face) = self.coordinator_face(cx) {
            let streaming = matches!(
                self.row_model.rows().last().map(|row| &row.kind),
                Some(RowKind::LiveMarkdown { .. })
            );
            let progress = self
                .state
                .read(cx)
                .transcript
                .last()
                .and_then(intern_progress);
            let (activity, label) =
                intern_working_row(queued, waiting, notice, progress, streaming, elapsed_secs);
            let theme = Theme::of(cx).clone();
            // The thinking word shimmers, as a running tool's title does.
            let shimmer_started =
                (activity == InternActivity::Thinking && !cx.reduce_motion()).then(shimmer_epoch);
            return Some(
                div()
                    .debug_selector(|| "intern-working-row".into())
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pt(px(Theme::SPACE_LG))
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text_muted)
                    .child(active_intern_face(&face, 22., activity))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .child(shimmer_title(
                                format!("intern-working-{}", cx.entity_id()),
                                SharedString::from(label),
                                shimmer_started,
                                theme.text_muted,
                                theme.text,
                            )),
                    )
                    .into_any_element(),
            );
        }
        let word = working_word(queued, sending, waiting, notice, elapsed_secs);
        Some(self.render_activity_line(
            SharedString::from(word),
            Some(turn),
            (!sending && waiting == 0 && turn != 0).then(|| format_elapsed(elapsed_secs)),
            queued,
            cx,
        ))
    }

    /// The working line: the animated glyph, a rolling word and, during a
    /// turn, its elapsed time. `turn` keys the rolling text so a new turn's
    /// labels appear fresh.
    fn render_activity_line(
        &self,
        word: SharedString,
        turn: Option<i64>,
        timer: Option<String>,
        warn: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let turn = turn.unwrap_or_default();
        let theme = Theme::of(cx).clone();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(Theme::SPACE_SM))
            .pt(px(Theme::SPACE_LG))
            .text_size(crate::typography::text_xs())
            .child(crate::loaders::retro_loader(
                format!("working-mark-{}", cx.entity_id()),
                11.0,
                theme.loader_glyph(),
            ))
            .child(
                div()
                    .text_size(crate::typography::text_xs())
                    .text_color(if warn {
                        theme.warning
                    } else {
                        theme.text_muted
                    })
                    .child(crate::roll_text::roll_text(
                        format!("working-word-{}-{turn}", cx.entity_id()),
                        word,
                        cx.reduce_motion(),
                    )),
            )
            .when_some(timer, |el, timer| {
                // The timer ticks every second; its digits roll in place
                // (the unit suffix holds).
                el.child(
                    div()
                        .relative()
                        .top(px(1.0))
                        .text_color(theme.text_faint)
                        .child(crate::roll_text::roll_text(
                            format!("working-timer-{}-{turn}", cx.entity_id()),
                            SharedString::from(timer),
                            cx.reduce_motion(),
                        )),
                )
            })
            .into_any_element()
    }

    fn message_controls(
        &self,
        row: &Row,
        coordinator: bool,
        beside: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let is_user_row = matches!(row.kind, RowKind::User { .. });
        // Intern-attributed messages and activity notices draw their own
        // copy + time footer; a second hover strip would duplicate it.
        let own_footer = match &row.kind {
            RowKind::User { sender, .. } => {
                zuse_viewport::intern_issues::visible_sender(sender.clone(), cx)
                    .is_some_and(|sender| !(beside && sender.person.is_some()))
            }
            _ => false,
        };
        let hovered = self
            .hovered_entry
            .as_ref()
            .is_some_and(|(_, entry)| entry == &row.entry_id);
        let copied_message = self.copied_message.as_ref() == Some(&row.entry_id);
        let copy_text = row.copy_text.clone();
        let copy_entry_id = row.entry_id.clone();
        // Only a conversation's own transcript forks; a subagent tab's doc
        // is not a chat the engine can branch.
        let fork_chat_id = self
            .chat_id
            .clone()
            .filter(|_| !coordinator && self.doc_override.is_none() && row.copy_text.is_some());
        // An open Fork menu keeps its reply's footer up while the pointer
        // moves into the menu.
        let fork_menu_here = self
            .fork_menu
            .get()
            .is_some_and(|menu| menu.entry_id == row.entry_id);
        let worked_secs = self
            .row_model
            .worked_secs(&row.entry_id)
            .filter(|_| self.coordinator_face(cx).is_none());
        // A subagent tab's opening prompt was not sent from here: it keeps
        // no hover lane, so the reply sits at the ordinary turn gap below it.
        row.timestamp
            .filter(|_| !(is_user_row && self.doc_override.is_some()) && !own_footer)
            .map(|ms| {
                let timestamp = div()
                    .flex()
                    .gap(px(Theme::SPACE_MD))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted.opacity(0.55))
                    .child(SharedString::from(format_timestamp(ms, &chrono::Local)))
                    .children(worked_secs.map(|secs| SharedString::from(format_elapsed(secs))));
                let reaction_open = self.reaction_menu.as_ref() == Some(&row.entry_id);
                let actions = copy_text.as_ref().filter(|_| coordinator).map(|text| {
                    self.intern_message_actions(
                        row.entry_id.clone(),
                        text.clone(),
                        !is_user_row,
                        theme,
                        cx,
                    )
                });
                let copy = copy_text.map(|text| {
                    let entry_id = copy_entry_id.clone();
                    let fade_key = format!("copy-message-hover-{entry_id}");
                    div()
                        .id(SharedString::from(format!("copy-message-{entry_id}")))
                        .size(px(Theme::SPACE_MD * 2.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(Theme::CONTROL_RADIUS))
                        .cursor_pointer()
                        // Same quiet icon-button treatment as the copy action
                        // over transcript code blocks.
                        .bg(motion::hover_blend(
                            &fade_key,
                            gpui::transparent_black(),
                            crate::theme::ink(0.08),
                        ))
                        .on_hover(motion::hover_listener(fade_key))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.copy_message(entry_id.clone(), text.clone(), cx)
                        }))
                        .tip(if beside {
                            format!("Copy message · {}", format_timestamp(ms, &chrono::Local))
                        } else {
                            "Copy message".to_owned()
                        })
                        .child(
                            crate::icons::icon(if copied_message {
                                crate::icons::CHECK
                            } else {
                                crate::icons::COPY
                            })
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                        )
                });
                // Assistant replies can branch the conversation from here, with
                // the same split glyph as every other fork action: a small menu
                // picks a new tab in this thread or a new thread.
                let fork = fork_chat_id.filter(|_| !is_user_row).map(|chat_id| {
                    let fade_key = format!("fork-message-hover-{copy_entry_id}");
                    let entry_id = copy_entry_id.clone();
                    let button = div()
                        .id(SharedString::from(format!("fork-message-{copy_entry_id}")))
                        .debug_selector(|| "fork-message".into())
                        .size(px(Theme::SPACE_MD * 2.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(Theme::CONTROL_RADIUS))
                        .cursor_pointer()
                        .role(gpui::Role::Button)
                        .aria_label(tr(cx, msg::native::fork_chat))
                        .bg(if fork_menu_here {
                            crate::theme::ink(0.08)
                        } else {
                            motion::hover_blend(
                                &fade_key,
                                gpui::transparent_black(),
                                crate::theme::ink(0.08),
                            )
                        })
                        .on_hover(motion::hover_listener(fade_key))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, _| this.fork_menu.note_trigger_press()),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.toggle_fork_menu(entry_id.clone(), chat_id.clone(), window, cx);
                        }))
                        .when(!fork_menu_here, |button| button.tip("Fork chat"))
                        .child(
                            crate::icons::icon(crate::icons::FORK)
                                .size(px(14.0))
                                .text_color(if fork_menu_here {
                                    theme.text
                                } else {
                                    theme.text_muted
                                }),
                        );
                    div()
                        .relative()
                        .child(button)
                        .children(fork_menu_here.then(|| self.render_fork_menu(cx)).flatten())
                });
                let metadata = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(Theme::SPACE_SM));
                let edit = self.edit_from_here(row, coordinator, theme, cx);
                let visible = hovered || fork_menu_here || reaction_open || edit.busy;
                let (actions, reaction) = actions.unzip();
                if beside {
                    // Keep actions and the selected reaction inside the reserved
                    // side space. Hover never changes the text wrapping.
                    let buttons = div().flex().items_center().children(actions).children(copy);
                    return div()
                        .flex()
                        .items_center()
                        .h(px(24.))
                        .when(is_user_row, |d| d.justify_end())
                        .children(reaction.flatten())
                        .when(visible, |d| {
                            d.child(motion::fade_quick(
                                SharedString::from(format!("meta-{}", row.id)),
                                buttons,
                            ))
                        });
                }
                let prompt_link = (!coordinator)
                    .then(|| self.prompt_link_button(row, theme, cx))
                    .flatten();
                let metadata = metadata
                    .child(timestamp)
                    .children(actions)
                    .children(copy)
                    .children(prompt_link)
                    .children(edit.button)
                    .children(fork);
                div()
                    .h(px(Theme::SPACE_SM + Theme::SPACE_MD * 2.0))
                    .pt(px(Theme::SPACE_SM))
                    .when(coordinator, |d| d.h(px(Theme::SPACE_MD * 2.)).pt_0())
                    .w_full()
                    .flex()
                    .items_center()
                    // No horizontal inset: the original's `px-1` netted out flush
                    // because its message text was inset by the same amount (group
                    // padding 4 + inner VStack 4 = 8 = group 4 + px-1 4). Here the
                    // markdown text / user bubble sit AT the content column edges,
                    // so the label must too — assistant label's left edge on the
                    // text's first-character x, user label's right edge on the
                    // bubble's right edge (user-reported 4px drift).
                    .when(is_user_row, |el| el.justify_end())
                    .children(reaction.flatten())
                    .when(visible, |el| {
                        el.child(motion::fade_quick(
                            SharedString::from(format!("meta-{}", row.id)),
                            metadata,
                        ))
                    })
            })
    }

    fn render_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.row_model.rows().get(ix).cloned() else {
            return gpui::Empty.into_any_element();
        };
        self.rendered_rows.insert(row.id.clone());
        let theme = Theme::of(cx).clone();
        let workspace_root = {
            let state = self.state.read(cx);
            self.chat_id
                .as_deref()
                .and_then(|chat_id| state.chats.iter().find(|chat| chat.id == chat_id))
                .or_else(|| state.selected_chat_row())
                .and_then(|chat| chat.cwd.as_deref())
                .map(SharedString::from)
        };
        let coordinator = self.doc_override.is_none()
            && self
                .chat_id
                .as_deref()
                .is_some_and(|id| self.state.read(cx).coordinator_for_chat(id).is_some());
        let intern_reply = coordinator && row.is_reply_text();
        // Markdown is virtualized by block. Join neighboring blocks from
        // one text so a paragraph break stays inside the same bubble.
        let rows = self.row_model.rows();
        let above = ix
            .checked_sub(1)
            .and_then(|i| rows.get(i))
            .filter(|_| intern_reply)
            .and_then(|previous| previous.reply_join(&row));
        let below = rows
            .get(ix + 1)
            .filter(|_| intern_reply)
            .and_then(|next| row.reply_join(next));
        let joins_above = above == Some(ReplyJoin::Text);
        let joins_below = below == Some(ReplyJoin::Text);
        let top_gap = match above {
            Some(ReplyJoin::Text) => 0.,
            Some(ReplyJoin::Message) => 4.,
            None => self.row_top_gap(ix, &row),
        };
        // The last row must clear the composer/status stack the transcript
        // scrolls under PLUS the fade band above it, or the timestamp strip
        // (the row's lowest content) renders half-faded (or hidden) when the
        // transcript is pinned to the bottom.
        let is_last = ix + 1 == self.row_model.rows().len();
        let bottom_pad = if is_last {
            self.bottom_clearance + Theme::TRANSCRIPT_FADE_BAND + 8.0
        } else {
            0.0
        };
        // Live-run loader rides under the LAST row's content (above its
        // clearance pad), so it sits right beneath the working reply.
        let trailer = (ix + 1 == self.row_model.rows().len())
            .then(|| self.render_working_trailer(cx))
            .flatten();
        let history_loader = (self.history_loader.as_ref() == Some(&row.id))
            .then(|| self.render_history_loader(&row.id, &theme, cx));

        let own_bubble = coordinator
            && matches!(&row.kind, RowKind::User { sender, text, .. } if !text.is_empty()
                && zuse_viewport::intern_issues::visible_sender(sender.clone(), cx).is_none());
        let teammate_bubble = coordinator
            && matches!(&row.kind, RowKind::User { sender, text, .. } if !text.is_empty()
                && zuse_viewport::intern_issues::visible_sender(sender.clone(), cx)
                    .is_some_and(|sender| sender.person.is_some()));
        // Only the first words of a reply name the Intern. Rows of one entry
        // arrive together, so the label never moves as history loads above.
        let reply_label = (intern_reply
            && !self.row_model.rows()[..ix]
                .iter()
                .rev()
                .take_while(|earlier| earlier.entry_id == row.entry_id)
                .any(Row::is_reply_text))
        .then(|| {
            let id = self.chat_id.as_deref()?;
            let intern = self.state.read(cx).coordinator_for_chat(id)?;
            let face = zuse_viewport::intern_avatar::intern_face(&InternFace::of(intern), 16.);
            Some(
                zuse_viewport::intern_issues::speaker_label(
                    Some(face.into_any_element()),
                    Some(intern.config.name.clone().into()),
                    theme.text,
                )
                .debug_selector(move || format!("intern-name-{ix}"))
                .pb(px(5.)),
            )
        })
        .flatten();
        let beside = intern_reply || own_bubble || teammate_bubble;
        let mut strip = self.message_controls(&row, coordinator, beside, &theme, cx);
        // Reserve the same width on every paragraph of a joined reply,
        // even though only its final paragraph owns the buttons.
        let mut side_actions = beside.then(|| {
            let badge = match &row.kind {
                RowKind::User {
                    agent_reaction: Some(emoji),
                    ..
                } => self
                    .chat_id
                    .as_deref()
                    .and_then(|id| self.state.read(cx).coordinator_for_chat(id))
                    .map(|intern| {
                        let name = &intern.config.name;
                        div()
                            .id(SharedString::from(format!("agent-reaction-{}", row.id)))
                            .aria_label(format!("{name} reacted {emoji}"))
                            .tip(format!("{name}’s reaction"))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(28.))
                            .h(px(22.))
                            .ml(px(4.))
                            .rounded_full()
                            .bg(theme.muted_fill())
                            .child(crate::icons::reaction(emoji, 16.))
                    }),
                _ => None,
            };
            div()
                .w(px(if badge.is_some() { 142. } else { 110. }))
                .flex_none()
                .flex()
                .items_center()
                .when(!joins_below, |d| d.h(px(32.)))
                .when(own_bubble, |d| d.justify_end().pr(px(5.)))
                .when(!own_bubble, |d| d.pl(px(5.)))
                .children(strip.take())
                .children(badge)
        });
        let inner: AnyElement = match &row.kind {
            RowKind::User {
                sender: Some(sender),
                text,
                ..
            } if coordinator && row.is_intern_update() => {
                let attribution = match row.timestamp {
                    Some(ms) => {
                        format!("{} · {}", sender.name, format_timestamp(ms, &chrono::Local))
                    }
                    None => sender.name.clone(),
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme.text_muted)
                    .text_size(crate::typography::text_sm())
                    .line_height(px(18.))
                    .child(
                        crate::icons::icon(crate::icons::CHAT_ROUND_LINE)
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .id("intern-update")
                            .min_w_0()
                            .tip(attribution)
                            .child(SensitiveText::new(text.clone())),
                    )
                    .into_any_element()
            }
            RowKind::Markdown { tree, block_ix } | RowKind::LiveMarkdown { tree, block_ix }
                if self.doc_override.is_none()
                    && self.chat_id.is_some()
                    && tree
                        .blocks
                        .get(*block_ix)
                        .and_then(|top| zuse_markdown::visualization::from_block(&top.block))
                        .is_some() =>
            {
                if self.embedded_pages_hidden {
                    let height = self
                        .html_visuals
                        .get(&row.id)
                        .map_or(160.0, |frame| frame.read(cx).height());
                    return div().w_full().h(px(height)).into_any_element();
                }
                let reference =
                    zuse_markdown::visualization::from_block(&tree.blocks[*block_ix].block)
                        .unwrap();
                let chat = self.chat_id.clone().unwrap();
                let frame = self
                    .html_visuals
                    .get(&row.id)
                    .filter(|frame| frame.read(cx).path == reference.path)
                    .cloned()
                    .unwrap_or_else(|| {
                        let state = self.state.clone();
                        let frame = cx.new(|cx| {
                            crate::html_visual::HtmlVisual::new(reference.path, chat, state, cx)
                        });
                        let id = row.id.clone();
                        cx.subscribe(
                            &frame,
                            move |this, _, _: &crate::html_visual::HtmlVisualLayoutChanged, cx| {
                                this.diagram_layout_changed(std::slice::from_ref(&id), cx);
                            },
                        )
                        .detach();
                        self.html_visuals.insert(row.id.clone(), frame.clone());
                        frame
                    });
                div().w_full().child(frame).into_any_element()
            }
            RowKind::User {
                sender,
                origin,
                text,
                mentions,
                attachments,
                badges,
                files,
                pending,
                full_prompt,
                intern,
                ..
            } => {
                let origin = origin.clone();
                let full_prompt = full_prompt.clone();
                let intern = *intern;
                let attachments = attachments.clone();
                let badges = badges.clone();
                let files = files.clone();
                let text = text.clone();
                let mentions = mentions.clone();
                let pending = *pending;
                // A teammate's message carries their name; the viewer's own
                // messages stay plain, right-aligned bubbles.
                let sender = zuse_viewport::intern_issues::visible_sender(sender.clone(), cx);
                // Chips ride ABOVE the bubble, right-aligned: context pills
                // first, then attachments and mentioned files. A message with
                // no text of its own shows no bubble at all.
                if let Some(sender) = sender.as_ref().filter(|s| s.activity) {
                    // A thread's report shows as one notice line, never as
                    // the report the Intern's agent reads.
                    let report = thread_report(self.state.read(cx), sender, &text);
                    let mut marker = thread_report_marker(&row.id, &report, &theme);
                    if let Some(thread) = report.thread.clone() {
                        let title = report.name.clone();
                        marker = marker.on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(TranscriptEvent::OpenInternThread {
                                thread: thread.clone(),
                                title: title.clone(),
                            });
                        }));
                    }
                    marker.into_any_element()
                } else {
                    let mut column = div().w_full().flex().flex_col();
                    // In an Intern's chat a bubble opens with who is speaking,
                    // like the Intern's own replies.
                    let teammate = sender
                        .as_ref()
                        .filter(|sender| coordinator && sender.person.is_some());
                    let mut speaker = (teammate.is_some() || origin.is_some()).then(|| {
                        zuse_viewport::intern_issues::speaker_label(
                            teammate.and_then(zuse_viewport::intern_issues::speaker_photo),
                            teammate.map(|sender| sender.name.clone().into()),
                            theme.text,
                        )
                        .pb(px(4.))
                        .children(origin.clone().map(
                            |(service, place)| {
                                let mark = match service {
                                    zuse_protocol::slack::Service::Slack => {
                                        crate::icons::SLACK_MARK
                                    }
                                    zuse_protocol::slack::Service::Discord => {
                                        crate::icons::DISCORD_MARK
                                    }
                                };
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_color(theme.text_muted)
                                    .child(gpui::img(mark).size(px(12.)))
                                    .child(place)
                            },
                        ))
                    });
                    // Attachments alone draw no bubble: name the sender over them.
                    if text.is_empty() {
                        column = column.children(speaker.take());
                    }
                    let teammate = teammate.is_some();
                    if !badges.is_empty() {
                        let pills: Vec<AnyElement> = badges
                            .iter()
                            .enumerate()
                            .map(|(bix, badge)| {
                                crate::badges::render(
                                    SharedString::from(format!("{}#badge{bix}", row.id)),
                                    badge,
                                    &theme,
                                    window,
                                    cx,
                                )
                            })
                            .collect();
                        column = column.child(
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .justify_end()
                                .items_center()
                                .gap(px(6.0))
                                .pb(px(6.0))
                                .children(pills),
                        );
                    }
                    if !attachments.is_empty() || !files.is_empty() {
                        column = column.child(
                            self.render_user_attachments(&row.id, &attachments, &files, window, cx)
                                .justify_end()
                                .pb(px(6.0)),
                        );
                    }
                    if !text.is_empty() {
                        // `min_w_0` is load-bearing: gpui text answers min/max-content
                        // probes with its UNWRAPPED width, so without it the bubble's
                        // automatic min-size is the full single-line width — the flex
                        // item can't shrink, `justify_end` pushes the overflow off the
                        // left edge, and long prompts render as one clipped line
                        // instead of wrapping inside the 80% column cap.
                        let bubble = format!("user-message-{}", row.entry_id);
                        column = column.child(
                            div()
                                .debug_selector(move || bubble)
                                .w_full()
                                .flex()
                                .when(sender.is_none(), |d| d.justify_end())
                                .when(own_bubble, |d| d.items_end().children(side_actions.take()))
                                .child(
                                    div()
                                        .min_w_0()
                                        .max_w(px(self.content_width
                                            * if sender.is_some() && !teammate { 1.0 } else { 0.8 }))
                                        .bg(if own_bubble {
                                            theme.own_bubble_fill()
                                        } else {
                                            theme.user_bubble_fill()
                                        })
                                        // A speech-bubble corner toward the sender.
                                        .rounded(px(if coordinator { INTERN_BUBBLE_RADIUS } else { 12.0 }))
                                        .when(sender.is_some() && !teammate, |d| d.w_full())
                                        .when(sender.is_none() && self.coordinator_face(cx).is_none(), |d| d.rounded_tr(px(4.0)))
                                        .px(px(14.0))
                                        .py(px(8.0))
                                        .text_size(crate::typography::text_md())
                                        .line_height(crate::typography::ui_rems(USER_LINE_HEIGHT))
                                        .when(coordinator, |d| {
                                            d.text_size(crate::typography::ui_rems(crate::markdown::render::INTERN_TEXT_SIZE))
                                        })
                                        .when(!coordinator && sender.is_some(), |d| {
                                            d.text_size(crate::typography::ui_rems(13.))
                                                .line_height(crate::typography::ui_rems(19.))
                                        })
                                        .text_color(theme.text)
                                        .when(pending, |el| el.opacity(0.65))
                                        .when_some(sender.as_ref().filter(|_| !teammate), |d, sender| {
                                            d.child(if intern {
                                                zuse_viewport::intern_issues::sender_header_labeled(
                                                    sender,
                                                    zuse_protocol::slack::MessageSource::INTERN_LABEL,
                                                )
                                            } else {
                                                zuse_viewport::intern_issues::sender_header(
                                                    sender,
                                                    row.timestamp.unwrap_or_default(),
                                                )
                                            })
                                        })
                                        .children(speaker)
                                        .child(self.render_user_body(
                                            &row.id,
                                            ix,
                                            text.clone(),
                                            mentions,
                                            &theme,
                                            window,
                                            cx,
                                        ))
                                        .when_some(full_prompt.clone(), |d, full| {
                                            d.child(self.render_intern_prompt(
                                                &row.id, ix, full, &theme, cx,
                                            ))
                                        }),
                                )
                                .when(teammate_bubble, |d| {
                                    d.items_end().children(side_actions.take())
                                }),
                        );
                    }
                    if sender.is_some() && !teammate_bubble {
                        column = column.child(zuse_viewport::intern_issues::sender_footer(
                            text.to_string(),
                            row.timestamp.unwrap_or_default(),
                        ));
                    }
                    let note = self.message_notes.get(row.entry_id.as_ref());
                    if let Some(failed) = note.and_then(|note| note.failed.as_ref()) {
                        column = column.child(self.render_failed_note(
                            &row.entry_id,
                            failed,
                            &theme,
                            cx,
                        ));
                    }
                    if note.is_some_and(|note| note.settings_kept) {
                        column = column.child(
                            div()
                                .debug_selector(|| "settings-kept".into())
                                .w_full()
                                .flex()
                                .justify_end()
                                .pt(px(4.0))
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .child(zuse_message_trace::code::SETTINGS_KEPT.text),
                        );
                    }
                    column.into_any_element()
                }
            }
            RowKind::Markdown { tree, block_ix } => {
                let link = self.link_ui(cx);
                let tree = self.inline_code_tree(tree, link.as_ref(), cx);
                let Some(top) = tree.blocks.get(*block_ix) else {
                    return gpui::Empty.into_any_element();
                };
                let code = self.code_uis_for(&row.id, &top.block, *block_ix, cx);
                let opts = RenderOptions {
                    transcript: true,
                    intern_reply,
                    tasks: None,
                    media: Some(self.diagram_media(cx)),
                    row_key: row.id.clone(),
                    veil: None,
                    cache: (!render_cache_disabled()).then(|| self.render_cache.clone()),
                    now: Instant::now(),
                    copy: Some(self.copy_ui_for(&row.id, cx)),
                    link,
                    workspace_root: workspace_root.clone(),
                    code,
                    centered: false,
                };
                let highlight = self.code_highlight_for(&row.id, &tree, Some(*block_ix), cx);
                let el = render::render_block(
                    &top.block,
                    *block_ix,
                    *block_ix,
                    &opts,
                    &theme,
                    window,
                    highlight
                        .get(block_ix)
                        .and_then(|o| o.as_deref())
                        .map(|document| document.lines.as_slice()),
                );
                self.with_reply_images(el, &tree, *block_ix, &opts, &theme, cx)
            }
            RowKind::LiveMarkdown { tree, block_ix } => {
                let link = self.link_ui(cx);
                let tree = self.inline_code_tree(tree, link.as_ref(), cx);
                let Some(top) = tree.blocks.get(*block_ix) else {
                    return gpui::Empty.into_any_element();
                };
                let code = self.code_uis_for(&row.id, &top.block, *block_ix, cx);
                // Per-appended-chunk fade veil (opacity only — layout commits
                // instantly). Reduced motion renders with no veil at all.
                // Baseline rows (text already streamed when the transcript
                // attached) start seeded: the existing reply must not fade in
                // on a session switch — only fresh appends animate.
                let reduced_motion = motion::reduced_motion(cx);
                if reduced_motion {
                    // Motion can resume mid-stream (background pause, or the OS
                    // setting flipping back). Text painted meanwhile is already
                    // on screen, so the next veil seeds it rather than
                    // dissolving the reply in again.
                    self.veils.remove(&row.id);
                    self.row_model.seed_veil(row.id.clone());
                }
                let seed_history = !self.veils.contains_key(&row.id)
                    && self.row_model.historical_markdown(&row.id).is_some();
                // An Intern message easing in fades as one piece, bubble and
                // text together: the text it arrived with is its baseline,
                // and only what streams in after that fades on its own.
                let entering = intern_reply
                    && self
                        .entrances
                        .progress(&row.entry_id, Instant::now())
                        .is_some();
                let veil = (!reduced_motion).then(|| {
                    self.veils
                        .entry(row.id.clone())
                        .or_insert_with(|| {
                            if seed_history || entering || self.row_model.veil_seeded(&row.id) {
                                Rc::new(RefCell::new(RowVeil::seeded()))
                            } else {
                                Rc::default()
                            }
                        })
                        .clone()
                });
                // A streaming fence may still be growing, so only blocks the
                // reply has already moved past draw diagrams: a later row of
                // the same entry proves this block is complete. The tail
                // keeps its source until the next block or completion, and
                // per-token commits never start a render.
                let settled = self
                    .row_model
                    .rows()
                    .get(ix + 1)
                    .is_some_and(|next| next.entry_id == row.entry_id);
                let opts = RenderOptions {
                    transcript: true,
                    intern_reply,
                    tasks: None,
                    media: settled.then(|| self.diagram_media(cx)),
                    row_key: row.id.clone(),
                    veil: veil.clone(),
                    cache: (!render_cache_disabled()).then(|| self.render_cache.clone()),
                    now: Instant::now(),
                    copy: Some(self.copy_ui_for(&row.id, cx)),
                    link,
                    workspace_root: workspace_root.clone(),
                    code,
                    centered: false,
                };
                if seed_history && let Some(veil) = &veil {
                    if let Some(RowKind::LiveMarkdown { tree, block_ix }) = self
                        .row_model
                        .historical_markdown(&row.id)
                        .map(|historical| &historical.kind)
                        && let Some(top) = tree.blocks.get(*block_ix)
                    {
                        // Use the renderer's own nested element keys and text
                        // flattening, but never cache/paint the historical tree.
                        let seed_opts = RenderOptions {
                            cache: None,
                            link: None,
                            // Seed fences as source text, never request diagrams.
                            media: None,
                            ..opts.clone()
                        };
                        let _ = render::render_block(
                            &top.block, *block_ix, *block_ix, &seed_opts, &theme, window, None,
                        );
                        veil.borrow_mut().finish_seeding();
                    }
                }
                let highlight = self.code_highlight_for(&row.id, &tree, Some(*block_ix), cx);
                let timer = frame_stats_enabled().then(Instant::now);
                let el = render::render_block(
                    &top.block,
                    *block_ix,
                    *block_ix,
                    &opts,
                    &theme,
                    window,
                    highlight
                        .get(block_ix)
                        .and_then(|o| o.as_deref())
                        .map(|document| document.lines.as_slice()),
                );
                if let Some(start) = timer {
                    record_live_frame_us(start.elapsed().as_micros() as u64);
                }
                // The attach pass for this row is done (every element rendered
                // above seeded its baseline synchronously): elements appearing
                // from the NEXT pass on are newly streamed and fade normally.
                if let Some(veil) = &veil {
                    veil.borrow_mut().finish_seeding();
                }
                // Share the loaders' bounded clock. A display-frame callback
                // here would pin the transcript to 60/120Hz for the whole
                // stream, bypassing the clock even with no loader mounted.
                if veil.is_some_and(|v| v.borrow().is_fading()) {
                    motion::pulse_lease(cx.entity_id(), cx);
                }
                if settled {
                    self.with_reply_images(el, &tree, *block_ix, &opts, &theme, cx)
                } else {
                    el
                }
            }
            RowKind::InternOutcome { label, thread } => {
                // A thread its Intern knows opens beside the chat.
                let state = self.state.read(cx);
                let open = thread.as_ref().and_then(|thread| {
                    let intern = state
                        .interns
                        .iter()
                        .find(|z| z.workers.iter().any(|worker| worker.chat_id == &**thread))?;
                    let title = state
                        .chats
                        .iter()
                        .find(|chat| chat.id == &**thread)
                        .and_then(|chat| chat.title.as_deref());
                    Some((
                        thread.to_string(),
                        zuse_viewport::intern_issues::desktop_thread_label(intern, thread, title),
                    ))
                });
                let line = div()
                    .id(SharedString::from(format!("{}-outcome", row.id)))
                    .debug_selector(|| "intern-outcome".into())
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text_muted)
                    .child(SensitiveText::new(label.clone()));
                match open {
                    Some((thread, title)) => line
                        .role(gpui::Role::Link)
                        .cursor_pointer()
                        .hover(|style| style.text_color(theme.text))
                        .tip("Open beside the chat")
                        .child(
                            div()
                                .flex_none()
                                .text_color(theme.text_muted.opacity(0.6))
                                .child("·"),
                        )
                        .child(div().flex_none().child("Open"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(TranscriptEvent::OpenInternThread {
                                thread: thread.clone(),
                                title: title.clone(),
                            });
                        }))
                        .into_any_element(),
                    None => line.into_any_element(),
                }
            }
            RowKind::AutomationSaved { id, name, enabled } => {
                let automation_id = id.to_string();
                automation_saved_marker(&row.id, name, *enabled, &theme)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(TranscriptEvent::OpenInternAutomation {
                            automation_id: automation_id.clone(),
                        });
                    }))
                    .into_any_element()
            }
            RowKind::ToolGroup {
                tools,
                live,
                summary,
                compact_shell,
                compactions,
            } => self.render_tool_group(
                &row.id,
                tools,
                summary,
                *live,
                *compact_shell,
                *compactions,
                &theme,
                cx,
            ),
            RowKind::WorkflowRun { tool } => self.render_workflow_run(&row.id, tool, &theme, cx),
            RowKind::Compaction(state) => {
                let shimmer_started =
                    (*state == Compaction::Running && !cx.reduce_motion()).then(shimmer_epoch);
                compaction_divider(&row.id, *state, shimmer_started, &theme, cx)
            }
            RowKind::InputChip {
                header,
                request_id,
                resolved,
                answered,
                reserved,
            } => {
                if *reserved {
                    crate::question_card::reserved_card(answered, request_id.clone(), &theme)
                } else if answered.is_empty() {
                    input_chip(header.clone(), *resolved, &theme)
                } else {
                    let mut tiles = |ix: usize, item: &AnsweredQuestion| {
                        let id = SharedString::from(format!("{}#answer{ix}", row.id));
                        self.render_user_attachments(&id, &item.files, &[], window, cx)
                    };
                    answered_card(answered, &mut tiles, &theme)
                }
            }
            RowKind::GeneratedImage {
                owner,
                path,
                name,
                mime_type,
            } => self.render_generated_image(&row.id, owner, path, name, mime_type, cx),
            RowKind::Visual { owner, path, title } => {
                self.render_visual(&row.id, owner, path, title, cx)
            }
            RowKind::UiBlock { spec } => self.render_ui_block(&row.id, &row.entry_id, spec, cx),
            RowKind::McpApp(part) => self.render_mcp_app(&row.id, part, cx),
            RowKind::AgentSwitch { from, to } => {
                zuse_viewport::activity::agent_switch_notice(from, to, theme.text_muted)
                    .into_any_element()
            }
            RowKind::ImageGeneration {
                tool,
                assets,
                streaming,
            } => self.render_image_generation(&row.id, tool, assets, *streaming, cx),
            RowKind::ErrorChip { message } => error_chip(message.clone(), &theme),
            RowKind::ForkMarker { source_title, .. } => fork_marker(source_title.clone(), &theme),
            RowKind::Moved { label } => labeled_rule(label.clone().into_any_element(), &theme),
            RowKind::PullRequestCard { opened } => {
                self.render_pull_request_card(&row.id, opened, cx)
            }
        };
        let inner = if intern_reply {
            let width = gpui::relative(0.88);
            div()
                .w_full()
                .flex()
                // The bubble fills the row: the controls beside it can be taller
                // than a one-line paragraph, which would split a joined reply.
                .items_stretch()
                .child(
                    div()
                        .debug_selector(move || format!("intern-reply-{ix}"))
                        .min_w_0()
                        .max_w(width)
                        .when(joins_above || joins_below, |d| d.w(width))
                        .bg(theme.user_bubble_fill())
                        .border_color(theme.border)
                        .border_l_1()
                        .border_r_1()
                        .px(px(12.))
                        .pt(px(if !joins_above {
                            8.
                        } else if row.is_heading() {
                            render::INTERN_HEADING_GAP
                        } else {
                            render::INTERN_BLOCK_GAP
                        }))
                        .when(!joins_above, |d| {
                            d.border_t_1()
                                .rounded_t(px(INTERN_BUBBLE_RADIUS))
                                .when(above.is_some(), |d| d.rounded_tl(px(4.)))
                        })
                        .when(!joins_below, |d| {
                            d.border_b_1()
                                .rounded_b(px(INTERN_BUBBLE_RADIUS))
                                .when(below.is_some(), |d| d.rounded_bl(px(4.)))
                                .pb(px(8.))
                        })
                        .children(reply_label)
                        .child(inner),
                )
                .children(side_actions.map(|actions| actions.self_end()))
                .into_any_element()
        } else {
            inner
        };
        // An Intern's message arriving while its chat is open eases in, the
        // way its thinking line moved below it; history and rows scrolled
        // back into view stay still.
        let entering = (intern_reply && !motion::reduced_motion(cx))
            .then(|| self.entrances.progress(&row.entry_id, Instant::now()))
            .flatten();
        let inner = match entering {
            Some(t) => {
                window.request_animation_frame();
                motion::message_in(div().w_full(), t)
                    .child(inner)
                    .into_any_element()
            }
            None => inner,
        };
        // An Intern's chat opens under the day and time it started.
        let opening_label = (ix == 0 && coordinator && history_loader.is_none())
            .then(|| self.intern_opening_label(cx))
            .flatten();
        // Diagram fences this row just requested start rendering after layout.
        self.ensure_diagram_worker(cx);

        let entry_id = row.entry_id.clone();
        let row_id = row.id.clone();
        let outer = div()
            .id(row.id.clone())
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    let next = Some((row_id.clone(), entry_id.clone()));
                    if this.hovered_entry != next {
                        let entry_changed = this
                            .hovered_entry
                            .as_ref()
                            .is_none_or(|(_, entry)| entry != &entry_id);
                        this.hovered_entry = next;
                        if entry_changed {
                            cx.notify();
                        }
                    }
                } else if this
                    .hovered_entry
                    .as_ref()
                    .is_some_and(|(row, _)| row == &row_id)
                {
                    // Only the row that OWNS the current reveal may clear it —
                    // a stale leave from an earlier row must not blank the
                    // strip the newly entered row just lit.
                    this.hovered_entry = None;
                    cx.notify();
                }
            }))
            .w_full()
            .flex()
            .justify_center()
            .pt(px(top_gap))
            .pb(px(bottom_pad))
            // Keep side gutters as the configurable column shrinks to fit.
            .px(px(48.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(self.content_width))
                    .min_w_0()
                    .children(history_loader)
                    .children(opening_label)
                    .child(inner)
                    .children(strip)
                    .children(trailer),
            );
        let Some(work_id) = row.compact_fold.clone() else {
            return outer.into_any_element();
        };

        // Compact work-fold body row: the shell header tweens ONE shared
        // height budget across these sibling rows — each row clips to
        // `budget - prefix`, reproducing an ordinary fold's single
        // overflow-hidden container. A prepaint probe keeps the row's
        // natural height current so the tween never needs its layout ahead
        // of time.
        let probe = self
            .compact_fold_heights
            .entry(row.id.clone())
            .or_insert_with(|| Rc::new(Cell::new(0.0)))
            .clone();
        let body = div().relative().flex_none().w_full().child(outer).child(
            canvas(
                move |bounds, _, _| {
                    let height = f32::from(bounds.size.height);
                    if (probe.get() - height).abs() > 0.5 {
                        probe.set(height);
                    }
                },
                |_, _, _, _| (),
            )
            .absolute()
            .inset_0(),
        );
        let fold = self.fold(&work_id);
        let open = fold.open.unwrap_or(false);
        let reduce_motion = motion::reduced_motion(cx);
        let now = Instant::now();
        let animating = !reduce_motion
            && fold
                .toggled_at
                .is_some_and(|at| at.elapsed() < TOOL_FOLD.total());
        if !animating {
            // Settled states render plain — open rows untouched, closed rows
            // empty until the settle sweep drops them from the row list.
            return if open {
                body.into_any_element()
            } else {
                gpui::Empty.into_any_element()
            };
        }
        let (prefix, own, total) = compact_fold_geometry(
            &self.row_model.rows(),
            &self.compact_fold_heights,
            &work_id,
            ix,
        );
        let clip = (compact_body_height(fold, total, reduce_motion, now) - prefix).clamp(0.0, own);
        if own > 0.0 && clip >= own {
            return body.into_any_element();
        }
        if own > 0.0 && clip <= 0.0 {
            return gpui::Empty.into_any_element();
        }
        let view = cx.entity_id();
        div()
            .relative()
            .w_full()
            .overflow_hidden()
            .h(px(clip))
            .child(body)
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        window.on_next_frame(move |_, cx| cx.notify(view));
                    },
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    fn copy_message(&mut self, entry_id: SharedString, text: SharedString, cx: &mut Context<Self>) {
        cx.stop_propagation();
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        self.copied_message = Some(entry_id);
        self.copied_message_clear = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1200))
                .await;
            this.update(cx, |this, cx| {
                this.copied_message = None;
                this.copied_message_clear = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Copy-button wiring for one row's code blocks ([`render::CopyUi`]):
    /// click writes the block's code to the clipboard and shows a transient
    /// "Copied" check on that block for ~1.2s (overlay — no layout shift).
    fn copy_ui_for(&self, row_id: &SharedString, cx: &mut Context<Self>) -> render::CopyUi {
        let copied_ix = self
            .copied_code
            .as_ref()
            .filter(|(id, _)| id == row_id)
            .map(|(_, ix)| *ix);
        let row_key = row_id.clone();
        let entity = cx.weak_entity();
        let handler: Rc<dyn Fn(usize, SharedString, &mut Window, &mut gpui::App)> =
            Rc::new(move |ix, code, _window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
                let row_key = row_key.clone();
                entity
                    .update(cx, |this, cx| {
                        this.copied_code = Some((row_key, ix));
                        this.copied_clear = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(1200))
                                .await;
                            this.update(cx, |this, cx| {
                                this.copied_code = None;
                                this.copied_clear = None;
                                cx.notify();
                            })
                            .ok();
                        }));
                        cx.notify();
                    })
                    .ok();
            });
        render::CopyUi { handler, copied_ix }
    }

    /// Interactive layout/scroll plumbing for one agent Markdown fence. The
    /// persisted Fit choice is global, while each block retains only its own
    /// ephemeral horizontal offset and hover/drag state.
    fn code_ui_for(
        &mut self,
        row_id: &SharedString,
        block_ix: usize,
        cx: &mut Context<Self>,
    ) -> render::CodeUi {
        let key: SharedString = format!("{row_id}#code{block_ix}").into();
        let runtime = self.code_fences.entry(key.clone()).or_default();
        render::code_ui_for(
            key,
            crate::settings::current(cx).code_fences_fit_content,
            runtime,
            cx.weak_entity(),
            |transcript| &mut transcript.code_fences,
        )
    }
    fn code_uis_for(
        &mut self,
        row_id: &SharedString,
        block: &Block,
        block_ix: usize,
        cx: &mut Context<Self>,
    ) -> Option<HashMap<usize, render::CodeUi>> {
        let indices = render::code_block_indices(block, block_ix);
        (!indices.is_empty()).then(|| {
            indices
                .into_iter()
                .map(|ix| (ix, self.code_ui_for(row_id, ix, cx)))
                .collect()
        })
    }

    /// Request highlights for the code blocks of a tree. `only` limits to one
    /// block index (split rows); `None` covers the whole tree (live rows).
    fn code_highlight_for(
        &mut self,
        row_id: &SharedString,
        tree: &Arc<BlockTree>,
        only: Option<usize>,
        cx: &mut Context<Self>,
    ) -> HashMap<usize, Option<Arc<zuse_syntax::HighlightedDocument>>> {
        let mut out = HashMap::new();
        for (ix, top) in tree.blocks.iter().enumerate() {
            if only.is_some_and(|o| o != ix) {
                continue;
            }
            if let Block::CodeBlock { language, code } = &top.block
                && let Some(lang) = language
                    .as_deref()
                    .and_then(zuse_syntax::language_for_alias)
            {
                out.insert(
                    ix,
                    self.highlights.request(row_id.clone(), ix, lang, code, cx),
                );
            }
        }
        out
    }

    fn tool_diff_highlight_for(
        &mut self,
        row_id: &SharedString,
        tool_ix: usize,
        detail: &ToolDetail,
        cx: &mut Context<Self>,
    ) -> Option<Arc<crate::changes::DiffHighlights>> {
        let ToolDetail::Diff {
            file,
            old_text,
            new_text,
        } = detail
        else {
            return None;
        };
        let cache_row: SharedString = format!("{row_id}#tool-diff-{tool_ix}").into();
        let old = match old_text {
            Some(source) => {
                let path = file.old_path.as_deref().unwrap_or(&file.path);
                let lang = zuse_syntax::language_for_path(path)?;
                Some(
                    self.highlights
                        .request(cache_row.clone(), 0, lang, source, cx)?,
                )
            }
            None => None,
        };
        let new = match new_text {
            Some(source) => {
                let lang = zuse_syntax::language_for_path(&file.path)?;
                Some(self.highlights.request(cache_row, 1, lang, source, cx)?)
            }
            None => None,
        };
        Some(Arc::new(crate::changes::DiffHighlights { old, new }))
    }
}

/// Resolve live display metadata for any Zuse MCP `create_chat` / `create_chats`
/// items in `tools`. For legacy `create_chats` calls recorded before badges were
/// kept (`input: None`), expands them to the parent chat's unclaimed child chats
/// so existing conversations render the same subagent group.
fn resolve_child_chat_tools<'a>(
    tools: &'a [ToolItem],
    parent_chat_id: Option<&str>,
    state: &crate::state::AppState,
    now: chrono::DateTime<chrono::Utc>,
) -> (std::borrow::Cow<'a, [ToolItem]>, Vec<Option<ChildChatMeta>>) {
    if !tools.iter().any(|t| is_child_chat_spawn_call(&t.call)) {
        return (std::borrow::Cow::Borrowed(tools), vec![None; tools.len()]);
    }
    let mut children: Vec<&zuse_protocol::Chat> = parent_chat_id
        .map(|parent| {
            let mut list: Vec<_> = state
                .chats
                .iter()
                .filter(|chat| chat.parent_chat_id.as_deref() == Some(parent) && !chat.archived)
                .collect();
            list.sort_by_key(|chat| chat.created_at);
            list
        })
        .unwrap_or_default();
    let mut claimed: std::collections::HashSet<String> = std::collections::HashSet::new();
    for tool in tools {
        if let Some((_, Some(input))) = zuse_child_chat_call(&tool.call)
            && let Some(id) = input.get("chatId").and_then(serde_json::Value::as_str)
        {
            claimed.insert(id.to_owned());
        }
    }
    let needs_legacy_expand = tools.iter().any(|tool| {
        matches!(
            zuse_child_chat_call(&tool.call),
            Some(("create_chats", None))
        ) && children.iter().any(|c| !claimed.contains(&c.id))
    });
    let effective: std::borrow::Cow<'a, [ToolItem]> = if needs_legacy_expand {
        let mut expanded = Vec::with_capacity(tools.len() + children.len());
        for tool in tools {
            if matches!(
                zuse_child_chat_call(&tool.call),
                Some(("create_chats", None))
            ) {
                let unclaimed: Vec<String> = children
                    .iter()
                    .filter(|c| !claimed.contains(&c.id))
                    .map(|c| c.id.clone())
                    .collect();
                if !unclaimed.is_empty() {
                    for (ix, child_id) in unclaimed.into_iter().enumerate() {
                        claimed.insert(child_id.clone());
                        expanded.push(ToolItem {
                            part_id: format!("{}#legacy{ix}", tool.part_id),
                            call: ToolCall::Mcp {
                                server: "zuse".into(),
                                tool: "create_chat".into(),
                                input: Some(serde_json::json!({ "chatId": child_id })),
                            },
                            computer_request: None,
                            computer_name: None,
                            is_error: tool.is_error,
                            resolved: tool.resolved,
                            detail: None,
                            invocation: None,
                            output_ref: None,
                            output_bytes: None,
                            diff_ref: None,
                            subagent_ref: None,
                            subagent_status: None,
                            subagent_tail: None,
                            kind: ToolItemKind::Call,
                            images: Arc::from([]),
                        });
                    }
                    continue;
                }
            }
            expanded.push(tool.clone());
        }
        std::borrow::Cow::Owned(expanded)
    } else {
        std::borrow::Cow::Borrowed(tools)
    };

    let mut metas = Vec::with_capacity(effective.len());
    for tool in effective.iter() {
        if !is_child_chat_spawn_call(&tool.call) {
            metas.push(None);
            continue;
        }
        let input = zuse_child_chat_call(&tool.call).and_then(|(_, input)| input);
        let badge_chat_id = input
            .and_then(|v| v.get("chatId"))
            .and_then(serde_json::Value::as_str);
        let badge_title = input
            .and_then(|v| v.get("title"))
            .and_then(serde_json::Value::as_str);
        let badge_harness = input
            .and_then(|v| v.get("harness"))
            .and_then(serde_json::Value::as_str);
        let badge_model = input
            .and_then(|v| v.get("model"))
            .and_then(serde_json::Value::as_str);

        let matched_chat = if let Some(id) = badge_chat_id {
            state.chats.iter().find(|chat| chat.id == id)
        } else if let Some(title) = badge_title {
            let found = children
                .iter()
                .position(|chat| {
                    !claimed.contains(&chat.id) && chat.title.as_deref() == Some(title)
                })
                .map(|ix| children.remove(ix));
            if let Some(chat) = found {
                claimed.insert(chat.id.clone());
            }
            found
        } else {
            let found = children
                .iter()
                .position(|chat| !claimed.contains(&chat.id))
                .map(|ix| children.remove(ix));
            if let Some(chat) = found {
                claimed.insert(chat.id.clone());
            }
            found
        };

        let status = if tool.is_error {
            SubagentStatus::Failed
        } else if let Some(chat) = matched_chat {
            child_chat_status(state, chat, now)
        } else if !tool.resolved {
            SubagentStatus::Running
        } else {
            SubagentStatus::Done
        };
        let running = matches!(status, SubagentStatus::Running);
        let failed = matches!(status, SubagentStatus::Failed);
        let title: SharedString = matched_chat
            .and_then(|chat| chat.title.as_deref())
            .filter(|t| !t.trim().is_empty())
            .or(badge_title)
            .unwrap_or("Agent")
            .to_owned()
            .into();
        let detail: SharedString = match matched_chat
            .and_then(|chat| chat.last_message_preview.as_deref())
            .map(single_line)
        {
            Some(preview) if !preview.is_empty() && !failed => preview.into(),
            _ if failed => "Failed".into(),
            _ if running => "Running".into(),
            _ => "Done".into(),
        };
        let model: Option<SharedString> = matched_chat
            .and_then(|chat| chat.config.as_ref())
            .and_then(|config| config.model.as_deref())
            .or(badge_model)
            .filter(|m| !m.trim().is_empty())
            .map(|m| SharedString::from(m.to_owned()));
        let brand = matched_chat
            .and_then(|chat| chat.config.as_ref())
            .map(|config| {
                crate::pickers::agent_brand_icon(
                    crate::pickers::chat_provider(config),
                    config.model.as_deref(),
                )
            })
            .or_else(|| {
                badge_harness
                    .and_then(|h| {
                        serde_json::from_value::<zuse_protocol::HarnessId>(serde_json::json!(h))
                            .ok()
                    })
                    .map(|harness| crate::pickers::agent_brand_icon(harness, badge_model))
            })
            .or_else(|| {
                badge_model
                    .map(|m| crate::pickers::maker_brand_icon(crate::pickers::ModelMaker::of(m, m)))
            });
        metas.push(Some(ChildChatMeta {
            chat_id: matched_chat
                .map(|chat| chat.id.clone())
                .or_else(|| badge_chat_id.map(str::to_owned)),
            title,
            detail,
            status,
            model,
            brand,
        }));
    }
    (effective, metas)
}

impl Transcript {
    fn render_tool_group(
        &mut self,
        row_id: &SharedString,
        tools: &Arc<Vec<ToolItem>>,
        summary: &ToolGroupSummary,
        live: bool,
        compact_shell: bool,
        compactions: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let diff_mode = crate::changes::DiffMode::from_split(self.split_diffs);
        let mut fold = self.folds.get(row_id).copied().unwrap_or_default();
        let file_opener = self.tool_file_opener(cx);
        let (effective_tools, child_metas) = resolve_child_chat_tools(
            tools,
            self.chat_id.as_deref(),
            self.state.read(cx),
            chrono::Utc::now(),
        );
        let all_tools = effective_tools.as_ref();
        // Agent/spawn chips never fold: they are their own row, always open,
        // no "Called N tools" header — a running subagent stays visible.
        // Compact mode is the exception: EVERYTHING sits under the one work
        // accordion, spawn chips included.
        let face = self.coordinator_face(cx);
        let collapses = compact_shell || face.is_some() || tool_group_collapses(all_tools);
        let activity = face.as_ref().and_then(|face| {
            if !live {
                return None;
            }
            let pending = all_tools.iter().rev().find(|t| !t.resolved)?;
            Some(active_intern_face(face, 22., intern_activity(pending)))
        });
        // Several subagents get the delegation header: their provider marks
        // stacked beside how they stand.
        let agent_group =
            !compact_shell && all_tools.len() > 1 && all_tools.iter().all(is_agent_tool);
        // Groups start collapsed, the live tail included: the header names
        // what the group is doing, and opening it is the user's call.
        let effective_auto_open = false;
        #[cfg(feature = "browser-fixture")]
        let effective_auto_open = effective_auto_open || self.fixture_open_groups;
        // A subagent group stays open while any of its agents still works.
        let live_agents = all_tools.iter().enumerate().any(|(ix, t)| {
            is_agent_tool(t)
                && child_metas[ix]
                    .as_ref()
                    .map_or_else(|| agent_status(t), |meta| meta.status)
                    == SubagentStatus::Running
        });
        let open = !collapses
            || fold
                .open
                .or(self.bulk_tool_details)
                .unwrap_or(effective_auto_open || live_agents);
        // Compact shells only change `open` through `toggle_fold`, which
        // already seeds `from` with the body's measured height — the
        // rendered-height reset below must not clobber it with the shell's
        // own (unused) body tracking.
        if collapses && !compact_shell {
            let reveal = self.tool_group_bodies.entry(row_id.clone()).or_default();
            if reveal
                .rendered_open
                .is_some_and(|previous| previous != open)
            {
                fold.from = reveal.rendered_height;
                fold.toggled_at = Some(Instant::now());
                self.folds.insert(row_id.clone(), fold);
            }
            reveal.rendered_open = Some(open);
        }
        let live_summary = if agent_group && child_metas.iter().any(Option::is_some) {
            let mut running = 0;
            let mut done = 0;
            let mut failed = 0;
            for (ix, t) in all_tools.iter().enumerate() {
                let status = child_metas[ix]
                    .as_ref()
                    .map_or_else(|| agent_status(t), |meta| meta.status);
                match status {
                    SubagentStatus::Running => running += 1,
                    SubagentStatus::Done => done += 1,
                    SubagentStatus::Failed => failed += 1,
                }
            }
            Some(ToolGroupSummary::Agents {
                running,
                total: all_tools.len(),
                done,
                failed,
            })
        } else {
            None
        };
        let summary_ref = live_summary.as_ref().unwrap_or(summary);
        // The title shimmers while it names a running call ("Running
        // command…"). Between calls it shows the summary so far, still; the
        // working row below says the agent is busy. Under the collapsed
        // compact fold any unresolved chip (a running tool, a live thought)
        // keeps it pulsing until the turn's work settles. Compute this before
        // the collapsed-body skip, which may empty `tools`.
        let active = collapses
            && (summary_ref.is_running()
                || live_agents
                || (compact_shell && all_tools.iter().any(|t| !t.resolved)));
        // A settled turn's header previews the kinds of work it folds.
        let preview_icons: Vec<&'static str> =
            if matches!(summary_ref, ToolGroupSummary::Turn { .. }) {
                let mut icons = Vec::new();
                for tool in all_tools.iter().filter(|t| t.kind == ToolItemKind::Call) {
                    let icon = tool_icon_path(&tool.call);
                    if !icons.contains(&icon) {
                        icons.push(icon);
                    }
                    if icons.len() == TURN_PREVIEW_ICONS {
                        break;
                    }
                }
                icons
            } else {
                Vec::new()
            };
        let summary = SharedString::from(summary_ref.text(&crate::localization::localizer(cx)));
        // A group of one command on the owner's computer says what ran where:
        // "Ran cargo build · Alex's MacBook Pro", led by that computer's icon.
        let computer = {
            let mut calls = all_tools
                .iter()
                .filter(|tool| tool.kind == ToolItemKind::Call);
            match (calls.next(), calls.next()) {
                (Some(only), None) => computer_command(&only.call).map(|(command, device)| {
                    let found = computer_label(only, device.as_deref(), cx);
                    let command = single_line(&command);
                    let verb = if live && !only.resolved {
                        "Running"
                    } else {
                        "Ran"
                    };
                    let text = match &found {
                        Some((name, _)) => format!("{verb} {command} · {name}"),
                        None => format!("{verb} {command}"),
                    };
                    (text, found.map_or(crate::icons::LAPTOP, |(_, icon)| icon))
                }),
                _ => None,
            }
        };
        let (summary, device_icon) = match computer {
            Some((text, icon)) => (SharedString::from(text), Some(icon)),
            None => (summary, None),
        };
        let summary = if compactions > 0 {
            let l10n = crate::localization::localizer(cx);
            let separator = msg::chat::tool_group_status_separator(&l10n);
            let compacted = msg::chat::tool_group_compacted(&l10n, compactions);
            format!("{summary}{separator}{compacted}").into()
        } else {
            summary
        };

        // A settled collapsed group has no visible body. Do not construct or
        // format thousands of hidden chips merely to clip them to zero height.
        // Keep the body during closing so the existing fold animation survives.
        let body_visible = open
            || (!cx.reduce_motion()
                && fold
                    .toggled_at
                    .is_some_and(|at| at.elapsed() < TOOL_FOLD.total()));
        let tools = if body_visible {
            all_tools
        } else {
            self.tool_images
                .release_row(row_id, Self::tool_images_of, cx);
            &[]
        };
        // Chips render their EFFECTIVE detail: the precomputed doc-resident
        // one, upgraded in place by a fetched sidecar blob (chat2-sync A3).
        // Resolved per paint (a HashMap probe per chip) so fetched content
        // needs no row rebuild — arrival is a cx.notify, like a fold toggle.
        let details: Vec<Option<Arc<ToolDetail>>> = tools
            .iter()
            .enumerate()
            .map(|(ix, tool)| {
                // Spawn chips never expand — the subagent doc is the record
                // of what the tool did, and an inline body would only repeat
                // it. The whole chip is the "open that doc" click instead.
                if is_spawn_link(tool) || child_metas[ix].is_some() {
                    return None;
                }
                // Among fetched blobs, the most recently REQUESTED one wins —
                // a tool can carry both a diff and an output ref, and the
                // user's last click decides which upgrade is showing.
                let mut best: Option<(u64, Arc<ToolDetail>)> = None;
                for blob_ref in [&tool.diff_ref, &tool.output_ref].into_iter().flatten() {
                    if let Some(BlobFetch::Ready(detail)) = self.blob_details.get(blob_ref) {
                        let order = self.blob_fetch_order.get(blob_ref).copied().unwrap_or(0);
                        if best.as_ref().is_none_or(|(o, _)| order > *o) {
                            best = Some((order, detail.clone()));
                        }
                    }
                }
                best.map(|(_, d)| d).or_else(|| tool.detail.clone())
            })
            .collect();
        // Full-invocation blocks — with them, EVERY chip expands: the click
        // always answers "what exactly was this call?", output or not.
        let invocations: Vec<Option<Arc<ToolDetail>>> = tools
            .iter()
            .enumerate()
            .map(|(ix, tool)| {
                tool.invocation
                    .clone()
                    .filter(|_| !is_spawn_link(tool) && child_metas[ix].is_none())
            })
            .collect();
        // Fetch affordance under each open detail whose full payload is still
        // sidecar-only: `(ref, label)`. Diff offered first (the richer
        // upgrade), then the output — a fetched ref hands the affordance to
        // the NEXT unfetched one instead of retiring it (both must stay
        // reachable when a tool has both).
        let affordances: Vec<Option<ChipAffordance>> = tools
            .iter()
            .map(|tool| {
                // The currently-displayed ref (same recency rule as
                // `details` above): its affordance is spent; any OTHER
                // Ready ref stays offered as a no-fetch toggle.
                let shown: Option<&SharedString> = {
                    let mut best: Option<(u64, &SharedString)> = None;
                    for blob_ref in [&tool.diff_ref, &tool.output_ref].into_iter().flatten() {
                        if matches!(self.blob_details.get(blob_ref), Some(BlobFetch::Ready(_))) {
                            let order = self.blob_fetch_order.get(blob_ref).copied().unwrap_or(0);
                            if best.is_none_or(|(o, _)| order > o) {
                                best = Some((order, blob_ref));
                            }
                        }
                    }
                    best.map(|(_, r)| r)
                };
                let candidates = [
                    (tool.diff_ref.as_ref(), "diff", None),
                    (tool.output_ref.as_ref(), "output", tool.output_bytes),
                ];
                for (blob_ref, what, bytes) in candidates {
                    let Some(blob_ref) = blob_ref else { continue };
                    let label = match self.blob_details.get(blob_ref) {
                        Some(BlobFetch::Ready(_)) => {
                            if shown == Some(blob_ref) {
                                continue;
                            }
                            format!("Show full {what}")
                        }
                        Some(BlobFetch::Loading(_)) => format!("Loading full {what}…"),
                        Some(BlobFetch::Failed) => {
                            format!("Couldn't load full {what} — tap to retry")
                        }
                        None => match bytes {
                            Some(b) => format!("Show full {what} ({})", format_kb(b)),
                            None => format!("Show full {what}"),
                        },
                    };
                    return Some(ChipAffordance {
                        blob_ref: blob_ref.clone(),
                        label: SharedString::from(label),
                    });
                }
                None
            })
            .collect();
        // Which chips have their detail block open (render-local, analytic —
        // the FINAL state; a mid-tween detail already counts as its target).
        let detail_folds: Vec<FoldState> = details
            .iter()
            .zip(&invocations)
            .enumerate()
            .map(|(ix, (detail, invocation))| {
                if detail.is_none() && invocation.is_none() && !chip_has_images(&tools[ix]) {
                    return FoldState::default();
                }
                self.tool_details
                    .get(&SharedString::from(format!("{row_id}#d{ix}")))
                    .copied()
                    .unwrap_or_default()
            })
            .collect();
        let detail_opens: Vec<bool> = details
            .iter()
            .zip(&invocations)
            .zip(&detail_folds)
            .zip(tools.iter())
            .map(|(((detail, invocation), fold), tool)| {
                // A STREAMING thought chip defaults open (the live thinking
                // is the point); settled chips default closed. A user toggle
                // overrides either way — and compact mode overrides all of
                // it: nothing inside the fold opens itself.
                let default_open =
                    tool.kind == ToolItemKind::Thought && !tool.resolved && !self.compact_mode;
                (detail.is_some() || invocation.is_some() || chip_has_images(tool))
                    && fold.open.or(self.bulk_tool_details).unwrap_or(default_open)
            })
            .collect();
        // Image previews exist only while their chip's body is mounted (open,
        // or tweening shut). Every other chip releases its pixels.
        let chip_images = self.hold_tool_images(row_id, tools, &detail_opens, &detail_folds, cx);
        let detail_highlights: Vec<Option<Arc<crate::changes::DiffHighlights>>> = details
            .iter()
            .enumerate()
            .map(|(ix, detail)| {
                detail
                    .as_deref()
                    .filter(|_| detail_opens[ix])
                    .and_then(|detail| self.tool_diff_highlight_for(row_id, ix, detail, cx))
            })
            .collect();
        let base_row_height = if collapses {
            TOOL_TREE_ROW_HEIGHT
        } else {
            CHIP_HEIGHT
        };
        let mut motion_active = false;
        let row_heights: Vec<f32> = details
            .iter()
            .zip(&invocations)
            .zip(&affordances)
            .zip(&detail_opens)
            .zip(&detail_folds)
            .zip(tools.iter())
            .map(
                |(((((detail, invocation), affordance), open), fold), tool)| {
                    let target = if *open {
                        base_row_height
                            + invocation
                                .as_deref()
                                .map_or(0.0, |detail| detail_height(detail, diff_mode))
                            + if chip_has_images(tool) {
                                TOOL_IMAGE_STRIP_HEIGHT
                            } else {
                                0.0
                            }
                            + detail
                                .as_deref()
                                .map_or(0.0, |detail| detail_height(detail, diff_mode))
                            + if affordance.is_some() {
                                BLOB_AFFORDANCE_HEIGHT
                            } else {
                                0.0
                            }
                            + if detail_carded(tool) {
                                DETAIL_CARD_GAP
                            } else {
                                0.0
                            }
                    } else {
                        base_row_height
                    };
                    if !cx.reduce_motion() {
                        if let Some(at) = fold.toggled_at {
                            let t = TOOL_FOLD
                                .curve
                                .eval(at.elapsed().as_secs_f32() / TOOL_FOLD.total().as_secs_f32());
                            if t < 1.0 {
                                motion_active = true;
                            }
                            return motion::lerp(
                                fold.from + base_row_height - CHIP_CARD_HEIGHT,
                                target,
                                t,
                            );
                        }
                    }
                    target
                },
            )
            .collect();
        let reduce_motion = cx.reduce_motion();
        let now = Instant::now();
        let reveal_progress: Vec<f32> = (0..tools.len())
            .map(|ix| {
                let start = self
                    .row_model
                    .arrival(row_id)
                    .and_then(|arrival| arrival.starts.get(ix))
                    .copied()
                    .flatten();
                tool_row_reveal_progress(start, now, reduce_motion)
            })
            .collect();
        let connector_progress: Vec<f32> = (0..tools.len())
            .map(|ix| {
                let start = self
                    .row_model
                    .arrival(row_id)
                    .and_then(|arrival| arrival.starts.get(ix))
                    .copied()
                    .flatten();
                tool_connector_reveal_progress(start, now, reduce_motion)
            })
            .collect();
        let header_reveal = tool_row_reveal_progress(
            self.row_model
                .arrival(row_id)
                .and_then(|reveal| reveal.header_started_at),
            now,
            reduce_motion,
        );
        if header_reveal < 1.0
            || reveal_progress.iter().any(|progress| *progress < 1.0)
            || connector_progress.iter().any(|progress| *progress < 1.0)
        {
            motion_active = true;
        }
        let revealed_height = CHIPS_TOP_PAD
            + row_heights
                .iter()
                .zip(&reveal_progress)
                .map(|(height, progress)| height * progress)
                .sum::<f32>();
        let viewport_height = revealed_height;
        let target = if open { viewport_height } else { 0.0 };
        let shimmer_started = if active && !reduce_motion {
            self.row_model
                .arrival(row_id)
                .and_then(|reveal| reveal.shimmer_started_at)
        } else {
            None
        };

        // The summary rolls as the group grows ("Ran 2 commands" → "Ran 3
        // commands"), like the working indicator's word.
        let rolled_summary = crate::roll_text::rolling(
            format!("tool-group-title-{row_id}"),
            summary.clone(),
            reduce_motion,
        );
        // Native subagents run inside the chat's own provider: its mark
        // names them better than a generic agent glyph.
        let agent_brand = self
            .chat_id
            .as_deref()
            .and_then(|id| self.state.read(cx).chats.iter().find(|chat| chat.id == id))
            .and_then(|chat| chat.config.as_ref())
            .map(|config| {
                crate::pickers::agent_brand_icon(
                    crate::pickers::chat_provider(config),
                    config.model.as_deref(),
                )
            });
        let toggle_id = row_id.clone();
        // A quiet summary sits above the activity rail. No disclosure arrow:
        // the whole row is the toggle, and it brightens on hover.
        let header = div()
            .id(SharedString::from(format!("{row_id}-hdr")))
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .pr(px(4.0))
            .h(px(TOOL_GROUP_HEADER_HEIGHT))
            .cursor_pointer()
            .text_size(px(TOOL_LABEL_SIZE))
            .line_height(px(TOOL_LABEL_LINE_HEIGHT))
            // Quiet even when children failed: agents routinely have failed
            // probes mid-work, and a red HEADER read as "this whole step
            // broke" (user report). Failures still show on the individual
            // chips (destructive tint, zuse tool-chip.tsx) and in the
            // summary's "· N failed" count.
            .text_color(theme.text_muted)
            .hover(|s| s.text_color(theme.text))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_fold(toggle_id.clone(), viewport_height, effective_auto_open, cx);
                cx.notify();
            }))
            .children(activity)
            .when(face.is_some(), |header| {
                header.child(
                    crate::icons::icon(if open {
                        crate::icons::ALT_ARROW_DOWN
                    } else {
                        crate::icons::ALT_ARROW_RIGHT
                    })
                    .size(px(12.))
                    .flex_none()
                    .text_color(theme.text_muted),
                )
            })
            .when(agent_group, |header| {
                let avatar_brands: Vec<Option<(&'static str, Option<gpui::Hsla>)>> = all_tools
                    .iter()
                    .enumerate()
                    .map(|(ix, _)| {
                        child_metas[ix]
                            .as_ref()
                            .and_then(|meta| meta.brand)
                            .or(agent_brand)
                    })
                    .collect();
                header.child(agent_avatar_stack(&avatar_brands, theme))
            })
            .when_some(device_icon, |header, icon| {
                header.child(
                    crate::icons::icon(icon)
                        .size(px(13.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .h(px(TOOL_LABEL_LINE_HEIGHT))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(rolled_summary.unwrap_or_else(|| {
                        tool_group_title(
                            format!("shimmer-tg-{row_id}"),
                            summary.clone(),
                            shimmer_started,
                            theme,
                        )
                    })),
            )
            .children(preview_icons.into_iter().map(|path| {
                crate::icons::icon(path)
                    .size(px(13.0))
                    .flex_none()
                    .text_color(theme.text_muted.opacity(0.7))
            }));

        if compact_shell {
            let view = cx.entity_id();
            // The sibling body rows tween under TOOL_FOLD — keep frames
            // pumping until it lands.
            if !reduce_motion
                && fold
                    .toggled_at
                    .is_some_and(|at| at.elapsed() < TOOL_FOLD.total())
            {
                motion_active = true;
            }
            return div()
                .relative()
                .flex()
                .flex_col()
                .font_family(theme.font_sans_fixed.clone())
                .child(header)
                .when(motion_active, |group| {
                    group.child(
                        canvas(
                            |_, _, _| (),
                            move |_, _, window, _| {
                                window.on_next_frame(move |_, cx| cx.notify(view));
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                })
                .into_any_element();
        }

        let chips = div()
            .pt(px(CHIPS_TOP_PAD))
            .flex()
            .flex_col()
            .gap(px(CHIP_GAP))
            .children(tools.iter().enumerate().map(|(ix, tool)| {
                let reveal = reveal_progress[ix];
                let connector_reveal = connector_progress[ix];
                let content_reveal = tool_connector_parts(connector_reveal, ix > 0).1;
                let continuation_reveal =
                    tool_connector_continuation(connector_progress.get(ix + 1).copied());
                let row_height = row_heights[ix];
                // Zuse MCP child-chat spawn chips render like native subagents
                // and open the child chat in the right pane.
                if let Some(meta) = &child_metas[ix] {
                    let on_open: Option<
                        Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static>,
                    > = meta.chat_id.clone().map(|child_id| {
                        let listener = cx.listener(move |_, _, _, cx| {
                            cx.emit(TranscriptEvent::OpenChildChat {
                                chat_id: child_id.clone(),
                            });
                        });
                        Box::new(listener)
                            as Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static>
                    });
                    return child_chat_subagent_chip(
                        meta,
                        &tool.part_id,
                        SharedString::from(format!("{row_id}#c{ix}")),
                        on_open,
                        collapses.then_some(TreePlace {
                            has_predecessor: ix > 0,
                            continues: ix + 1 < tools.len(),
                            reveal: connector_reveal,
                            continuation_reveal,
                        }),
                        theme,
                        cx.entity_id(),
                        cx,
                    );
                }
                // Spawn chips are LINKS, not accordions: the click opens the
                // subagent's transcript as a right-pane tab (the shell hosts
                // the surface — the chip only announces which doc it indexes).
                if let Some(doc_id) = tool.subagent_ref.clone().filter(|_| is_spawn_link(tool)) {
                    let chat_id = self.chat_id.clone().unwrap_or_default();
                    let title = subagent_tab_title(&tool.call);
                    let frozen = matches!(
                        tool.subagent_status,
                        Some(SubagentStatus::Done) | Some(SubagentStatus::Failed)
                    );
                    return subagent_chip(
                        tool,
                        SharedString::from(format!("{row_id}#s{ix}")),
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(TranscriptEvent::OpenSubagent {
                                chat_id: chat_id.clone(),
                                doc_id: doc_id.to_string(),
                                title: title.to_string(),
                                frozen,
                            });
                        }),
                        collapses.then_some(TreePlace {
                            has_predecessor: ix > 0,
                            continues: ix + 1 < tools.len(),
                            reveal: connector_reveal,
                            continuation_reveal,
                        }),
                        agent_brand,
                        theme,
                        cx.entity_id(),
                        cx,
                    );
                }
                let detail = details[ix].clone();
                let invocation = invocations[ix].clone();
                if detail.is_none() && invocation.is_none() && !chip_has_images(tool) {
                    return reveal_tool_row(
                        tool_chip(
                            tool,
                            collapses,
                            live,
                            ix > 0,
                            ix + 1 < tools.len(),
                            content_reveal,
                            connector_reveal,
                            continuation_reveal,
                            file_opener.as_ref(),
                            theme,
                            cx.entity_id(),
                            cx,
                        ),
                        row_height,
                        reveal,
                    );
                }
                let affordance = affordances[ix].clone();
                let open = detail_opens[ix];
                let dfold = detail_folds[ix];
                let key = SharedString::from(format!("{row_id}#d{ix}"));
                // Ordinary tools expand into muted text along the same column.
                // Subagent fallbacks retain their card; explicit heights keep
                // the row and group fold animations in sync.
                let animating = dfold.epoch > 0
                    && dfold
                        .toggled_at
                        .is_some_and(|at| at.elapsed() < FOLD_TWEEN_WINDOW);
                let toggle_key = key.clone();
                let flat_thought = !collapses && tool.kind == ToolItemKind::Thought;
                let mut card = div()
                    .my(px((base_row_height - CHIP_CARD_HEIGHT) / 2.0))
                    .when(collapses, |el| el.ml(px(ACTIVITY_TEXT_GAP)))
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .when(!collapses, |card| card.rounded(px(4.0)))
                    .child(
                        div()
                            .id(key.clone())
                            .h(px(CHIP_CARD_HEIGHT))
                            .flex_none()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let entry =
                                    this.tool_details.entry(toggle_key.clone()).or_default();
                                let currently_open = entry.open.unwrap_or(open);
                                entry.from = row_height - base_row_height + CHIP_CARD_HEIGHT;
                                entry.open = Some(!currently_open);
                                entry.epoch += 1;
                                entry.toggled_at = Some(Instant::now());
                                cx.notify();
                            }))
                            // A lone thought has no task tree to carry its
                            // icon, so the header leads with it.
                            .when(flat_thought, |header| {
                                header.gap(px(ACTIVITY_TEXT_GAP)).child(
                                    crate::icons::icon(crate::icons::BRAIN)
                                        .flex_none()
                                        .size(px(ACTIVITY_ICON_SIZE))
                                        .text_color(theme.text_muted),
                                )
                            })
                            .child(chip_header(
                                tool,
                                open,
                                live,
                                file_opener.as_ref(),
                                theme,
                                cx.entity_id(),
                                cx,
                            )),
                    );
                // The body stays mounted while the close tween shrinks over it.
                // Invocation first (what was asked), then output/diff (what
                // came back), separated by a small gap.
                if open || animating {
                    let carded = detail_carded(tool);
                    let mut panel = div()
                        .flex_none()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .when(flat_thought, |panel| {
                            panel.ml(px(ACTIVITY_ICON_SIZE + ACTIVITY_TEXT_GAP))
                        })
                        .when(carded, |panel| {
                            panel
                                .mb(px(DETAIL_CARD_GAP))
                                .px(px(DETAIL_CARD_INSET))
                                .rounded(px(8.0))
                                .bg(theme.ink(0.035))
                        });
                    if let Some(invocation) = invocation.as_deref() {
                        panel = panel
                            .child(
                                div()
                                    .h(px(DETAIL_SEPARATOR))
                                    .flex_none()
                                    .when(!collapses && is_agent_tool(tool), |line| {
                                        line.bg(crate::theme::hairline(0.06))
                                    }),
                            )
                            .child(detail_body(
                                invocation,
                                None,
                                &format!("{key}-call"),
                                theme,
                                diff_mode,
                                cx,
                            ));
                    }
                    if let Some(images) = chip_images[ix].clone() {
                        panel = panel.child(
                            self.render_tool_image_strip(&key, images, collapses, theme, cx),
                        );
                    }
                    if let Some(detail) = detail.as_deref() {
                        // In the card, a hairline parts the command from
                        // what came back.
                        let parted = carded && invocation.is_some();
                        panel =
                            panel
                                .child(
                                    div().h(px(DETAIL_SEPARATOR)).flex_none().when(
                                        parted || (!collapses && is_agent_tool(tool)),
                                        |line| line.bg(crate::theme::hairline(0.06)),
                                    ),
                                )
                                .child(detail_body(
                                    detail,
                                    detail_highlights[ix].clone(),
                                    &format!("{key}-out"),
                                    theme,
                                    diff_mode,
                                    cx,
                                ));
                    }
                    if let Some(ChipAffordance { blob_ref, label }) = affordance {
                        let loading = matches!(
                            self.blob_details.get(&blob_ref),
                            Some(BlobFetch::Loading(_))
                        );
                        let mut row = div()
                            .id(SharedString::from(format!("{key}-blob")))
                            .h(px(BLOB_AFFORDANCE_HEIGHT))
                            .flex_none()
                            .flex()
                            .items_center()
                            .text_size(px(TOOL_TEXT_SIZE))
                            .text_color(theme.text_faint)
                            .child(label);
                        if !loading {
                            row = row
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme.text_muted))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.spawn_blob_fetch(blob_ref.clone(), cx);
                                    cx.notify();
                                }));
                        }
                        panel = panel.child(row);
                    }
                    card = card.child(panel);
                }
                let card = card.h(px(row_height - base_row_height + CHIP_CARD_HEIGHT));
                let card = div().min_w_0().flex_1().child(card);
                let row = div()
                    .w_full()
                    .flex_none()
                    .flex()
                    .flex_row()
                    // Stretch the line alongside the expanded text.
                    .when(collapses, |row| {
                        row.child(activity_rail(
                            tool,
                            ix > 0,
                            ix + 1 < tools.len(),
                            connector_reveal,
                            continuation_reveal,
                            base_row_height,
                            theme,
                            cx,
                        ))
                    })
                    .child(card.when(collapses && content_reveal < 1.0, |card| {
                        card.relative()
                            .top(px(4.0 * (1.0 - content_reveal)))
                            .opacity(content_reveal)
                    }))
                    .into_any_element();
                reveal_tool_row(row, row_height, reveal)
            }));

        let chips = chips.into_any_element();

        // Evaluate the group on the same clock as its disclosure. This also
        // gives completion a gentle close after the last arrival finishes,
        // without restarting an element animation when the list remounts it.
        let body_height = if !reduce_motion {
            fold.toggled_at
                .map(|at| {
                    let t = TOOL_FOLD.curve.eval(
                        now.saturating_duration_since(at).as_secs_f32()
                            / TOOL_FOLD.total().as_secs_f32(),
                    );
                    if t < 1.0 {
                        motion_active = true;
                    }
                    motion::lerp(fold.from, target, t)
                })
                .unwrap_or(target)
        } else {
            target
        };
        if let Some(reveal) = self.tool_group_bodies.get_mut(row_id) {
            reveal.rendered_height = body_height;
        }
        let body: AnyElement = if !collapses {
            chips.into_any_element()
        } else {
            div()
                .overflow_hidden()
                .h(px(body_height))
                .child(chips)
                .into_any_element()
        };

        let view = cx.entity_id();
        div()
            .relative()
            .flex()
            .flex_col()
            // Tool summaries and cards are code-adjacent chrome. Detail bodies
            // retain their explicit mono/diff typography below this boundary.
            .font_family(theme.font_sans_fixed.clone())
            .when(collapses, |el| {
                el.child(reveal_tool_row(
                    header.into_any_element(),
                    TOOL_GROUP_HEADER_HEIGHT,
                    header_reveal,
                ))
            })
            .child(body)
            .when(motion_active, |group| {
                group.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            window.on_next_frame(move |_, cx| cx.notify(view));
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .into_any_element()
    }
}

/// A sent message's text with its file-mention chips. The same recipe as the
/// markdown renderer's inline code (`flat_text_element`): chip ranges shape in
/// the mono font at the spectrum's `code_text`, [`SensitiveText`] supplies wrapped glyph
/// geometry through its layout handle, and a canvas paints the rounded
/// `code_wash` *beneath* the glyphs — so chips wrap, clip, and scroll exactly
/// like the text they decorate.
///
/// Per-frame cost while an assistant message streams below: shaping hits
/// gpui's line-layout cache (identical text + runs ⇒ reuse) and the underlay
/// repaints O(chips) quads — no layout work, no re-projection (spans were
/// computed once in [`rows_for_entry`]).
/// The user bubble's text: runs split at mention-chip boundaries (one plain
/// run when there are none), with the same selection machinery as rendered
/// markdown — the element registers into the frame's document-ordered
/// registry, so drags select, span into adjacent rows, and Cmd+C copies.
/// Keep routing instructions in the stored prompt for agents, but show a
/// concise attribution in the human transcript (including existing messages).
fn agent_message_display(text: &str) -> String {
    let Some(rest) = text.strip_prefix("[Message from Zuse chat ") else {
        return text.to_owned();
    };
    let Some((header, body)) = rest.split_once("]\n\n") else {
        return text.to_owned();
    };
    let Some((label, id)) =
        header.rsplit_once(". Reply to it with the Zuse `send_message` tool, chat ")
    else {
        return text.to_owned();
    };
    let Some(id) = id.strip_suffix('.') else {
        return text.to_owned();
    };
    let suffix = format!(" ({id})");
    let name = label.strip_suffix(&suffix).unwrap_or(label);
    format!("Message from {name}\n\n{body}")
}

/// The bubble text's runs: body text in the sans font, chips as labels in it
/// with their padding pinned to [`crate::composer::CHIP_PAD_FAMILY`], and an
/// agent attribution's name in bold.
fn user_bubble_runs(
    text: &str,
    mentions: &[crate::composer::SentMentionSpan],
    theme: &Theme,
) -> Vec<TextRun> {
    // Split runs at chip boundaries (spans are in order). Size and line
    // height flow from the bubble's div like every text child.
    let body_run = |len: usize| TextRun {
        len,
        font: gpui::font(theme.font_sans.clone()),
        color: theme.text,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::with_capacity(mentions.len() * 2 + 1);
    let mut at = 0;
    for span in mentions.iter() {
        if at < span.range.start {
            runs.push(body_run(span.range.start - at));
        }
        // Chips are labels in the body font, like the composer's, with their
        // padding pinned to the face its insets are tuned for.
        let [lead, trail] = crate::composer::chip_pad_ranges(&span.range, span.kind);
        for (len, pad) in [
            (lead.len(), true),
            (trail.start - lead.end, false),
            (trail.len(), true),
        ] {
            if len > 0 {
                let mut run = body_run(len);
                if pad {
                    run.font.family = crate::composer::CHIP_PAD_FAMILY.into();
                } else if let Some((color, weight)) =
                    crate::composer::chip_label_style(span.kind, theme)
                {
                    // Links read info blue, skills lime.
                    run.color = color;
                    run.font.weight = weight;
                }
                runs.push(run);
            }
        }
        at = span.range.end;
    }
    if at < text.len() {
        runs.push(body_run(text.len() - at));
    }
    // Attribution names are bold sans text, never Markdown/italic. Split
    // existing runs so file-mention styling and selection offsets stay intact.
    if let Some(rest) = text.strip_prefix("Message from ")
        && let Some((name, _)) = rest.split_once("\n\n")
    {
        let bold = "Message from ".len().."Message from ".len() + name.len();
        let mut offset = 0;
        runs = runs
            .into_iter()
            .flat_map(|run| {
                let end = offset + run.len;
                let mut pieces = Vec::new();
                while offset < end {
                    let in_name = bold.contains(&offset);
                    let next = if offset < bold.start {
                        end.min(bold.start)
                    } else if in_name {
                        end.min(bold.end)
                    } else {
                        end
                    };
                    let mut piece = run.clone();
                    piece.len = next - offset;
                    if in_name {
                        piece.font.weight = gpui::FontWeight::MEDIUM;
                    }
                    pieces.push(piece);
                    offset = next;
                }
                pieces
            })
            .collect();
    }
    runs
}

fn user_bubble_text(
    row_id: &SharedString,
    text: SharedString,
    mentions: Arc<Vec<crate::composer::SentMentionSpan>>,
    theme: &Theme,
    measured_h: Rc<Cell<f32>>,
    entity_id: gpui::EntityId,
    overlays: Vec<ChipOverlay>,
    open_image: Rc<dyn Fn(&SharedString, &mut Window, &mut gpui::App)>,
) -> AnyElement {
    let runs = user_bubble_runs(&text, &mentions, theme);
    let styled = SensitiveText::new(text.clone()).with_runs(runs);
    let layout = styled.layout().clone();
    let chip_layout = layout.clone();
    // A chip showing a status paints it over its icon well instead.
    let chip_icons: Vec<Option<crate::composer::ChipIcon>> = mentions
        .iter()
        .map(|span| {
            (!overlays
                .iter()
                .any(|overlay| overlay.status.is_some() && overlay.range == span.range))
            .then(|| crate::composer::chip_icon(span.kind, &span.path, theme.appearance))
        })
        .collect();
    let sel_key: std::sync::Arc<str> = format!("{row_id}:u").into();
    let active_match = render::active_match_overlay(&styled);
    let sel_theme = theme.clone();
    let underlay = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hitbox, window, cx| {
            for (span, icon) in mentions.iter().zip(&chip_icons) {
                // Centered on the label like the composer's chips.
                let label = crate::composer::chip_pad_ranges(&span.range, span.kind)[0].end;
                for (row, rect) in render::range_rects(&layout, &span.range, 0.0, 2.0)
                    .into_iter()
                    .enumerate()
                {
                    let row_top = rect.origin.y - px(2.0);
                    let offset = crate::composer::text_chip_label_offset(
                        &layout,
                        label,
                        row_top,
                        px(2.0),
                        window,
                    );
                    let rect = Bounds::new(rect.origin + point(px(0.0), offset), rect.size);
                    let icon = icon.as_ref().filter(|_| row == 0);
                    crate::composer::paint_chip(window, rect, span.kind, icon, &sel_theme, cx);
                }
            }
            render::paint_text_selection(window, hitbox, &sel_key, &text, &layout, &sel_theme);
            // Passive geometry cache only: no entity update and no notify.
            // `bounds().height` can be the collapsed clip height, so derive
            // the full text height from the wrapped line layouts instead. The
            // click handler reads this exact value as the RESIZE endpoint,
            // while idle layout never feeds back into the transcript.
            let line_count: usize = layout
                .line_layouts()
                .iter()
                .map(|line| line.wrap_boundaries.len() + 1)
                .sum();
            let next_h = (line_count.max(1) as f32) * f32::from(layout.line_height());
            if (measured_h.get() - next_h).abs() > 0.5 {
                measured_h.set(next_h);
                // The first layout is the source of truth for soft wrapping.
                // Invalidate the transcript once so the expander and clip are
                // present even when glyph widths make a short-looking string
                // exceed five visual lines.
                cx.notify(entity_id);
            }
        },
    )
    .absolute()
    .size_full();
    // Same wrapper as the assistant markdown: user-bubble text is
    // selectable (paint_text_selection above), so it gets the I-beam too.
    let text = render::selectable_text_wrap()
        .child(underlay)
        .child(styled)
        .children(active_match)
        .into_any_element();
    if overlays.is_empty() {
        return text;
    }
    ChipOverlays {
        id: format!("{row_id}-chip-overlays").into(),
        child: text,
        layout: chip_layout,
        overlays,
        open: open_image,
        well: crate::file_icons::well_bg(theme),
    }
    .into_any_element()
}

/// The upload status painted in a sent chip's icon well.
const CHIP_STATUS_SIZE: f32 = 14.0;

/// One sent chip's extras, laid over its pill: a status in place of its icon
/// and, for a loaded image, a click target opening it full size.
struct ChipOverlay {
    range: Range<usize>,
    open: Option<SharedString>,
    status: Option<AnyElement>,
    /// `open` is a web URL, not an attachment.
    link: bool,
}

/// Wraps a sent bubble's text with its chips' overlays. They follow the
/// shaped text, so a chip that wraps gets a click target per row; its status
/// sits on the first row, where the icon would be.
struct ChipOverlays {
    id: SharedString,
    child: AnyElement,
    layout: gpui::TextLayout,
    overlays: Vec<ChipOverlay>,
    open: Rc<dyn Fn(&SharedString, &mut Window, &mut gpui::App)>,
    well: gpui::Hsla,
}

impl IntoElement for ChipOverlays {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for ChipOverlays {
    type RequestLayoutState = ();
    type PrepaintState = Vec<AnyElement>;

    fn id(&self) -> Option<gpui::ElementId> {
        Some(self.id.clone().into())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> (gpui::LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Vec<AnyElement> {
        self.child.prepaint(window, cx);
        let mut targets = Vec::new();
        for (index, overlay) in self.overlays.iter_mut().enumerate() {
            let rects = render::range_rects(&self.layout, &overlay.range, 0.0, 2.0);
            if let (Some(status), Some(first)) = (overlay.status.take(), rects.first()) {
                // Matches `paint_chip`'s icon well.
                let side = first.size.height - px(2.0);
                let mut well = div()
                    .size(side)
                    .rounded(px(4.0))
                    .bg(self.well)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(status)
                    .into_any_element();
                well.prepaint_as_root(
                    first.origin + point(px(1.0), px(1.0)),
                    size(side, side).map(gpui::AvailableSpace::Definite),
                    window,
                    cx,
                );
                targets.push(well);
            }
            let Some(path) = overlay.open.clone() else {
                continue;
            };
            let link = overlay.link;
            for (part, rect) in rects.into_iter().enumerate() {
                let open = self.open.clone();
                let path = path.clone();
                let mut target = div()
                    .id(SharedString::from(format!("{}-{index}-{part}", self.id)))
                    .w(rect.size.width)
                    .h(rect.size.height)
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(if link {
                        format!("Open {path}")
                    } else {
                        format!(
                            "Preview {}",
                            crate::attachments::attachment_display_name(
                                path.rsplit(['/', '\\']).next().unwrap_or(&path),
                            )
                        )
                    })
                    .when(link, |target| target.tip(path.to_string()))
                    .on_click(move |event, window, cx| {
                        // A drag that selects text across the chip is not a click.
                        if event.click_count() == 1
                            && crate::markdown::selection::selected_text().is_none()
                        {
                            if link {
                                cx.open_url(&path);
                            } else {
                                open(&path, window, cx);
                            }
                        }
                    })
                    .into_any_element();
                target.prepaint_as_root(
                    rect.origin,
                    rect.size.map(gpui::AvailableSpace::Definite),
                    window,
                    cx,
                );
                targets.push(target);
            }
        }
        targets
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        targets: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        self.child.paint(window, cx);
        for target in targets {
            target.paint(window, cx);
        }
    }
}

/// A sent message's non-image attachment: the file's icon and name on the
/// same soft pill the transcript uses for file badges. Its bytes are never
/// read back to the transcript, so there is no thumbnail to wait for.
fn user_file_pill(id: SharedString, name: &str, theme: &Theme) -> AnyElement {
    let name = crate::attachments::attachment_display_name(name);
    crate::badges::pill(id, theme)
        .child(
            crate::file_icons::icon(
                crate::file_icons::FileIconIdentity::file(name),
                theme.appearance,
            )
            .flex_none()
            .size(px(14.0)),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(SensitiveText::new(user_chip_name(name))),
        )
        .into_any_element()
}

struct RecentPdf {
    chat_id: Option<String>,
    device_id: String,
    path: String,
    name: String,
    bytes: Arc<Vec<u8>>,
}

struct SentPdfPreview {
    name: String,
    bytes: Arc<Vec<u8>>,
    index: usize,
    pages: usize,
}

/// A transcript link that names a file on the chat's machine.
#[derive(Clone, Debug, PartialEq, Eq)]
enum LinkedFile {
    /// An image, opened in the viewer from its absolute path on the machine
    /// of `chat` — the chat whose checkout owns it (`None`: the linking
    /// chat's own machine).
    Image { path: String, chat: Option<String> },
    /// Any other file; the shell's file preview opens it.
    Other(String),
}

impl LinkedFile {
    fn path(&self) -> &str {
        match self {
            Self::Image { path, .. } | Self::Other(path) => path,
        }
    }
}

/// An inline Markdown image as the transcript shows it: the photo lead and
/// the label styled like any other file link (foreground text, muted
/// underline). The caller attaches the click.
fn inline_image_link(
    image: &crate::markdown::parser::InlineImage,
    id: SharedString,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let label = if image.alt.is_empty() {
        "Preview image".to_owned()
    } else {
        image.alt.clone()
    };
    div()
        .id(id.clone())
        .debug_selector(move || format!("inline-image-link-{id}"))
        .role(gpui::Role::Button)
        .aria_label(SharedString::from(format!("Preview {label}")))
        .tab_index(0)
        .cursor_pointer()
        .self_start()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(render::file_icon_well(
            inline_image_icon_path(&image.source),
            theme,
        ))
        .child(inline_image_label(theme).child(SensitiveText::new(label)))
}

/// The file whose type picks an inline image's icon: the image itself, or a
/// stand-in photo for a source without an image extension (a data or
/// extensionless URL), so every inline image leads with a photo.
fn inline_image_icon_path(source: &str) -> &str {
    let source = source.split(['#', '?']).next().unwrap_or_default();
    if crate::attachments::is_image_path(source) {
        source
    } else {
        "image.png"
    }
}

/// An inline image's label reads like any other file link: foreground text
/// with a muted underline, never the accent colour.
fn inline_image_label(theme: &Theme) -> gpui::Div {
    div()
        .min_w_0()
        .text_color(theme.text)
        .underline()
        .text_decoration_color(theme.text_muted)
}

/// Classify a link click: web links and copy/external actions are `None`,
/// as is any target the surface's roots cannot resolve to a file. An image
/// inside a chat's checkout opens in the viewer by its absolute path on the
/// chat's machine — a relative link joins the root that owns it — so it is
/// read from there, never from this disk. Images elsewhere (a bare project
/// root, an outside path) keep the file preview, which reads them read-only.
fn linked_file(link: &render::LinkUi, activation: &render::LinkActivation) -> Option<LinkedFile> {
    use crate::workspace_links::FileLinkResolution;
    if !matches!(
        activation.action,
        render::LinkAction::Primary | render::LinkAction::Internal
    ) || activation.target.navigation.is_ok()
    {
        return None;
    }
    let roots = link.file_roots.as_deref()?;
    match crate::workspace_links::first_root_owning(
        &activation.target.original,
        roots.iter().map(|root| root.root.as_str()),
    )? {
        FileLinkResolution::Owned { root, link } => {
            let root = &roots[root];
            let absolute = root.absolute(&link).to_string_lossy().into_owned();
            Some(
                if root.chat.is_some() && crate::attachments::is_image_path(&absolute) {
                    LinkedFile::Image {
                        path: absolute,
                        chat: root.chat.clone(),
                    }
                } else {
                    LinkedFile::Other(absolute)
                },
            )
        }
        FileLinkResolution::Outside(link) => Some(LinkedFile::Other(link.path)),
    }
}

/// One image the lightbox can step to: shown from `preview` once known,
/// otherwise read from `source` (candidate devices, path) on arrival.
#[derive(Clone)]
struct GalleryEntry {
    source: Option<(Vec<String>, String)>,
    preview: Option<crate::attachments::PreviewImage>,
}

const USER_CHIP_NAME_MAX: usize = 28;

/// A chip's file name: at most 28 characters, long names cut to their first
/// 25 plus "...".
fn user_chip_name(name: &str) -> String {
    if name.chars().count() <= USER_CHIP_NAME_MAX {
        return name.to_owned();
    }
    let mut short: String = name.chars().take(USER_CHIP_NAME_MAX - 3).collect();
    short.push_str("...");
    short
}

/// Lift file mentions out of a user message's display text: their chips ride
/// above the bubble instead, so each leaves the text (its surrounding spaces
/// collapsed) and its path joins the returned list. Other mentions keep their
/// place, re-ranged over the new text.
fn lift_file_mentions(
    text: &str,
    mut spans: Vec<crate::composer::SentMentionSpan>,
) -> (
    String,
    Vec<crate::composer::SentMentionSpan>,
    Vec<SharedString>,
) {
    let lifted = |span: &crate::composer::SentMentionSpan| {
        (span.kind == crate::composer::ChipKind::File && span.attachment.is_none())
            || span.upload.is_some()
    };
    if !spans.iter().any(lifted) {
        return (text.to_owned(), spans, Vec::new());
    }
    spans.sort_by_key(|span| span.range.start);
    let mut out = String::with_capacity(text.len());
    let mut kept = Vec::new();
    let mut files: Vec<SharedString> = Vec::new();
    let mut at = 0;
    for span in spans {
        if span.range.start < at
            || span.range.end > text.len()
            || !text.is_char_boundary(span.range.start)
            || !text.is_char_boundary(span.range.end)
        {
            continue;
        }
        out.push_str(&text[at..span.range.start]);
        at = span.range.end;
        if lifted(&span) {
            if span.attachment.is_none() && !files.contains(&span.path) {
                files.push(span.path.clone());
            }
            while out.ends_with(' ') {
                out.pop();
            }
            let rest = text[at..].trim_start_matches(' ');
            at = text.len() - rest.len();
            if !out.is_empty()
                && !out.ends_with('\n')
                && !rest.is_empty()
                && !rest.starts_with(['\n', '.', ',', ';', ':', '!', '?', ')'])
            {
                out.push(' ');
            }
        } else {
            let start = out.len();
            out.push_str(&text[span.range.clone()]);
            kept.push(crate::composer::SentMentionSpan {
                range: start..out.len(),
                ..span
            });
        }
    }
    out.push_str(&text[at..]);
    // Only plain spaces and newlines: a chip's own padding (no-break spaces)
    // stays, so a chip left at either edge keeps its range.
    let blank = [' ', '\n'];
    let lead = out.len() - out.trim_start_matches(blank).len();
    let trimmed = out.trim_matches(blank).to_owned();
    for span in &mut kept {
        span.range = span.range.start - lead..span.range.end - lead;
    }
    (trimmed, kept, files)
}

/// The transcript ErrorChip: a quiet line in the turn, not a red card — the
/// recovery (Sign in, Retry, Switch account) lives in the composer's tray, so
/// the transcript only records what happened. A glyph tinted by the failure's
/// kind (the tray's vocabulary: sign-in, usage limit, generic), the message
/// in the muted transcript tone, and a Copy button revealed on hover. The
/// message WRAPS instead of truncating: startup-crash errors carry the
/// agent's exit status and stderr, and a one-line ellipsis was exactly what
/// made opcodehq/zuse#95 undiagnosable from the screenshot.
fn error_chip(message: SharedString, theme: &Theme) -> AnyElement {
    use crate::composer::tray::{ProviderErrorKind, classify_provider_error};
    let (glyph, tint) = match classify_provider_error(&message) {
        ProviderErrorKind::SignIn => (crate::icons::LOGOUT_2, theme.danger),
        ProviderErrorKind::UsageLimit => (crate::icons::DASHBOARD_SPEED, theme.warning),
        ProviderErrorKind::Reconnecting => (crate::icons::REFRESH, theme.text_muted),
        ProviderErrorKind::MissingWorkingDirectory => (crate::icons::ALERT_CIRCLE, theme.danger),
        ProviderErrorKind::Generic => (crate::icons::ALERT_CIRCLE, theme.danger),
    };
    let copy = message.clone();
    let message = if crate::composer::tray::interrupted_intern_action(&message) {
        SharedString::from(
            "Intern paused while handling your last request. Choose Continue to resume.",
        )
    } else {
        message
    };
    div()
        .py(px(4.0))
        .w_full()
        .min_w_0()
        .group("transcript-error")
        .flex()
        .items_start()
        .gap(px(8.0))
        .text_size(crate::typography::text_md())
        .line_height(px(20.0))
        .child(
            div().flex_none().h(px(20.0)).flex().items_center().child(
                crate::icons::icon(glyph)
                    .size(px(14.0))
                    .text_color(tint.opacity(0.85)),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(theme.text_muted)
                .child(SensitiveText::new(message)),
        )
        .child(
            div()
                .id("transcript-error-copy")
                .flex_none()
                .size(px(20.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .opacity(0.0)
                .group_hover("transcript-error", |s| s.opacity(1.0))
                .hover(|s| s.bg(theme.hairline(0.08)))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.to_string()));
                })
                .tip("Copy message")
                .child(
                    crate::icons::icon(crate::icons::COPY)
                        .size(px(12.0))
                        .text_color(theme.text_muted),
                ),
        )
        .into_any_element()
}

/// A quiet fork seam. The source gets its own constrained line so long
/// titles cannot widen a narrow side-chat pane. No message metadata lane.
/// A context compaction as a quiet labeled rule: "Compacting context…"
/// shimmers while it runs, then settles to "Context compacted" with the
/// before → after size when the harness reports it.
fn compaction_divider(
    row_id: &str,
    state: Compaction,
    shimmer_started: Option<Instant>,
    theme: &Theme,
    cx: &gpui::App,
) -> AnyElement {
    use zuse_i18n::messages::chat as msg;
    let l10n = crate::localization::localizer(cx);
    let label = match state {
        Compaction::Running => msg::compaction_running(&l10n),
        Compaction::Done { .. } => msg::compaction_done(&l10n),
        Compaction::Failed => msg::compaction_failed(&l10n),
    };
    let tokens = match state {
        Compaction::Done {
            tokens: Some((before, after)),
        } => Some(msg::compaction_tokens(
            &l10n,
            // Generated message functions take their variables by name order.
            crate::context_usage::format_tokens(after).as_str(),
            crate::context_usage::format_tokens(before).as_str(),
        )),
        _ => None,
    };
    labeled_rule(
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(shimmer_title(
                format!("shimmer-compaction-{row_id}"),
                label.into(),
                shimmer_started,
                theme.text_muted,
                theme.text_strong,
            ))
            .children(tokens.map(|tokens| div().text_color(theme.text_faint).child(tokens)))
            .into_any_element(),
        theme,
    )
}

/// The label of a handoff seam.
pub(crate) fn moved_label(destination: &str, back: bool) -> String {
    let destination = single_line(destination);
    let destination = if destination.trim().is_empty() {
        if back { "this device" } else { "Cloud" }.to_owned()
    } else {
        destination
    };
    if back {
        format!("Moved back to {destination}")
    } else {
        format!("Moved to {destination}")
    }
}

/// A quiet centered label on a rule across the transcript: compactions and
/// handoff seams.
pub(crate) fn labeled_rule(label: AnyElement, theme: &Theme) -> AnyElement {
    let rule = || div().flex_1().min_w_0().h(px(1.0)).bg(theme.separator());
    div()
        .py(px(10.0))
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(rule())
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .font_family(theme.font_sans_fixed.clone())
                .text_size(px(TOOL_LABEL_SIZE))
                .line_height(px(TOOL_LABEL_LINE_HEIGHT))
                .text_color(theme.text_muted)
                .child(label),
        )
        .child(rule())
        .into_any_element()
}

/// "Created automation · ⏱ Name · Off": one muted line, the name in the
/// text colour. Off is the state it was saved in; the Intern's page holds
/// the switch.
/// A thread's report to its Intern as its chat shows it
/// ([`thread_report_marker`]).
#[derive(Debug, Clone, PartialEq)]
struct ThreadReport {
    /// The thread's name as the Intern's lists give it, or the Intern's
    /// own for a batch of updates.
    name: String,
    outcome: zuse_protocol::presentation::intern_message::ReportOutcome,
    updates: usize,
    /// The thread to open, when the report names one its Intern knows.
    thread: Option<String>,
}

/// Read a report the way its notice line shows it: the thread that sent it
/// (a cloud thread's report names its thread; a local wake for one thread
/// does too) and what happened. The name is the one the Intern's Threads
/// list uses, never the first line of the thread's prompt.
fn thread_report(
    state: &crate::state::AppState,
    sender: &zuse_protocol::presentation::intern_message::InternSender,
    body: &str,
) -> ThreadReport {
    let (outcome, updates) = zuse_protocol::presentation::intern_message::report_outcome(body);
    let owner = (updates == 1)
        .then(|| {
            state.interns.iter().find(|z| {
                z.workers
                    .iter()
                    .any(|worker| worker.chat_id == sender.chat_id)
            })
        })
        .flatten();
    let (name, thread) = match owner {
        Some(intern) => {
            let title = state
                .chats
                .iter()
                .find(|chat| chat.id == sender.chat_id)
                .and_then(|chat| chat.title.as_deref());
            (
                zuse_viewport::intern_issues::desktop_thread_label(intern, &sender.chat_id, title),
                Some(sender.chat_id.clone()),
            )
        }
        None => {
            let name = sender
                .name
                .strip_suffix(" · Activity")
                .unwrap_or(&sender.name);
            let name = single_line(
                zuse_protocol::presentation::intern_threads::without_delegation_header(name),
            );
            let name: String = name.chars().take(60).collect();
            (
                if name.trim().is_empty() {
                    "A thread".to_owned()
                } else {
                    name
                },
                None,
            )
        }
    };
    ThreadReport {
        name,
        outcome,
        updates,
        thread,
    }
}

/// One quiet line for a thread's report: its name, what happened, and Open
/// when the thread can be opened beside the chat.
fn thread_report_marker(
    row_id: &SharedString,
    report: &ThreadReport,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let muted = theme.text_muted;
    let what = if report.updates > 1 {
        format!("{} updates", report.updates)
    } else {
        report.outcome.label().to_owned()
    };
    let mut line = div()
        .id(SharedString::from(format!("{row_id}-thread-report")))
        .debug_selector(|| "intern-thread-report".into())
        .aria_label(SharedString::from(format!("{} {what}", report.name)))
        .max_w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(crate::typography::text_sm())
        .text_color(muted)
        .child(
            crate::icons::icon(crate::icons::AGENT)
                .size(px(13.0))
                .flex_none()
                .text_color(muted),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(theme.text)
                .child(SensitiveText::new(report.name.clone())),
        )
        .child(div().flex_none().child(what));
    if report.thread.is_some() {
        line = line
            .role(gpui::Role::Link)
            .cursor_pointer()
            .hover(|style| style.text_color(theme.text))
            .tip("Open beside the chat")
            .child(div().flex_none().text_color(muted.opacity(0.6)).child("·"))
            .child(div().flex_none().child("Open"));
    }
    line
}

fn automation_saved_marker(
    row_id: &SharedString,
    name: &SharedString,
    enabled: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let muted = theme.text_muted;
    let dot = || div().flex_none().text_color(muted.opacity(0.6)).child("·");
    let mut line = div()
        .id(SharedString::from(format!("{row_id}-marker")))
        .debug_selector(|| "intern-automation-marker".into())
        .role(gpui::Role::Link)
        .aria_label(SharedString::from(format!("Created automation {name}")))
        .max_w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(crate::typography::text_sm())
        .text_color(muted)
        .cursor_pointer()
        .hover(|style| style.text_color(theme.text))
        .tip(if enabled {
            "Open on the Intern's page"
        } else {
            "Off until you turn it on, on the Intern's page"
        })
        .child(div().flex_none().child("Created automation"))
        .child(dot())
        .child(
            crate::icons::icon(crate::icons::CLOCK_CIRCLE)
                .size(px(13.0))
                .flex_none()
                .text_color(muted),
        )
        .child(
            div()
                .debug_selector(|| "intern-automation-marker-name".into())
                .min_w_0()
                .truncate()
                .text_color(theme.text)
                .child(SensitiveText::new(name.clone())),
        );
    if !enabled {
        line = line.child(dot()).child(
            div()
                .debug_selector(|| "intern-automation-marker-off".into())
                .flex_none()
                .child("Off"),
        );
    }
    line
}

fn fork_marker(source_title: SharedString, theme: &Theme) -> AnyElement {
    let rule = || div().flex_1().min_w_0().h(px(1.0)).bg(theme.border_strong);
    div()
        .py(px(14.0))
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(rule())
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted.opacity(0.7))
                        .child(crate::localization::element(
                            zuse_i18n::messages::native::forked_from,
                        )),
                )
                .child(rule()),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_center()
                .text_size(crate::typography::text_sm())
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(SensitiveText::new(source_title)),
        )
        .into_any_element()
}

/// A passive one-line chip marking a question the agent asked — the
/// interactive controls live in the composer (chat-view.tsx `InputChip`):
/// 34px row, `rounded-[10px] border-white/[0.08] bg-white/[0.045] px-2
/// text-[12px]`, a 20px `bg-white/[0.09]` icon tile with a 12px
/// ChatRoundLine, the medium "Question" label, then the truncating value —
/// the first question's header once resolved, "Awaiting your answer…" while
/// pending. Neutral tones throughout; resolution never recolors the chip.
fn input_chip(header: SharedString, resolved: bool, theme: &Theme) -> AnyElement {
    let value: SharedString = if resolved {
        header
    } else {
        "Awaiting your answer…".into()
    };
    div()
        .py(px(4.0))
        .w_full()
        .child(
            div()
                .h(px(34.0))
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.0))
                .overflow_hidden()
                .rounded(px(10.0))
                .border_1()
                .border_color(crate::theme::hairline(0.08))
                .bg(crate::theme::ink(0.045))
                .px(px(8.0))
                .text_size(px(12.0))
                .child(
                    div()
                        .flex_none()
                        .size(px(20.0))
                        .rounded(px(6.0))
                        .bg(crate::theme::ink(0.09))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            crate::icons::icon(crate::icons::CHAT_ROUND_LINE)
                                .size(px(12.0))
                                .text_color(theme.text_muted),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_muted)
                        .child(SharedString::from("Question")),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(theme.text)
                        .child(SensitiveText::new(value)),
                ),
        )
        .into_any_element()
}

/// A small glyph standing in for the tool's icon (zuse uses an icon set; a
/// quiet monochrome character keeps the tile without shipping SVGs).
/// The glyph for a tool call (zuse tool-chip.tsx `toolIcon`, Solar set).
/// One glyph per tool kind, the same set the timeline uses everywhere: a
/// terminal for commands, a page for reads, a pencil for edits and writes, a
/// magnifier for searches, a globe for the web, a puzzle piece for MCP, a
/// robot for subagents and a wrench for anything unrecognized.
/// Distinct tool-kind icons a settled turn's fold header previews.
const TURN_PREVIEW_ICONS: usize = 5;

fn tool_icon_path(call: &ToolCall) -> &'static str {
    match call {
        ToolCall::Exec { .. } => crate::icons::TERMINAL,
        ToolCall::ReadFile { .. } => crate::icons::DOCUMENT,
        ToolCall::WriteFile { .. } | ToolCall::EditFile { .. } | ToolCall::ApplyPatch { .. } => {
            crate::icons::PEN
        }
        ToolCall::Search { .. } | ToolCall::Glob { .. } => crate::icons::MAGNIFER,
        ToolCall::WebFetch { .. } | ToolCall::WebSearch { .. } => crate::icons::TOOL_WEB,
        ToolCall::Todo { .. } => crate::icons::TOOL_TODO,
        call if is_agent_call(call) => crate::icons::TOOL_AGENT,
        ToolCall::Unknown { name, .. } if name == "Wait for agents" => crate::icons::TOOL_AGENT,
        call if zuse_protocol::view::is_intern_call(call) => crate::icons::TOOL_INTERN,
        call if computer_command(call).is_some() => crate::icons::LAPTOP,
        ToolCall::Mcp { .. } => crate::icons::WIDGET,
        ToolCall::Unknown { .. } => crate::icons::TOOL_GENERIC,
    }
}

/// Compact file-action chips show only the final path component. The full
/// path remains on the tool call (and in expanded diagnostics) for identity
/// and disambiguation. Accept both separator styles because remote tools can
/// report Windows paths even when the UI is running elsewhere.
fn file_badge_name(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .find(|component| !component.is_empty())
        .unwrap_or(path)
}

/// The body of an expanded chip card, under the header's separator. Diffs
/// render through the changes pane's section body — the real component, with
/// hunk headers, dual line-number gutters, accent bars, row washes, and
/// syntax runs — so an inline tool diff is indistinguishable from the
/// checkout diff sidebar. Output renders as a code block: verbatim mono
/// lines, indentation intact, counted-tail truncation.
fn detail_body(
    detail: &ToolDetail,
    diff_highlights: Option<Arc<crate::changes::DiffHighlights>>,
    selection_key: &str,
    theme: &Theme,
    diff_mode: crate::changes::DiffMode,
    cx: &gpui::App,
) -> AnyElement {
    let body = div().w_full().min_w_0().flex().flex_col().overflow_hidden();
    // Every line joins the transcript's selection, so paths, commands and
    // output can be drag-selected (across lines too) and copied. Lines clip
    // rather than ellipsize: selection maps the pointer onto the full text.
    let selectable = |line_ix: usize, text: SensitiveText| {
        div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(render::selectable_text_element(
                format!("{selection_key}-{line_ix}").into(),
                text,
                theme.selection,
            ))
    };
    let plain = |text: &SharedString, color: gpui::Hsla| {
        vec![TextRun {
            len: text.len(),
            font: gpui::font(theme.font_mono.clone()),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }]
    };
    match detail {
        // No comment layer: an inline tool diff is a record of what the
        // agent already did, not a review surface.
        ToolDetail::Diff { file, .. } => body
            .child(crate::changes::render_file_body_with_syntax(
                file,
                diff_highlights,
                theme,
                diff_mode,
            ))
            .into_any_element(),
        ToolDetail::Stats { stats } => body
            .py(px(6.0))
            .font_family(theme.font_mono.clone())
            .text_size(px(TOOL_TEXT_SIZE))
            .children(stats.iter().enumerate().map(|(stat_ix, stat)| {
                let path = SharedString::from(stat.path.clone());
                let runs = plain(&path, theme.text_faint);
                let path = SensitiveText::new(path).with_runs(runs);
                div()
                    .h(px(OUTPUT_LINE_HEIGHT))
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        crate::file_icons::icon(
                            crate::file_icons::FileIconIdentity::file(&stat.path),
                            theme.appearance,
                        )
                        .size(px(14.0))
                        .flex_none(),
                    )
                    .child(div().min_w_0().flex_1().child(selectable(stat_ix, path)))
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.success)
                            .child(SharedString::from(format!("+{}", stat.additions))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.danger)
                            .child(SharedString::from(format!("−{}", stat.deletions))),
                    )
            }))
            .into_any_element(),
        ToolDetail::Output {
            lines,
            truncated_by,
        } => {
            let rows: Vec<_> = lines.iter().map(AsRef::as_ref).collect();
            let hidden = privacy::hidden_in_rows(&rows, CALL_WRAP_COLS, cx);
            body.py(px(6.0))
                .font_family(theme.font_mono.clone())
                .text_size(px(TOOL_TEXT_SIZE))
                .children(
                    lines
                        .iter()
                        .zip(hidden)
                        .enumerate()
                        .map(|(line_ix, (line, hidden))| {
                            let row = div()
                                .h(px(OUTPUT_LINE_HEIGHT))
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .text_color(theme.text_faint);
                            if line.is_empty() {
                                return row;
                            }
                            let text = SensitiveText::new(line.clone())
                                .with_runs(plain(line, theme.text_faint))
                                .hiding(hidden);
                            row.child(selectable(line_ix, text))
                        }),
                )
                .when(*truncated_by > 0, |block| {
                    block.child(more_lines_row(*truncated_by, theme))
                })
                .into_any_element()
        }
        ToolDetail::Thought {
            lines,
            truncated_by,
        } => {
            // `None` for a blank separator row.
            let lines: Vec<_> = lines
                .iter()
                .map(|line| thought_line_text(line, theme))
                .collect();
            let rows: Vec<_> = lines
                .iter()
                .map(|line| line.as_ref().map_or("", |(text, _)| text.as_ref()))
                .collect();
            let hidden = privacy::hidden_in_rows(&rows, THOUGHT_WRAP_COLS, cx);
            body.py(px(6.0))
                .text_size(px(TOOL_TEXT_SIZE))
                .children(lines.into_iter().zip(hidden).enumerate().map(
                    |(line_ix, (line, hidden))| {
                        div()
                            .h(px(OUTPUT_LINE_HEIGHT))
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .children(line.map(|(text, runs)| {
                                let text = SensitiveText::new(text).with_runs(runs);
                                selectable(line_ix, text.hiding(hidden))
                            }))
                    },
                ))
                .when(*truncated_by > 0, |block| {
                    block.child(more_lines_row(*truncated_by, theme))
                })
                .into_any_element()
        }
    }
}

/// The counted-tail row under a truncated Output/Thought detail.
pub(crate) fn more_lines_row(truncated_by: usize, theme: &Theme) -> gpui::Div {
    div()
        .h(px(OUTPUT_LINE_HEIGHT))
        .flex()
        .items_center()
        .text_size(px(TOOL_TEXT_SIZE))
        .text_color(theme.text_faint)
        .child(SharedString::from(format!("… {truncated_by} more lines")))
}

/// Shape one flattened thought line into gpui text runs — the detail-body
/// palette: faint foreground prose, semibold for bold, mono for code,
/// underlined links (NOT clickable — a thought is a record, not a surface).
fn thought_line_text(line: &[InlineRun], theme: &Theme) -> Option<(SharedString, Vec<TextRun>)> {
    let mut text = String::new();
    let mut runs: Vec<TextRun> = Vec::new();
    for run in line {
        if run.text.is_empty() {
            continue;
        }
        let mut f = if run.style.code {
            gpui::font(theme.font_mono.clone())
        } else {
            gpui::font(theme.font_sans_fixed.clone())
        };
        if run.style.bold {
            f.weight = gpui::FontWeight::SEMIBOLD;
        }
        if run.style.italic {
            f.style = gpui::FontStyle::Italic;
        }
        runs.push(TextRun {
            len: run.text.len(),
            font: f,
            color: theme.text_faint,
            background_color: None,
            underline: run.style.link.is_some().then_some(gpui::UnderlineStyle {
                color: Some(theme.text_faint),
                thickness: px(1.0),
                wavy: false,
            }),
            strikethrough: run.style.strikethrough.then_some(gpui::StrikethroughStyle {
                thickness: px(1.0),
                color: Some(theme.text_faint),
            }),
        });
        text.push_str(&run.text);
    }
    if text.trim().is_empty() {
        return None;
    }
    Some((text.into(), runs))
}

/// The folded-narration chip's header detail — the first non-blank line of
/// the text, already flattened by [`thought_lines`] (inline markers became
/// styling, so they don't leak `**` glyphs into the one-liner).
fn note_chip_detail(tool: &ToolItem) -> String {
    let Some(ToolDetail::Thought { lines, .. }) = tool.detail.as_deref() else {
        return String::new();
    };
    for line in lines {
        let text: String = line.iter().map(|run| run.text.as_str()).collect();
        let text = single_line(text.trim());
        if !text.is_empty() {
            return text;
        }
    }
    String::new()
}

/// The trailing tile on a chip header, when it has one.
enum ChipTrail {
    /// Expand/collapse chevron — flipped while the detail body is open.
    Chevron { open: bool },
    /// Top-right "opens elsewhere" arrow — the spawn chip's link to its
    /// subagent tab.
    OpenArrow,
}

/// Opens a tool chip's file in the files panel through the transcript's
/// workspace-link handler.
#[derive(Clone)]
struct ToolFileOpener {
    link: render::LinkUi,
}

impl ToolFileOpener {
    /// Only paths the link handler resolves — inside one of the chat's roots,
    /// or an absolute host file it opens read-only — get a clickable badge;
    /// the rest stay inert instead of looking clickable and doing nothing.
    fn opens(&self, path: &str) -> bool {
        self.link.file_link(path).is_some()
    }

    fn open(&self, path: &str, window: &mut Window, cx: &mut gpui::App) {
        render::activate_link(
            render::LinkTarget::new(file_badge_name(path), path),
            render::LinkAction::Primary,
            Some(&self.link),
            window,
            cx,
        );
    }
}

/// The chip's content row, laid out like the timeline's tool rows: verb,
/// muted argument, status (+ trailing chevron when the chip expands). The
/// tool's glyph sits on the activity rail beside it. Shared between the
/// plain chip and the header of an expandable chip card; subagent spawns
/// take [`subagent_header_row`] instead.
///
/// `live` = the chip's group is the streaming tail: an unresolved call or a
/// thought still arriving shimmers its verb until it settles.
fn chip_header_row(
    tool: &ToolItem,
    trail: Option<ChipTrail>,
    live: bool,
    file_opener: Option<&ToolFileOpener>,
    theme: &Theme,
    view: gpui::EntityId,
    cx: &mut gpui::App,
) -> gpui::Div {
    if is_agent_tool(tool) {
        return subagent_header_row(tool, trail, None, theme, view, cx);
    }
    let (label, detail) = chip_label(tool);
    // "cargo build · Alex's MacBook Pro" for a command on another computer.
    let detail = match (tool.kind == ToolItemKind::Call)
        .then(|| computer_command(&tool.call))
        .flatten()
        .and_then(|(_, device)| computer_label(tool, device.as_deref(), cx))
    {
        Some((name, _)) => format!("{detail} · {name}"),
        None => detail,
    };
    let file_path = match &tool.call {
        ToolCall::ReadFile { path }
        | ToolCall::WriteFile { path, .. }
        | ToolCall::EditFile { path, .. }
        | ToolCall::ApplyPatch { path: Some(path) } => Some(path.as_str()),
        // A patch whose only file is known from its stats names that file.
        ToolCall::ApplyPatch { path: None } => match edited_files(tool).as_slice() {
            [only] => Some(*only),
            _ => None,
        },
        _ => None,
    }
    .filter(|_| tool.kind == ToolItemKind::Call);
    let open_file = file_path
        .zip(file_opener)
        .filter(|(path, opener)| opener.opens(path))
        .map(|(path, opener)| (path.to_owned(), opener.clone()));
    let failed = tool.is_error;
    // Text resolves its color during layout, so group-hover text needs stable
    // child IDs under the keyed, expandable header to retain hover state.
    let hover_text = trail.is_some();
    let shimmer = (live && !tool.resolved && !cx.reduce_motion()).then(shimmer_epoch);
    let code_detail = tool.kind == ToolItemKind::Call
        && matches!(tool.call, ToolCall::Exec { .. } | ToolCall::Mcp { .. })
        && plugin_tool(&tool.call).is_none();
    let stats = (tool.kind == ToolItemKind::Call)
        .then(|| chip_diff_stats(tool))
        .flatten();
    // A file row carries its `+N −N` inside the file pill.
    let (pill_stats, stats) = if file_path.is_some() {
        (stats, None)
    } else {
        (None, stats)
    };
    let detail_el: Option<AnyElement> = if let Some(path) = file_path {
        // A soft pill: the file's identity glyph, its name and what changed;
        // clicking it opens the file without toggling the chip.
        let badge = div()
            .min_w_0()
            .h(px(20.0))
            .flex()
            .items_center()
            .overflow_hidden()
            .gap(px(6.0))
            .rounded(px(5.0))
            .px(px(6.0))
            .bg(theme.ink(0.05))
            .font_family(theme.font_mono.clone())
            .text_size(px(TOOL_TEXT_SIZE - 1.0))
            .text_color(theme.text_muted)
            .child(
                crate::file_icons::icon(
                    crate::file_icons::FileIconIdentity::file(path),
                    theme.appearance,
                )
                .flex_none()
                .size(px(14.0))
                .opacity(0.85),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(SensitiveText::new(file_badge_name(path).to_owned())),
            )
            .when_some(pill_stats, |badge, (added, removed)| {
                badge.child(diff_stats_label(added, removed, theme))
            });
        Some(if !hover_text && open_file.is_none() {
            badge.into_any_element()
        } else {
            badge
                .id("tool-file-badge")
                .when(hover_text, |badge| {
                    badge.group_hover("tool-header", |style| style.text_color(theme.text))
                })
                .when_some(open_file, |badge, (path, opener)| {
                    badge
                        .debug_selector(|| "tool-file-badge".into())
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.ink(0.09)).text_color(theme.text))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            opener.open(&path, window, cx);
                        })
                })
                .into_any_element()
        })
    } else if detail.is_empty() {
        None
    } else if code_detail {
        // Commands and MCP calls read as code: quiet mono text, no pill, so
        // a run of them scans as one list rather than a stack of boxes.
        Some(
            div()
                .min_w_0()
                .h(px(20.0))
                .flex()
                .items_center()
                .font_family(theme.font_mono.clone())
                .text_size(px(TOOL_TEXT_SIZE - 1.0))
                .text_color(theme.text_muted)
                .child(div().min_w_0().truncate().child(SensitiveText::new(detail)))
                .into_any_element(),
        )
    } else {
        Some(
            div()
                .min_w_0()
                .truncate()
                // A thought's teaser reads as an aside.
                .when(tool.kind == ToolItemKind::Thought, |text| text.italic())
                .text_color(theme.text_muted)
                .child(SensitiveText::new(detail))
                .map(|text| {
                    if hover_text {
                        text.id("tool-detail")
                            .group_hover("tool-header", |style| style.text_color(theme.text))
                            .into_any_element()
                    } else {
                        text.into_any_element()
                    }
                }),
        )
    };
    div()
        .group("tool-header")
        .h(px(CHIP_CARD_HEIGHT))
        .w_full()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .text_size(px(TOOL_LABEL_SIZE))
        .line_height(px(TOOL_LABEL_LINE_HEIGHT))
        .child(
            div()
                .flex_none()
                .max_w(px(256.0))
                .h(px(TOOL_LABEL_LINE_HEIGHT))
                .flex()
                .items_center()
                .overflow_hidden()
                .text_color(theme.text_muted)
                .child(tool_group_title(
                    format!("shimmer-tool-{view}-{}", tool.part_id),
                    label,
                    shimmer,
                    theme,
                ))
                .map(|label| {
                    if hover_text {
                        label
                            .id("tool-label")
                            .group_hover("tool-header", |style| style.text_color(theme.text))
                            .into_any_element()
                    } else {
                        label.into_any_element()
                    }
                }),
        )
        .when(failed, |row| {
            row.child(
                div()
                    .flex_none()
                    .text_size(px(TOOL_TEXT_SIZE - 1.0))
                    .text_color(theme.danger)
                    .child(tr(cx, msg::tools::tool_row_error_2)),
            )
        })
        .when_some(detail_el, |row, detail| {
            row.child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(detail),
            )
        })
        .when_some(stats, |row, (added, removed)| {
            row.child(diff_stats_label(added, removed, theme).text_size(px(TOOL_TEXT_SIZE - 1.0)))
        })
        .when_some(trail, |row, trail| {
            // The disclosure chevron surfaces on hover (or stays while open).
            let open = matches!(trail, ChipTrail::Chevron { open: true });
            row.child(
                div()
                    .size(px(18.0))
                    .flex_none()
                    .when(!open, |tile| {
                        tile.opacity(0.0)
                            .group_hover("tool-header", |style| style.opacity(1.0))
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        crate::icons::icon(if open {
                            crate::icons::ALT_ARROW_DOWN
                        } else {
                            crate::icons::ALT_ARROW_RIGHT
                        })
                        .size(px(12.0))
                        .text_color(theme.text_muted),
                    ),
            )
        })
}

/// One clock for every live chip's shimmer, so rows arriving mid-sweep fall
/// in step with the ones above them.
fn shimmer_epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// A chip's verb and argument. Calls share the terminal viewport's naming
/// (`tool_chip_content`), with the file verbs in the tense of the call
/// (Reading → Read, Editing → Edited); a thought is "Thinking" over its
/// opening sentence.
fn chip_label(tool: &ToolItem) -> (SharedString, String) {
    match tool.kind {
        ToolItemKind::Thought => ("Thinking".into(), thought_teaser(&note_chip_detail(tool))),
        ToolItemKind::Note => ("Wrote".into(), note_chip_detail(tool)),
        ToolItemKind::Call if let Some((command, _)) = computer_command(&tool.call) => {
            let label = if tool.resolved { "Ran" } else { "Running" };
            (label.into(), single_line(&command))
        }
        // A plugin call names the plugin and what it did: "Linear  List issues".
        ToolItemKind::Call if let Some(call) = plugin_tool(&tool.call) => {
            (call.plugin.into(), call.action)
        }
        // A patch across several files names how many, not "workspace".
        ToolItemKind::Call
            if matches!(tool.call, ToolCall::ApplyPatch { path: None })
                && edited_files(tool).len() > 1 =>
        {
            let verb = if tool.resolved { "Edited" } else { "Editing" };
            (
                format!("{verb} {} files", edited_files(tool).len()).into(),
                String::new(),
            )
        }
        ToolItemKind::Call => {
            let (label, detail) = tool_chip_content(&tool.call);
            let pending = !tool.resolved;
            let label = match &tool.call {
                ToolCall::Exec { .. } if pending => "Running",
                ToolCall::Exec { .. } => "Ran",
                ToolCall::ReadFile { .. } if pending => "Reading",
                ToolCall::WriteFile { .. } if pending => "Writing",
                ToolCall::WriteFile { .. } => "Wrote",
                ToolCall::EditFile { .. } | ToolCall::ApplyPatch { .. } if pending => "Editing",
                ToolCall::EditFile { .. } | ToolCall::ApplyPatch { .. } => "Edited",
                _ => label,
            };
            (label.into(), detail)
        }
    }
}

/// A call to one of Zuse's plugin tools, named for people. The live catalog's
/// name wins over the bundled one, so plugins it alone lists read right.
fn plugin_tool(call: &ToolCall) -> Option<zuse_protocol::plugin_tools::PluginToolCall> {
    let ToolCall::Mcp {
        server,
        tool,
        input,
    } = call
    else {
        return None;
    };
    let mut call = zuse_protocol::plugin_tools::plugin_tool_call(server, tool, input.as_ref())?;
    if let Some(name) = call
        .plugin_id
        .as_deref()
        .and_then(crate::plugin_logos::known_name)
    {
        call.plugin = name;
    }
    Some(call)
}

/// The logo a plugin call's row shows in place of its tool glyph, once the
/// call's address names a plugin the app has a logo for.
fn plugin_tool_logo(call: &ToolCall) -> Option<SharedString> {
    plugin_tool(call)?
        .plugin_id
        .as_deref()
        .and_then(crate::plugin_logos::logo_path)
}

/// The opening sentence of a thought, for its one-line teaser.
fn thought_teaser(text: &str) -> String {
    let text = text.trim();
    let end = text
        .char_indices()
        .find(|&(ix, ch)| {
            matches!(ch, '.' | '?' | '!')
                && text[ix + ch.len_utf8()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        })
        .map(|(ix, ch)| ix + ch.len_utf8());
    match end {
        Some(end) => text[..end].to_owned(),
        None => text.to_owned(),
    }
}

/// Lines an edit added and removed, from its doc-resident detail.
/// `+N −N` in the diff colors, each side only when non-zero.
fn diff_stats_label(added: u64, removed: u64, theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.0))
        .when(added > 0, |stats| {
            stats.child(
                div()
                    .text_color(theme.success.opacity(0.85))
                    .child(SharedString::from(format!("+{added}"))),
            )
        })
        .when(removed > 0, |stats| {
            stats.child(
                div()
                    .text_color(theme.danger.opacity(0.85))
                    .child(SharedString::from(format!("\u{2212}{removed}"))),
            )
        })
}

/// The files an edit's diff stats name, in order.
fn edited_files(tool: &ToolItem) -> Vec<&str> {
    match tool.detail.as_deref() {
        Some(ToolDetail::Stats { stats }) => stats.iter().map(|stat| stat.path.as_str()).collect(),
        _ => Vec::new(),
    }
}

fn chip_diff_stats(tool: &ToolItem) -> Option<(u64, u64)> {
    let (added, removed) = match tool.detail.as_deref()? {
        ToolDetail::Stats { stats } => stats.iter().fold((0, 0), |(a, r), stat| {
            (a + stat.additions, r + stat.deletions)
        }),
        ToolDetail::Diff { file, .. } => (u64::from(file.additions), u64::from(file.deletions)),
        _ => return None,
    };
    (added > 0 || removed > 0).then_some((added, removed))
}

/// A subagent's row: lifecycle glyph, robot, the task as its title, the
/// latest output (or status) muted beside it, the model it runs on, and a
/// chevron on hover when the row opens the subagent's transcript.
/// A subagent row's inline padding: the hover wash's inset around its content.
const SUBAGENT_CHIP_PAD_X: f32 = 8.0;

#[allow(clippy::too_many_arguments)]
fn subagent_row_content(
    part_id: &str,
    title: SharedString,
    detail: SharedString,
    status: SubagentStatus,
    model: Option<SharedString>,
    trail: Option<ChipTrail>,
    brand: Option<(&'static str, Option<gpui::Hsla>)>,
    theme: &Theme,
    view: gpui::EntityId,
    cx: &mut gpui::App,
) -> gpui::Div {
    let running = matches!(status, SubagentStatus::Running);
    let failed = matches!(status, SubagentStatus::Failed);
    let shimmer = (running && !cx.reduce_motion()).then(shimmer_epoch);
    let glyph = div()
        .size(px(12.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .map(|slot| {
            if failed {
                slot.child(
                    crate::icons::icon(crate::icons::CLOSE)
                        .size(px(12.0))
                        .text_color(theme.danger),
                )
            } else if running {
                // A live dot in a soft halo.
                slot.child(
                    div()
                        .size(px(9.0))
                        .rounded_full()
                        .bg(theme.success.opacity(0.3))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().size(px(5.0)).rounded_full().bg(theme.success)),
                )
            } else {
                slot.child(
                    crate::icons::icon(crate::icons::CHECK)
                        .size(px(12.0))
                        .text_color(theme.success),
                )
            }
        });
    div()
        .group("tool-header")
        .h(px(CHIP_HEADER_HEIGHT))
        .max_w_full()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(SUBAGENT_CHIP_PAD_X))
        .text_size(px(TOOL_LABEL_SIZE))
        .line_height(px(TOOL_LABEL_LINE_HEIGHT))
        .child(glyph)
        // The provider's mark in the row's own ink, not its brand color:
        // several agents read as one quiet column.
        .child(match brand {
            Some((path, _)) => crate::icons::icon(path)
                .size(px(14.0))
                .text_color(theme.text),
            None => crate::icons::icon(crate::icons::TOOL_AGENT)
                .size(px(14.0))
                .text_color(theme.text_muted),
        })
        .child(
            div()
                .flex_none()
                .max_w(px(224.0))
                .truncate()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(SensitiveText::new(title)),
        )
        .child(
            div()
                .min_w_0()
                .max_w(px(448.0))
                .h(px(TOOL_LABEL_LINE_HEIGHT))
                .flex()
                .items_center()
                .overflow_hidden()
                .text_color(if failed {
                    theme.danger
                } else {
                    theme.text_muted
                })
                .child(tool_group_title(
                    format!("shimmer-sub-{view}-{part_id}"),
                    detail,
                    shimmer,
                    theme,
                )),
        )
        .when_some(model, |row, model| {
            // Which model the child runs on, when the spawn named one: bare
            // faint text, so the passive label never reads as a control.
            row.child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(theme.text_faint)
                    .child(model),
            )
        })
        .when_some(trail, |row, trail| {
            let open = matches!(trail, ChipTrail::Chevron { open: true });
            row.child(
                div()
                    .size(px(14.0))
                    .flex_none()
                    .when(!open, |tile| {
                        tile.opacity(0.0)
                            .group_hover("tool-header", |style| style.opacity(1.0))
                    })
                    .child(
                        crate::icons::icon(if open {
                            crate::icons::ALT_ARROW_DOWN
                        } else {
                            crate::icons::ALT_ARROW_RIGHT
                        })
                        .size(px(14.0))
                        .text_color(theme.text_muted),
                    ),
            )
        })
}

fn subagent_header_row(
    tool: &ToolItem,
    trail: Option<ChipTrail>,
    brand: Option<(&'static str, Option<gpui::Hsla>)>,
    theme: &Theme,
    view: gpui::EntityId,
    cx: &mut gpui::App,
) -> gpui::Div {
    let (_, description) = tool_chip_content(&tool.call);
    let status = if tool.is_error {
        SubagentStatus::Failed
    } else {
        agent_status(tool)
    };
    let running = matches!(status, SubagentStatus::Running);
    let failed = matches!(status, SubagentStatus::Failed);
    let title: SharedString = if description.is_empty() {
        "Agent".into()
    } else {
        description.into()
    };
    let detail: SharedString = match tool.subagent_tail.as_deref().map(single_line) {
        Some(tail) if !tail.is_empty() => tail.into(),
        _ if failed => "Failed".into(),
        _ if running => "Running".into(),
        _ => "Done".into(),
    };
    let model = tool
        .call
        .subagent_model()
        .map(|model| SharedString::from(model.to_owned()));
    subagent_row_content(
        &tool.part_id,
        title,
        detail,
        status,
        model,
        trail,
        brand,
        theme,
        view,
        cx,
    )
}

/// The header row of an expandable chip card.
fn chip_header(
    tool: &ToolItem,
    open: bool,
    live: bool,
    file_opener: Option<&ToolFileOpener>,
    theme: &Theme,
    view: gpui::EntityId,
    cx: &mut gpui::App,
) -> gpui::Div {
    chip_header_row(
        tool,
        Some(ChipTrail::Chevron { open }),
        live,
        file_opener,
        theme,
        view,
        cx,
    )
}

/// Max chars a subagent tab title keeps. The strip chip is fixed-width and
/// truncates visually, but the derived title also rides drag ghosts and any
/// future pickers — cap it at the source.
const SUBAGENT_TITLE_MAX: usize = 40;

/// First line of `text`, trimmed, capped at `max` chars with an ellipsis.
fn title_line(text: &str, max: usize) -> Option<String> {
    let line = text.lines().find(|l| !l.trim().is_empty())?.trim();
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max {
        out.push('…');
    }
    Some(out)
}

/// Drop a leading "Agent"/"Task" genus (with its `:` and spacing) from a
/// spawn-title candidate. Only a real word boundary strips — "Taskmaster"
/// keeps its name. A bare "Agent"/"Task" strips to "" (no context at all).
fn strip_spawn_prefix(text: &str) -> &str {
    let t = text.trim();
    for prefix in ["agent", "task"] {
        if t.len() >= prefix.len()
            && t.is_char_boundary(prefix.len())
            && t[..prefix.len()].eq_ignore_ascii_case(prefix)
        {
            let rest = &t[prefix.len()..];
            if rest.is_empty() {
                return "";
            }
            if rest.starts_with(':') || rest.starts_with(char::is_whitespace) {
                return rest.trim_start_matches(':').trim();
            }
        }
    }
    t
}

/// Tab title for a spawn chip's subagent surface: the BARE task description
/// ("verify the marker pipeline"). The chip keeps the tool's fuller name —
/// a fixed-width tab spent on "Agent: " never shows the task, so the genus
/// is stripped here and the call input's description/prompt fields back up
/// a bare name (older docs); "Subagent" only as the last resort.
pub(crate) fn subagent_tab_title(call: &ToolCall) -> SharedString {
    let (name, input) = match call {
        ToolCall::Unknown { name, input } => (name.as_str(), input.as_ref()),
        ToolCall::Mcp { tool, input, .. } => (tool.as_str(), input.as_ref()),
        _ => return "Subagent".into(),
    };
    let candidates = [
        Some(name),
        input.and_then(|i| i.get("description")?.as_str()),
        input.and_then(|i| i.get("prompt")?.as_str()),
    ];
    for text in candidates.into_iter().flatten() {
        if let Some(title) = title_line(strip_spawn_prefix(text), SUBAGENT_TITLE_MAX) {
            return title.into();
        }
    }
    "Subagent".into()
}

/// Clip one newly appended task row to its committed height. Fade and lift are
/// applied to the row content itself, leaving the connector at full contrast
/// while it draws; fading the whole row made the path animation imperceptible.
fn reveal_tool_row(row: AnyElement, height: f32, progress: f32) -> AnyElement {
    if progress >= 1.0 {
        return row;
    }
    div()
        .w_full()
        .h(px(height * progress))
        .flex_none()
        .overflow_hidden()
        .child(row)
        .into_any_element()
}

/// BoardUI-style task tree with Zuse's tool glyph restored at each branch tip.
/// The previous row draws the first leg of a new arrival to its lower boundary;
/// this row then continues down, rounds the elbow, and finally reveals the icon.
/// One paint owns every segment in a row, avoiding alpha-darkened joints.
fn activity_rail(
    tool: &ToolItem,
    has_predecessor: bool,
    continues: bool,
    reveal: f32,
    continuation_reveal: f32,
    row_height: f32,
    theme: &Theme,
    cx: &gpui::App,
) -> gpui::Div {
    let tint = if tool.is_error {
        theme.danger
    } else {
        theme.text_muted
    };
    let computer_icon = (tool.kind == ToolItemKind::Call)
        .then(|| computer_command(&tool.call))
        .flatten()
        .and_then(|(_, device)| computer_label(tool, device.as_deref(), cx))
        .map(|(_, icon)| icon);
    let (_, branch_reveal) = tool_connector_parts(reveal, has_predecessor);
    activity_connectors(
        has_predecessor,
        continues,
        reveal,
        continuation_reveal,
        row_height,
        ACTIVITY_GUTTER_WIDTH,
        theme,
    )
    .child(
        match (
            computer_icon,
            (tool.kind == ToolItemKind::Call)
                .then(|| plugin_tool_logo(&tool.call))
                .flatten(),
        ) {
            // A plugin call shows its plugin's logo in place of the glyph.
            (None, Some(logo)) => gpui::img(logo)
                .absolute()
                .left(px(ACTIVITY_ICON_LEFT))
                .top(px(row_height / 2.0 - ACTIVITY_ICON_SIZE / 2.0))
                .size(px(ACTIVITY_ICON_SIZE))
                .rounded(px(3.0))
                .opacity(branch_reveal)
                .into_any_element(),
            (computer_icon, _) => {
                crate::icons::icon(computer_icon.unwrap_or_else(|| match tool.kind {
                    ToolItemKind::Thought => crate::icons::BRAIN,
                    ToolItemKind::Note => crate::icons::PEN,
                    ToolItemKind::Call => tool_icon_path(&tool.call),
                }))
                .absolute()
                .left(px(ACTIVITY_ICON_LEFT))
                .top(px(row_height / 2.0 - ACTIVITY_ICON_SIZE / 2.0))
                .size(px(ACTIVITY_ICON_SIZE))
                .opacity(branch_reveal)
                .text_color(tint)
                .into_any_element()
            }
        },
    )
}

/// A command an agent ran on one of the owner's computers: what it ran,
/// and its computer selector (an ID or name; none means the primary).
pub(crate) fn computer_command(call: &ToolCall) -> Option<(String, Option<String>)> {
    let (name, input) = match call {
        ToolCall::Mcp { tool, input, .. } => (tool.as_str(), input.as_ref()),
        ToolCall::Unknown { name, input } => (name.as_str(), input.as_ref()),
        _ => return None,
    };
    let tool = name.rsplit("__").next().unwrap_or(name);
    if !matches!(tool, "run_on_computer" | "run_computer_task") {
        return None;
    }
    let input = input.cloned().unwrap_or_default();
    let command = input["command"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| "Computer task".to_owned());
    let computer = input["device_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .or_else(|| {
            input["computer"]
                .as_str()
                .filter(|name| !name.trim().is_empty())
        });
    Some((command, computer.map(str::to_owned)))
}

/// The name and icon of a command's computer, from the account's computers
/// or, in a shared chat, a teammate's ("Bruno's MacBook").
fn computer_label(
    tool: &ToolItem,
    device: Option<&str>,
    cx: &gpui::App,
) -> Option<(String, &'static str)> {
    cx.try_global::<crate::composer::computers::ComputerDirectory>()
        .and_then(|directory| directory.label_for(device, tool.computer_request.as_deref()))
        .or_else(|| {
            tool.computer_name
                .clone()
                .map(|name| (name, crate::icons::MONITOR))
        })
}

fn computer_request_id(output: &str) -> Option<String> {
    let result: serde_json::Value = serde_json::from_str(output).ok()?;
    let decoded = result["content"][0]["text"]
        .as_str()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
    decoded.as_ref().unwrap_or(&result)["requestId"]
        .as_str()
        .map(str::to_owned)
}

/// The task tree's trunk and rounded elbow for one row, `width` wide; the
/// caller places the row's own glyph after it.
fn activity_connectors(
    has_predecessor: bool,
    continues: bool,
    reveal: f32,
    continuation_reveal: f32,
    row_height: f32,
    width: f32,
    theme: &Theme,
) -> gpui::Div {
    let color = theme.hairline(0.12);
    let (incoming_reveal, branch_reveal) = tool_connector_parts(reveal, has_predecessor);
    div().relative().w(px(width)).flex_none().child(
        canvas(
            move |_, _, _| (),
            move |bounds, _, window, _| {
                let x = bounds.origin.x + px(ACTIVITY_TRUNK_X);
                let branch_y = bounds.origin.y + px(row_height / 2.0);
                let bend_y = branch_y - px(ACTIVITY_BEND_RADIUS);
                // Union the ribbons before painting. Stroke tessellation
                // blends intersections twice, even in a single path.
                let mut tree = PathBuilder::fill().with_style(gpui::PathStyle::Fill(
                    gpui::FillOptions::default().with_fill_rule(gpui::FillRule::NonZero),
                ));
                if incoming_reveal > 0.0 {
                    let mut bottom = point(
                        x,
                        bounds.origin.y
                            + px((row_height / 2.0 - ACTIVITY_BEND_RADIUS) * incoming_reveal),
                    );
                    if incoming_reveal >= 1.0 && continues && continuation_reveal > 0.0 {
                        let continuation_height = (f32::from(bounds.size.height)
                            - (row_height / 2.0 - ACTIVITY_BEND_RADIUS))
                            .max(0.0);
                        bottom = point(x, bend_y + px(continuation_height * continuation_reveal));
                    }
                    activity_ribbon(&mut tree, &[point(x, bounds.origin.y), bottom]);
                }
                if branch_reveal > 0.0 {
                    let points: Vec<_> = activity_branch_points(branch_reveal)
                        .into_iter()
                        .map(|p| point(x + px(p.x), bend_y + px(p.y)))
                        .collect();
                    activity_ribbon(&mut tree, &points);
                }
                if let Ok(path) = tree.build() {
                    window.paint_path(path, color);
                }
            },
        )
        .absolute()
        .inset_0(),
    )
}

/// A clockwise ribbon contour. Nonzero fill unions intersecting contours,
/// preserving one alpha contribution at the fork on transparent surfaces.
fn activity_ribbon(path: &mut PathBuilder, points: &[Point<Pixels>]) {
    let mut left = Vec::with_capacity(points.len());
    let mut right = Vec::with_capacity(points.len());
    for (ix, p) in points.iter().enumerate() {
        let a = points[ix.saturating_sub(1)];
        let b = points[(ix + 1).min(points.len() - 1)];
        let dx = f32::from(b.x - a.x);
        let dy = f32::from(b.y - a.y);
        let length = dx.hypot(dy).max(0.0001);
        let normal = point(px(-dy / length * 0.5), px(dx / length * 0.5));
        left.push(*p + normal);
        right.push(*p - normal);
    }
    path.move_to(left[0]);
    for p in left.iter().skip(1).chain(right.iter().rev()) {
        path.line_to(*p);
    }
    path.close();
}

/// A plain activity row, or a card for a subagent without a linked document.
fn tool_chip(
    tool: &ToolItem,
    rail: bool,
    live: bool,
    has_predecessor: bool,
    continues: bool,
    content_reveal: f32,
    connector_reveal: f32,
    continuation_reveal: f32,
    file_opener: Option<&ToolFileOpener>,
    theme: &Theme,
    view: gpui::EntityId,
    cx: &mut gpui::App,
) -> AnyElement {
    let row_height = if rail {
        TOOL_TREE_ROW_HEIGHT
    } else {
        CHIP_HEIGHT
    };
    div()
        .h(px(row_height))
        .w_full()
        .flex_none()
        .flex()
        .flex_row()
        .when(rail, |row| {
            row.child(activity_rail(
                tool,
                has_predecessor,
                continues,
                connector_reveal,
                continuation_reveal,
                row_height,
                theme,
                cx,
            ))
        })
        .child(
            div()
                .when(rail, |el| el.ml(px(ACTIVITY_TEXT_GAP)))
                .my(px((row_height - CHIP_CARD_HEIGHT) / 2.0))
                .h(px(CHIP_CARD_HEIGHT))
                .min_w_0()
                .flex_1()
                .flex()
                .items_center()
                .overflow_hidden()
                .when(rail && content_reveal < 1.0, |card| {
                    card.relative()
                        .top(px(4.0 * (1.0 - content_reveal)))
                        .opacity(content_reveal)
                })
                .child(chip_header_row(
                    tool,
                    None,
                    live,
                    file_opener,
                    theme,
                    view,
                    cx,
                )),
        )
        .into_any_element()
}

/// A spawn chip: same card as [`tool_chip`], but the WHOLE card is the
/// "open the subagent tab" click (open-arrow tile in the trailing slot).
/// No accordion — an inline body would only repeat the subagent's own
/// transcript. The group guide rail is omitted for agent-only rows (no
/// collapse header for it to hang from).
/// Provider tiles shown over a subagent group, overlapping like avatars.
const AGENT_AVATAR_MAX: usize = 3;
const AGENT_AVATAR_SIZE: f32 = 20.0;

/// A subagent group's avatar stack: one tile per agent (up to
/// [`AGENT_AVATAR_MAX`], then "+N"), each the provider's mark; the ring in
/// the page tone separates the overlapping tiles.
fn agent_avatar_stack(
    brands: &[Option<(&'static str, Option<gpui::Hsla>)>],
    theme: &Theme,
) -> gpui::Div {
    let count = brands.len();
    let tile = || {
        div()
            .size(px(AGENT_AVATAR_SIZE))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .border_2()
            .border_color(theme.bg)
            .bg(theme.element_hover)
    };
    let shown = count.min(AGENT_AVATAR_MAX);
    let tiles = shown + usize::from(count > AGENT_AVATAR_MAX);
    // Overlapping tiles: each after the first adds its width less the
    // overlap. Sized explicitly so negative margins never shrink the slot.
    let width = AGENT_AVATAR_SIZE + tiles.saturating_sub(1) as f32 * (AGENT_AVATAR_SIZE - 6.0);
    div()
        .w(px(width))
        .flex_none()
        .flex()
        .items_center()
        .children(brands.iter().take(shown).enumerate().map(|(ix, brand)| {
            tile().when(ix > 0, |tile| tile.ml(px(-6.0))).child(
                crate::icons::icon(brand.map_or(crate::icons::TOOL_AGENT, |(path, _)| path))
                    .size(px(12.0))
                    .text_color(theme.text),
            )
        }))
        .when(count > AGENT_AVATAR_MAX, |stack| {
            stack.child(
                tile()
                    .ml(px(-6.0))
                    .text_size(px(10.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .child(SharedString::from(format!("+{}", count - AGENT_AVATAR_MAX))),
            )
        })
}

/// Where a spawn row sits in its group's task tree: whether a row precedes
/// it, whether one follows, and the connectors' reveal progress.
#[derive(Clone, Copy)]
struct TreePlace {
    has_predecessor: bool,
    continues: bool,
    reveal: f32,
    continuation_reveal: f32,
}

/// Width of a spawn row's tree gutter: trunk and elbow, no tool glyph (the
/// row leads with its own status mark).
const AGENT_TREE_WIDTH: f32 = ACTIVITY_BRANCH_END_X + 2.0;

fn subagent_chip_frame(
    id: SharedString,
    content: gpui::Div,
    on_open: Option<Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static>>,
    tree: Option<TreePlace>,
    theme: &Theme,
) -> AnyElement {
    // Under a group header the row hangs off the task tree at the tree's
    // height, so the fold measures it like any other tool row.
    let row_height = if tree.is_some() {
        TOOL_TREE_ROW_HEIGHT
    } else {
        CHIP_HEIGHT
    };
    div()
        .h(px(row_height))
        .w_full()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .when_some(tree, |row, place| {
            row.child(
                activity_connectors(
                    place.has_predecessor,
                    place.continues,
                    place.reveal,
                    place.continuation_reveal,
                    row_height,
                    AGENT_TREE_WIDTH,
                    theme,
                )
                .h_full()
                .flex_none(),
            )
        })
        .child(
            div()
                .id(id)
                .h(px(CHIP_CARD_HEIGHT))
                .min_w_0()
                .max_w_full()
                .flex()
                .items_center()
                .overflow_hidden()
                // A flat content-width line; only hover gives it a wash.
                // The header row's own 8px pad is the wash's breathing room:
                // outside the task tree the card hangs that pad into the
                // gutter, so at rest and on hover the status mark sits flush
                // with the Thinking and "Ran N commands" rows.
                .when(tree.is_none(), |card| card.ml(px(-SUBAGENT_CHIP_PAD_X)))
                .rounded(px(4.0))
                .when_some(on_open, |card, on_open| {
                    card.cursor_pointer()
                        .hover(|s| s.bg(crate::theme::ink(0.05)))
                        .on_click(move |event, window, cx| on_open(event, window, cx))
                })
                .child(content),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn subagent_chip(
    tool: &ToolItem,
    id: SharedString,
    on_open: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    tree: Option<TreePlace>,
    brand: Option<(&'static str, Option<gpui::Hsla>)>,
    theme: &Theme,
    view: gpui::EntityId,
    cx: &mut gpui::App,
) -> AnyElement {
    let content = subagent_header_row(tool, Some(ChipTrail::OpenArrow), brand, theme, view, cx);
    subagent_chip_frame(id, content, Some(Box::new(on_open)), tree, theme)
}

#[allow(clippy::too_many_arguments)]
fn child_chat_subagent_chip(
    meta: &ChildChatMeta,
    part_id: &str,
    id: SharedString,
    on_open: Option<Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static>>,
    tree: Option<TreePlace>,
    theme: &Theme,
    view: gpui::EntityId,
    cx: &mut gpui::App,
) -> AnyElement {
    let trail = on_open.is_some().then_some(ChipTrail::OpenArrow);
    let content = subagent_row_content(
        part_id,
        meta.title.clone(),
        meta.detail.clone(),
        meta.status,
        meta.model.clone(),
        trail,
        meta.brand,
        theme,
        view,
        cx,
    );
    subagent_chip_frame(id, content, on_open, tree, theme)
}

fn entry_fingerprint(entry: &SessionMessageEntry, pending: bool) -> u64 {
    let mut acc: Vec<u8> = Vec::with_capacity(entry.parts.len() * 8 + 16);
    acc.extend_from_slice(entry.id.as_bytes());
    acc.extend_from_slice(entry.device_id.as_bytes());
    acc.push(match entry.status {
        None => 0,
        Some(MessageStatus::Streaming) => 1,
        Some(MessageStatus::Complete) => 2,
        Some(MessageStatus::Aborted) => 3,
    });
    acc.push(pending as u8);
    acc.extend_from_slice(&entry.duration_ms.unwrap_or(0).to_le_bytes());
    for part in &entry.parts {
        acc.extend_from_slice(part.id().as_bytes());
        acc.extend_from_slice(&(part.byte_len() as u64).to_le_bytes());
        if entry.role == MessageRole::User
            && let MessagePart::Text { text, .. } = part
        {
            // A replacement can change Markdown without changing its length.
            acc.extend_from_slice(text.as_bytes());
        }
        if matches!(
            part,
            MessagePart::AgentContext { .. } | MessagePart::MessageSource { .. }
        ) {
            acc.extend_from_slice(&serde_json::to_vec(part).unwrap_or_default());
        }
        if let MessagePart::Tool {
            is_error,
            resolved,
            subagent_ref,
            subagent_status,
            subagent_tail,
            diff_stats,
            ..
        } = part
        {
            acc.push(*is_error as u8 | (*resolved as u8) << 1);
            if let Some(stats) = diff_stats {
                for stat in stats {
                    acc.extend_from_slice(stat.path.as_bytes());
                    acc.push(0);
                    acc.extend_from_slice(&stat.additions.to_le_bytes());
                    acc.extend_from_slice(&stat.deletions.to_le_bytes());
                }
            }
            // Subagent lifecycle mutates a COMPLETED entry in place (eager-
            // done: the spawn resolves while the subagent runs on) and
            // `byte_len` above doesn't cover these fields — hash them or the
            // cached rows never refresh on status/tail changes.
            acc.push(
                subagent_ref.is_some() as u8
                    | match subagent_status {
                        None => 0,
                        Some(SubagentStatus::Running) => 1 << 1,
                        Some(SubagentStatus::Done) => 2 << 1,
                        Some(SubagentStatus::Failed) => 3 << 1,
                    },
            );
            if let Some(tail) = subagent_tail {
                acc.extend_from_slice(tail.as_bytes());
            }
        }
        if let MessagePart::Image {
            path,
            name,
            mime_type,
            ..
        } = part
        {
            for field in [path, name, mime_type] {
                acc.extend_from_slice(field.as_bytes());
                acc.push(0);
            }
        }
        if let MessagePart::Visual { path, title, .. } = part {
            for field in [path, title] {
                acc.extend_from_slice(field.as_bytes());
                acc.push(0);
            }
        }
        if let MessagePart::UiBlock { spec, .. } = part {
            acc.extend_from_slice(spec.as_bytes());
            acc.push(0);
        }
        if let MessagePart::McpApp { title, server, .. } = part {
            for field in [title, server] {
                acc.extend_from_slice(field.as_bytes());
                acc.push(0);
            }
        }
        if let MessagePart::Input {
            resolved, answers, ..
        } = part
        {
            acc.push(0x10 | *resolved as u8);
            for answer in answers {
                acc.extend_from_slice(answer.question_id.as_bytes());
                for label in &answer.labels {
                    acc.push(0);
                    acc.extend_from_slice(label.as_bytes());
                }
                acc.push(1);
            }
        }
    }
    fnv1a(&acc)
}

impl Render for Transcript {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if record_view_frame("transcript") {
            tracing::warn!(
                distance = self.distance_from_bottom(),
                spring = self.spring_should_run(),
                velocity = self.spring.velocity,
                target_velocity = self.spring.target_vel,
                own_turn = self.own_turn.is_some(),
                veils = self.veils.len(),
                "transcript motion state"
            );
        }
        const RECENT_RENDER_CACHE_ROWS: usize = 96;
        for id in &self.rendered_rows {
            if self.recent_cache_set.insert(id.clone()) {
                self.recent_cache_order.push_back(id.clone());
            }
        }
        let mut rotated = 0usize;
        while self.recent_cache_order.len() > RECENT_RENDER_CACHE_ROWS
            && rotated < self.recent_cache_order.len()
        {
            if let Some(oldest) = self.recent_cache_order.pop_front() {
                if self.rendered_rows.contains(&oldest) {
                    self.recent_cache_order.push_back(oldest);
                    rotated += 1;
                } else {
                    self.recent_cache_set.remove(&oldest);
                    rotated = 0;
                }
            }
        }
        self.render_cache
            .borrow_mut()
            .retain_rows(&self.recent_cache_set);
        self.user_markdown
            .retain(|id, _| self.recent_cache_set.contains(id));
        // Release embedded browser pages once their rows leave the viewport.
        self.html_visuals.retain(|id, frame| {
            let keep = self.rendered_rows.contains(id);
            if !keep {
                frame.update(cx, |frame, cx| frame.close(cx));
            }
            keep
        });
        self.mcp_apps.retain(&self.rendered_rows, cx);
        self.rendered_rows.clear();
        // The working line rides in the last row, whose height the list
        // caches: a different line remeasures it.
        let line = self.working_line(cx);
        if line != self.last_line {
            self.last_line = line;
            self.remeasure_last_row();
        }
        let compact_mode = crate::settings::transcript_compact_mode(cx);
        if self.compact_mode != compact_mode {
            self.compact_mode = compact_mode;
            // The row SPLIT differs by mode (one work fold vs per-segment
            // groups + narration rows) — the fingerprint above already keys
            // on it, so a fresh sync rebuilds everything.
            self.last_source = None;
            self.sync(cx);
        }
        let code_fences_generation = crate::settings::code_fences_generation(cx);
        if self.code_fences_generation != code_fences_generation {
            self.code_fences_generation = code_fences_generation;
            // Horizontal positions are ephemeral. Reset every block owned by
            // this Transcript even when the toggle originated in another one.
            for runtime in self.code_fences.values() {
                runtime.scroll.set_offset(Point::default());
            }
            // Fit changes every code row from analytic to measured height (or
            // back), including virtual rows outside the current viewport.
            self.list.remeasure();
            if self.pinned {
                self.wake_spring();
            }
            if self.own_turn.is_some() {
                self.own_turn_kick = true;
            }
        }
        let mut content_width = crate::settings::transcript_width(cx);
        if self.coordinator_face(cx).is_some() {
            content_width = content_width.min(INTERN_CONVERSATION_WIDTH);
        }
        let split_diffs = crate::settings::split_diffs(cx);
        if self.content_width != content_width || self.split_diffs != split_diffs {
            self.content_width = content_width;
            self.split_diffs = split_diffs;
            // The outer list viewport may not resize when only max-width
            // changes. Invalidate virtual row heights explicitly, retaining
            // their anchors and all live animation/provenance state.
            self.list.remeasure();
            if self.pinned {
                self.wake_spring();
            }
            if self.own_turn.is_some() {
                self.own_turn_kick = true;
            }
        }
        let typography_generation = crate::typography::generation(cx);
        if self.typography_generation != typography_generation {
            self.typography_generation = typography_generation;
            // `refresh_windows` re-lays out visible rows, but ListState keeps
            // measured heights for virtualized rows outside the viewport.
            // Mark every row unmeasured while retaining height hints and a
            // proportional scroll anchor; GPUI will refresh each measurement
            // as the row enters its layout range.
            self.list.remeasure();
        }
        // Release gpui-side decoded copies of any images the attachment LRU
        // evicted since the last frame (no-op when nothing was evicted).
        crate::attachments::flush_evicted(Some(window), cx);
        // Diagram requests are scoped to paint passes; rasters follow the
        // reading column and display density (a no-op while both hold).
        let released_diagrams = {
            let mut diagrams = self.diagrams.borrow_mut();
            let mut released = diagrams.begin_frame(crate::theme::style_generation());
            let list_width = f32::from(self.list.viewport_bounds().size.width);
            let column = if list_width > 0.0 {
                self.content_width.min(list_width.max(1.0))
            } else {
                self.content_width
            };
            released.extend(diagrams.set_view((column.max(1.0), 480.0), window.scale_factor()));
            released
        };
        if !released_diagrams.is_empty() {
            crate::image_media::release_media(released_diagrams, cx);
        }
        // Own-turn driver: measurements are only authoritative after layout,
        // so reservation sizing, the send glide, and the outgrown-handoff
        // each advance at most once per requested frame. Scheduled on every
        // frame while an anchor is live (not just on kicks) so viewport
        // resizes and streaming growth re-derive the reservation; the step
        // only notifies on change, so a settled hold schedules no next frame.
        if !self.route_exit_pending(cx)
            && (self.own_turn.is_some() || self.own_turn_kick)
            && !self.own_turn_scheduled
        {
            self.own_turn_scheduled = true;
            let entity = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                entity
                    .update(cx, |this: &mut Transcript, cx| {
                        this.own_turn_scheduled = false;
                        this.step_own_turn(cx);
                    })
                    .ok();
            });
        }
        // Spring driver: one on_next_frame callback at a time; each tick
        // notifies, which re-enters render and schedules the next frame until
        // the spring parks. Reduced motion never schedules (sync snaps).
        if !self.route_exit_pending(cx)
            && self.pinned
            && !motion::reduced_motion(cx)
            && !self.spring_scheduled
            && self.spring_should_run()
        {
            self.spring_scheduled = true;
            let entity = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                entity
                    .update(cx, |this: &mut Transcript, cx| {
                        this.spring_scheduled = false;
                        this.step_spring(cx);
                    })
                    .ok();
            });
        }
        // Programmatic `scroll_to` does not invoke the list's user-scroll
        // handler. Refresh distance-derived state once layout has measured the
        // replay, guarded so a stale A callback cannot mutate B (or a newer A).
        if self.viewport_finalize_pending && !self.viewport_finalize_scheduled {
            self.viewport_finalize_scheduled = true;
            let token = ViewportFinalizeToken {
                generation: self.viewport_generation,
                layout_revision: self.viewport_layout_revision,
            };
            let entity = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                entity
                    .update(cx, |this: &mut Transcript, cx| {
                        this.viewport_finalize_scheduled = false;
                        if !token.still_current(this.viewport_generation) {
                            if this.viewport_finalize_pending {
                                cx.notify();
                            }
                            return;
                        }
                        let distance = this.distance_from_bottom();
                        this.last_scroll_distance = distance;
                        this.show_jump_button = jump_visibility(this.show_jump_button, distance)
                            && !this.pinned
                            && !this.own_turn.as_ref().is_some_and(|turn| turn.held);
                        if token.layout_settled(this.viewport_layout_revision) {
                            this.viewport_finalize_pending = false;
                        }
                        cx.notify();
                    })
                    .ok();
            });
        }
        // A long-message collapse near the bottom owns the viewport for the
        // duration of its height tween. Advance the matching upward scroll once
        // per frame so the bubble stays visible instead of shrinking above the
        // fixed viewport while the bottom content remains on screen.
        if self.user_collapse_scroll.is_some() && !self.user_collapse_scroll_scheduled {
            self.user_collapse_scroll_scheduled = true;
            let entity = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                entity
                    .update(cx, |this: &mut Transcript, cx| {
                        this.user_collapse_scroll_scheduled = false;
                        this.step_user_collapse_scroll(cx);
                    })
                    .ok();
            });
        }
        let rail = self.render_rail(cx);
        // The shell positions the scroll-to-bottom pill above the composer.
        self.update_runway_minimum(cx);
        let list_el = crate::overscroll::overscroll(
            "transcript-overscroll",
            crate::overscroll::OverscrollSource::List(self.list.clone()),
            list(self.list.clone(), cx.processor(Self::render_row))
                .size_full()
                .with_sizing_behavior(gpui::ListSizingBehavior::Auto),
        );
        let content: AnyElement = if self.doc_override.is_some() {
            // An override instance fades its list's top edge only (nothing
            // overlays the pane's bottom), gated on real overflow so a short
            // top-anchored transcript shows no fade. Gated here rather than at paint via
            // a ScrollHandle (the list isn't one); scrolls re-render this
            // entity, so the flag can't go stale.
            let scrolled_under_top = {
                let max = f32::from(self.list.max_offset_for_scrollbar().y);
                max - self.distance_from_bottom() > 1.0
            };
            crate::edge_fade::edge_faded(
                Theme::TRANSCRIPT_FADE_BAND,
                scrolled_under_top,
                false,
                list_el,
            )
            .into_any_element()
        } else {
            list_el.into_any_element()
        };
        // The working line rides in the last row; a conversation with no
        // rows yet (one whose agent is starting) shows it on its own, where
        // its first row will be, under the label that heads that row. It
        // fades in, so a new Intern's chat opens calm and fills in.
        let empty_trailer = self
            .row_model
            .rows()
            .is_empty()
            .then(|| self.render_working_trailer(cx))
            .flatten()
            .map(|trailer| {
                let label = self.intern_opening_label(cx);
                motion::fade_quick(
                    "empty-working-line",
                    div().flex().flex_col().children(label).child(trailer),
                )
            })
            .map(|trailer| {
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(self.bottom_clearance
                        + Theme::TRANSCRIPT_FADE_BAND
                        + 8.0))
                    .flex()
                    .justify_center()
                    .px(px(48.0))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(self.content_width))
                            .min_w_0()
                            .child(trailer),
                    )
            });
        let content = div()
            .relative()
            .size_full()
            .child(content)
            .children(empty_trailer)
            .child(rail);
        let content = if self.under_titlebar {
            // Fade scrolling content, leaving find and other overlays in the
            // normal paint tree so clipping, native input and stacking survive.
            let mut fade = crate::edge_fade::edge_faded(
                Theme::TRANSCRIPT_FADE_BAND,
                true,
                self.chrome_fade_bottom.is_some(),
                content,
            )
            .inset_top(Theme::SESSION_TITLEBAR_HEIGHT);
            if let Some(band) = self.chrome_fade_bottom {
                fade = fade.band_bottom(band);
            }
            fade.into_any_element()
        } else {
            content.into_any_element()
        };
        let root = div()
            .key_context("TranscriptSelection")
            .track_focus(&self.selection_focus)
            .on_action(|_: &crate::composer::Copy, _, cx| {
                if let Some(text) = crate::markdown::selection::selected_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            })
            .relative()
            .size_full()
            .min_h_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(Self::on_selection_mouse_down),
            )
            .on_mouse_move(cx.listener(Self::on_selection_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_selection_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_selection_mouse_up))
            // FIRST child ⇒ paints first: clears this transcript's slice of the
            // frame's markdown text-selection registry before any row's text
            // elements re-register (document paint order = selection order;
            // see markdown/render.rs). Keyed by entity so a side chat or
            // subagent tab painted in the same frame can't wipe it.
            .child(crate::markdown::render::selection_frame_reset_for(
                cx.entity_id().as_u64(),
            ))
            .child(content);
        let root = root.children(self.render_selection_annotation(cx));
        let root = root.children(self.render_find_bar(cx));
        let root = root.children(self.render_image_menu(cx));
        let root = root.children(
            (!self.embedded_pages_hidden)
                .then(|| self.mcp_apps.render_full_screen(window, cx))
                .flatten(),
        );
        // Full-size viewer for a clicked user-bubble thumbnail
        // (AttachmentPreviewDialog: bare lightbox, click closes).
        if !self.attachment_gallery.is_empty() {
            self.resolve_gallery(window, cx);
        }
        if let Some(preview) = self.attachment_preview.clone() {
            let weak = cx.weak_entity();
            // A diagram's enlarged raster is framed by its natural size.
            let natural_size = self
                .diagram_zoom
                .as_ref()
                .map(|source| size(px(source.width), px(source.height)));
            // Only the gallery's current image steps; any other preview
            // opened since stands alone.
            let in_gallery = self.attachment_gallery.iter().any(|entry| {
                entry
                    .preview
                    .as_ref()
                    .is_some_and(|item| Arc::ptr_eq(&item.image, &preview.image))
            });
            let nav = if let Some(pdf) = &self.sent_pdf {
                let step = weak.clone();
                Some(crate::attachments::LightboxNav {
                    index: pdf.index,
                    count: pdf.pages,
                    thumbs: Vec::new(),
                    swipe: self.gallery_swipe.clone(),
                    on_step: Rc::new(move |delta, _, cx| {
                        let _ = step.update(cx, |this, cx| this.step_sent_pdf(delta, cx));
                    }),
                })
            } else {
                in_gallery.then(|| {
                    let step = weak.clone();
                    crate::attachments::LightboxNav {
                        index: self.attachment_gallery_index,
                        count: self.attachment_gallery.len(),
                        thumbs: (0..self.attachment_gallery.len())
                            .map(|ix| {
                                let entry = &self.attachment_gallery[ix];
                                if let Some((devices, path)) = &entry.source
                                    && let [device] = devices.as_slice()
                                    && let Some(crate::tool_images::Thumb::Ready { image, .. }) =
                                        self.tool_images.cached(&crate::tool_images::ImageKey {
                                            device: device.clone(),
                                            path: path.clone(),
                                        })
                                {
                                    return Some(gpui::ImageSource::Render(image));
                                }
                                let source = entry.preview.as_ref()?.image.clone();
                                self.strip_image(&source, cx)
                            })
                            .collect(),
                        swipe: self.gallery_swipe.clone(),
                        on_step: Rc::new(move |delta, window, cx| {
                            step.update(cx, |this, cx| this.step_gallery(delta, window, cx))
                                .ok();
                        }),
                    }
                })
            };
            return root.child(crate::attachments::lightbox_gallery(
                window,
                &preview,
                &self.attachment_preview_focus,
                natural_size,
                nav,
                self.sent_pdf.is_some() || self.sent_pdf_opening,
                move |window, cx| {
                    if let Ok(focus) = weak.update(cx, |this, cx| {
                        this.close_diagram_zoom(cx);
                        this.attachment_preview = None;
                        this.dismiss_sent_pdf();
                        this.attachment_gallery.clear();
                        cx.notify();
                        this.attachment_preview_return_focus.take()
                    }) && let Some(focus) = focus
                    {
                        window.focus(&focus, cx);
                    }
                },
                cx,
            ));
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use zuse_doc::MessagePart;

    /// Owner, 2026-12-21: a finished cloud thread's report showed in the
    /// Intern's chat as a bubble, "Sent by Context: Legion repo (…)" over
    /// its status, turn, delivery and reply ids. It reads as one notice line
    /// named as the Intern's lists name the thread, opening it when the
    /// Intern knows it; nothing of the report's envelope shows.
    #[test]
    fn a_threads_report_shows_as_one_notice_line_never_its_envelope() {
        use zuse_protocol::presentation::intern_message::{InternSender, ReportOutcome, parse};
        let mut state = crate::state::AppState::default();
        let intern: zuse_protocol::interns::Intern = serde_json::from_value(serde_json::json!({
            "id": "wiz", "revision": 1,
            "config": {"name": "Wiz 2.0", "purpose": "", "homeDeviceId": "", "workerDeviceId": "",
                "repositories": [], "coordinatorModel": {"harness": "codex", "model": null},
                "maxConcurrentWorkers": 4, "maxFollowups": 3},
            "status": "active", "coordinatorChatId": "zapper-wiz-0",
            "previousCoordinatorChats": [], "decisions": [], "issues": [],
            "workers": [{"chatId": "zapper-worker-1", "deviceId": "", "spaceId": "",
                "followups": 0, "objective": "Journey copy for onboarding"}]
        }))
        .unwrap();
        state.interns = vec![intern];
        let report = zuse_protocol::presentation::intern_message::from_sender(
            &InternSender {
                intern_id: "wiz".into(),
                chat_id: "zapper-worker-1".into(),
                name: "Context: Legion repo (staging)".into(),
                avatar: None,
                activity: true,
                person: None,
            },
            "Status: completed\nTurn: launch:workspace_e004\nDelivery: journey-copy-delegate-2\nReply: b458d1f4\nThe thread finished a turn on its own computer.",
        );
        let (sender, body) = parse(&report).unwrap();
        let shown = thread_report(&state, &sender, body);
        assert_eq!(
            shown,
            ThreadReport {
                name: "Journey copy for onboarding".into(),
                outcome: ReportOutcome::Finished,
                updates: 1,
                thread: Some("zapper-worker-1".into()),
            }
        );
        // A thread its Intern does not list (yet): its sender's name, with
        // nothing to open.
        let mut unknown = sender.clone();
        unknown.chat_id = "elsewhere".into();
        unknown.name = "[Delegated by cloud workspace w1 session s1]\nAudit".into();
        let shown = thread_report(&state, &unknown, "Status: waiting-input");
        assert_eq!(shown.outcome, ReportOutcome::NeedsYou);
        assert_eq!(shown.thread, None);
        assert!(!shown.name.contains("Delegated"), "{}", shown.name);
    }

    #[test]
    fn intern_reply_keeps_one_quote_and_the_user_message() {
        use crate::context_items::{extract_badges, upsert, with_contexts};
        let mut draft = vec![intern_reply_context("old quote")];
        let text = "A long answer with **markdown** and line breaks.\nKeep this part too. 🎉";
        upsert(&mut draft, intern_reply_context(text));
        assert_eq!(draft.len(), 1);
        assert!(draft[0].label.ends_with("…”"));
        assert!(draft[0].label.contains("with markdown and"));
        assert!(!draft[0].label.contains("**"));
        let prompt = with_contexts("Which part?", &draft);
        let (message, badges) = extract_badges(&prompt).unwrap();
        assert_eq!(message, "Which part?");
        assert_eq!(badges[0].markdown.as_deref(), Some(text));
    }

    // ---- streaming parse wiring (the transcript side, not the parser) ----

    // ---- stick-to-bottom spring ----

    pub(super) fn assistant(
        id: &str,
        status: MessageStatus,
        parts: Vec<MessagePart>,
    ) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role: MessageRole::Assistant,
            parts,
            created_at: 0,
            device_id: "dev".into(),
            status: Some(status),
            continuation_of: None,
            duration_ms: None,
        }
    }

    pub(super) fn text_part(id: &str, text: &str) -> MessagePart {
        MessagePart::Text {
            id: id.into(),
            text: text.into(),
        }
    }

    /// A cloud chat's state as its conversation view builds it: the engine
    /// runs on the computer and reports the computer's device id.
    pub(super) fn cloud_chat_state(
        cx: &mut gpui::TestAppContext,
        device: &str,
    ) -> Entity<AppState> {
        let chat: zuse_protocol::Chat = serde_json::from_value(serde_json::json!({
            "id": "cloud-chat",
            "deviceId": device,
            "title": null,
            "archived": false,
            "cwd": "/home/zuse/workspace",
            "branch": null,
            "checkoutId": null,
            "config": null,
            "lastMessagePreview": null,
            "lastMessageAt": null,
            "createdAt": "2026-11-23T11:00:00Z",
        }))
        .unwrap();
        let device = device.to_owned();
        cx.new(|_| {
            let mut state = AppState::new();
            state.hosted_on_cloud_computer = true;
            state.local_device_id = Some(device);
            state.selected_chat = Some("cloud-chat".into());
            state.apply_chats(vec![chat]);
            state
        })
    }

    fn recording_link_handler(
        transcript: &Entity<Transcript>,
        cx: &mut gpui::VisualTestContext,
    ) -> Rc<RefCell<Vec<String>>> {
        let forwarded: Rc<RefCell<Vec<String>>> = Rc::default();
        let recorded = forwarded.clone();
        transcript.update(cx, |transcript, _| {
            transcript.set_workspace_link_handler(render::LinkUi {
                source_session: Some("cloud-chat".into()),
                source_local: false,
                file_roots: None,
                handler: Rc::new(move |activation, _, _| {
                    recorded
                        .borrow_mut()
                        .push(activation.target.original.clone());
                    render::LinkOutcome::Internal
                }),
            })
        });
        forwarded
    }

    fn click_transcript_link(
        transcript: &Entity<Transcript>,
        target: &str,
        cx: &mut gpui::VisualTestContext,
    ) {
        // A rendered link's click runs outside the transcript's own update.
        let ui = transcript
            .update(cx, |transcript, cx| transcript.link_ui(cx))
            .expect("the chat has a link handler");
        cx.update(|window, cx| {
            render::activate_link(
                render::LinkTarget::new("label", target),
                render::LinkAction::Primary,
                Some(&ui),
                window,
                cx,
            );
        });
    }

    #[gpui::test]
    fn visible_history_loads_while_pinned_and_deduplicates_requests(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(Default::default(), dir.path(), cx);
        });
        let state = cloud_chat_state(cx, "history-host");
        state.update(cx, |state, _| {
            state.apply_transcript(vec![assistant(
                "latest",
                MessageStatus::Complete,
                vec![text_part("body", "Latest message")],
            )])
        });
        let view = cx.new(|cx| Transcript::new(state.clone(), cx));
        let requests = Rc::new(RefCell::new(0));
        let received = requests.clone();
        let _observer = cx.new(|cx| {
            cx.subscribe(&view, move |_: &mut (), _, event, _| {
                if matches!(event, TranscriptEvent::LoadEarlierHistory) {
                    *received.borrow_mut() += 1;
                }
            })
            .detach();
        });
        view.update(cx, |view, cx| {
            view.set_saved_history(Some(false), cx);
            assert!(view.pinned);
            let first = view
                .history_loader
                .clone()
                .expect("loader belongs to the first message");
            assert_eq!(
                Some(&first),
                view.row_model.rows().first().map(|row| &row.id)
            );
            drop(view.render_history_loader(&first, &Theme::dark(), cx));
            assert!(
                view.history_auto_from.is_some(),
                "a visible history strip must load even while pinned to the bottom"
            );
        });
        cx.run_until_parked();
        assert_eq!(*requests.borrow(), 1);
        view.update(cx, |view, cx| {
            view.pinned = false; // Scrolling must not duplicate the pending request.
            let first = view.history_loader.clone().unwrap();
            drop(view.render_history_loader(&first, &Theme::dark(), cx));
        });
        cx.run_until_parked();
        assert_eq!(*requests.borrow(), 1);
        view.update(cx, |view, cx| {
            let first = view.history_loader.clone().unwrap();
            drop(view.render_history_loader(&first, &Theme::dark(), cx));
            view.set_saved_history(None, cx);
            assert!(
                view.history_loader.is_none(),
                "exhausted history removes the loader"
            );
        });
        cx.run_until_parked();
        assert_eq!(
            *requests.borrow(),
            1,
            "repainting the same first message must not page twice"
        );
    }

    #[test]
    fn an_outside_request_to_a_intern_shows_its_channel_not_its_ids() {
        let rows = |service, id: &str, channel_name| {
            let request = zuse_protocol::slack::InternRequest {
                service,
                author: "Ada Park",
                team: "T1",
                channel: "C1",
                channel_name,
                thread: "1.2",
                text: "is it up?",
                between_people: Some("@Sam: @Ada is it up?"),
            };
            let entry: SessionMessageEntry = serde_json::from_value(serde_json::json!({
                "id": id, "role": "user", "createdAt": 1, "deviceId": "d",
                "parts": [{"id": "t0", "kind": "text", "text": request.prompt()}]
            }))
            .unwrap();
            let rows = rows_for_entry(&entry, false, false, &mut |_, text| {
                Arc::new(parse_full(text))
            });
            let RowKind::User { text, origin, .. } = &rows[0].kind else {
                panic!("a user row")
            };
            (
                text.to_string(),
                origin.as_ref().map(|(_, place)| place.to_string()),
            )
        };
        use zuse_protocol::slack::Service::{Discord, Slack};
        let id = "cloud-slack-1-message";
        assert_eq!(
            rows(Slack, id, Some("web")),
            ("is it up?".into(), Some("#web in Slack".into()))
        );
        assert_eq!(
            rows(Slack, id, None),
            ("is it up?".into(), Some("Slack".into()))
        );
        assert_eq!(
            rows(Discord, id, Some("web")),
            ("is it up?".into(), Some("#web in Discord".into()))
        );
        // Someone pasting such a line keeps every word of it.
        let (typed, slack) = rows(Slack, "typed", None);
        assert!(typed.contains("thread 1.2") && slack.is_none());
    }

    /// "Delegated to a thread" in a cloud Intern's chat, from what its
    /// computer kept of the call. A click asks to open the thread beside the
    /// chat, as the bar does. A line from before the thread's id was kept is
    /// plain text.
    #[gpui::test]
    fn a_delegated_line_in_a_cloud_interns_chat_opens_its_thread(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(Default::default(), dir.path(), cx);
        });
        let kept = zuse_model::sanitize_tool_call(&ToolCall::Mcp {
            server: "zuse".into(),
            tool: "intern_command".into(),
            input: Some(
                serde_json::json!({"commandId": "1", "action": {"type": "delegate",
                "worker": {"chatId": "intern-worker-1", "objective": "Keyword research"}}}),
            ),
        });
        let before = ToolCall::Mcp {
            server: "zuse".into(),
            tool: "zapper_command".into(),
            input: Some(serde_json::json!({"action": {"type": "delegate"}})),
        };
        let state = cloud_chat_state(cx, "intern-host");
        state.update(cx, |state, _| {
            state.interns = vec![
                serde_json::from_value(serde_json::json!({
                    "id":"seo","revision":1,"status":"active",
                    "config":{"name":"seo agent","purpose":"","homeDeviceId":"intern-host",
                    "repositories":[],"coordinatorModel":{"harness":"mock"},
                    "workerDeviceId":"intern-host","maxConcurrentWorkers":1,"maxFollowups":1},
                    "coordinatorChatId":"cloud-chat","previousCoordinatorChats":[],
                    "workers":[{"chatId":"intern-worker-1","deviceId":"","spaceId":"",
                        "objective":"Keyword research","followups":0}],"decisions":[]
                }))
                .unwrap(),
            ];
        });
        let (view, cx) = cx.add_window_view(|_, cx| Transcript::new(state.clone(), cx));
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opened.clone();
        let _events = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &TranscriptEvent, _| {
                if let TranscriptEvent::OpenInternThread { thread, title } = event {
                    seen.borrow_mut().push((thread.clone(), title.clone()));
                }
            })
        });
        cx.simulate_resize(gpui::size(px(900.), px(800.)));
        let research = ("intern-worker-1".to_owned(), "Keyword research".to_owned());
        for (id, delegated, opens) in [("old", before, vec![]), ("new", kept, vec![research])] {
            let mut part = tool_part(id, "pwd");
            if let MessagePart::Tool { call, .. } = &mut part {
                *call = delegated;
            }
            state.update(cx, |state, cx| {
                state.apply_transcript(vec![assistant(id, MessageStatus::Complete, vec![part])]);
                cx.notify();
            });
            cx.run_until_parked();
            let line = cx
                .debug_bounds("intern-outcome")
                .expect("the line is on screen");
            cx.simulate_click(line.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            assert_eq!(*opened.borrow(), opens, "{id}");
        }
    }

    /// An Intern's `intern_automation` save shows as one "Created automation"
    /// row with the automation's name and Off, read from the tool's result,
    /// and clicking it asks to open that automation. (ZAP-21)
    #[gpui::test]
    fn a_saved_automation_row_names_it_and_opens_it(cx: &mut gpui::TestAppContext) {
        use zuse_protocol::AgentEvent;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(Default::default(), dir.path(), cx);
        });
        let state = cloud_chat_state(cx, "intern-host");
        let mut parts = Vec::new();
        for event in [
            AgentEvent::ToolCall {
                id: "save".into(),
                call: ToolCall::Mcp {
                    server: "zuse".into(),
                    tool: "intern_automation".into(),
                    input: Some(serde_json::json!({"internId": "seo", "action": "save",
                        "automation": {"name": "Hourly SEO check", "prompt": "Check rankings",
                            "triggers": [{"_tag": "schedule", "cron": "0 * * * *"}]}})),
                },
            },
            AgentEvent::ToolResult {
                id: "save".into(),
                is_error: false,
                output: Some(
                    serde_json::json!({"id": "auto-1", "revision": 1, "needsApproval": true,
                        "config": {"name": "Hourly SEO check", "enabled": false}})
                    .to_string(),
                ),
                diff: None,
            },
        ] {
            zuse_doc::fold_event_into_parts(&mut parts, &event);
        }
        parts.push(text_part("said", "Hourly automation created."));
        state.update(cx, |state, _| {
            state.interns = vec![
                serde_json::from_value(serde_json::json!({
                    "id":"seo","revision":1,"status":"active",
                    "config":{"name":"seo","purpose":"","homeDeviceId":"intern-host",
                        "repositories":[],"coordinatorModel":{"harness":"mock"},
                        "workerDeviceId":"intern-host","maxConcurrentWorkers":1,"maxFollowups":1},
                    "coordinatorChatId":"cloud-chat","previousCoordinatorChats":[],
                    "workers":[],"decisions":[]
                }))
                .unwrap(),
            ];
            state.apply_transcript(vec![assistant("answer", MessageStatus::Complete, parts)]);
        });
        let (view, cx) = cx.add_window_view(|_, cx| Transcript::new(state.clone(), cx));
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let seen = opened.clone();
        let _events = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &TranscriptEvent, _| {
                if let TranscriptEvent::OpenInternAutomation { automation_id } = event {
                    seen.borrow_mut().push(automation_id.clone());
                }
            })
        });
        cx.simulate_resize(gpui::size(px(900.), px(800.)));
        cx.run_until_parked();
        let saved: Vec<_> = view.read_with(cx, |view, _| {
            view.rows()
                .iter()
                .filter_map(|row| match &row.kind {
                    RowKind::AutomationSaved { id, name, enabled } => {
                        Some((id.to_string(), name.to_string(), *enabled))
                    }
                    _ => None,
                })
                .collect()
        });
        assert_eq!(
            saved,
            [("auto-1".to_owned(), "Hourly SEO check".to_owned(), false)]
        );
        let marker = cx
            .debug_bounds("intern-automation-marker")
            .expect("the row is on screen");
        assert!(cx.debug_bounds("intern-automation-marker-name").is_some());
        assert!(cx.debug_bounds("intern-automation-marker-off").is_some());
        cx.simulate_click(marker.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(*opened.borrow(), ["auto-1".to_owned()]);
    }

    /// A message whose settings the chat did not take has one quiet line
    /// under it, and no other message has. It comes with the record, after
    /// the message is drawn, and makes room for itself.
    #[gpui::test]
    fn a_message_that_ran_on_the_chats_settings_says_so_under_it(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(Default::default(), dir.path(), cx);
        });
        let state = cloud_chat_state(cx, "computer");
        let sent = |id: &str| -> SessionMessageEntry {
            let mut entry = assistant(id, MessageStatus::Complete, vec![text_part("t", id)]);
            entry.role = MessageRole::User;
            entry
        };
        state.update(cx, |state, _| {
            state.apply_transcript(vec![sent("first"), sent("second")])
        });
        let (_, cx) = cx.add_window_view(|_, cx| Transcript::new(state.clone(), cx));
        cx.simulate_resize(gpui::size(px(900.), px(700.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("settings-kept").is_none());
        let gap = |cx: &mut gpui::VisualTestContext| {
            let first = cx.debug_bounds("user-message-first").expect("the first");
            let second = cx.debug_bounds("user-message-second").expect("the second");
            (first.bottom(), second.top())
        };
        let (bottom, top) = gap(cx);
        let plain = top - bottom;
        let mut say = |kept: &[&str], cx: &mut gpui::VisualTestContext| {
            state.update(cx, |state, cx| {
                let note = crate::state::MessageNote {
                    settings_kept: true,
                    failed: None,
                };
                let notes = kept.iter().map(|id| ((*id).to_owned(), note.clone()));
                state.message_notes = notes.collect();
                cx.notify();
            });
            cx.run_until_parked();
        };
        say(&["first"], cx);
        let line = cx.debug_bounds("settings-kept").expect("the line");
        let (bottom, top) = gap(cx);
        assert!(line.top() >= bottom && line.bottom() <= top, "{line:?}");
        assert_eq!(top - bottom, plain + line.size.height);
        say(&[], cx);
        let (bottom, top) = gap(cx);
        assert_eq!(top - bottom, plain);
    }

    /// A worker thread's first message: its headers are for its agent. The
    /// task is all a person reads, copies or finds in the rail.
    #[gpui::test]
    fn a_delegated_task_shows_without_its_headers(cx: &mut gpui::TestAppContext) {
        use zuse_protocol::presentation::{intern_message, intern_threads};
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(Default::default(), dir.path(), cx);
        });
        let sender = intern_message::InternSender {
            intern_id: "seo".into(),
            chat_id: "intern-seo-0".into(),
            name: "seo agent".into(),
            avatar: None,
            activity: false,
            person: None,
        };
        let from_intern = intern_message::from_sender(&sender, "Audit the sitemap");
        for (message, by) in [
            (from_intern.as_str(), Some("seo agent")),
            ("Audit the sitemap", None),
        ] {
            let stored = intern_threads::delegated_prompt("workspace_1", "s1", message);
            let state = cloud_chat_state(cx, "computer");
            let mut task = assistant(
                "task",
                MessageStatus::Complete,
                vec![text_part("t", &stored)],
            );
            task.role = MessageRole::User;
            state.update(cx, |state, _| state.apply_transcript(vec![task]));
            let (view, cx) = cx.add_window_view(|_, cx| Transcript::new(state.clone(), cx));
            cx.simulate_resize(gpui::size(px(900.), px(700.)));
            cx.run_until_parked();
            view.read_with(cx, |view, _| {
                let row = view
                    .row_model
                    .rows()
                    .iter()
                    .find(|row| row.entry_id.as_ref() == "task")
                    .expect("the task");
                let RowKind::User {
                    text,
                    sender,
                    full_prompt,
                    ..
                } = &row.kind
                else {
                    panic!("a user row")
                };
                assert_eq!(text.as_ref(), "Audit the sitemap");
                assert_eq!(sender.as_ref().map(|it| it.name.as_str()), by);
                assert_eq!(row.copy_text.as_deref(), Some("Audit the sitemap"));
                assert!(full_prompt.is_none());
            });
            assert_eq!(crate::rail::rail_prompt_label(&stored), "Audit the sitemap");
        }
    }

    /// The saved history of a sleeping computer names a sent picture by where
    /// that computer keeps it: the row shows the copy kept here, and only
    /// another message's picture waits for the computer.
    #[gpui::test]
    fn a_sent_picture_shows_while_its_computer_is_away(cx: &mut gpui::TestAppContext) {
        use crate::attachments::{AttachmentSnapshot, keep_sent, stage_png_bytes};
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(Default::default(), dir.path(), cx);
        });
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(5, 7)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let file = stage_png_bytes("away.png".into(), png.into_inner());
        keep_sent("sent-while-away", &[file]);
        let path = |id: &str| format!("/data/cloud-assets/{id}/away.png");
        let state = cloud_chat_state(cx, "computer");
        let rows = ["sent-while-away", "from-another-device"].map(|id| {
            let text = crate::attachments::with_attachments("Look", &[path(id)]);
            let mut entry = assistant(id, MessageStatus::Complete, vec![text_part("t", &text)]);
            entry.role = MessageRole::User;
            entry
        });
        state.update(cx, |state, _| state.apply_transcript(rows.to_vec()));
        let (view, cx) = cx.add_window_view(|_, cx| Transcript::new(state.clone(), cx));
        cx.simulate_resize(gpui::size(px(900.), px(700.)));
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            assert!(view.state.read(cx).engine().is_none());
            let devices = view.attachment_device_ids(cx);
            let mut loaded = |id: &str| {
                let state = view.attachment_state(&devices, &path(id), None, cx);
                matches!(state, AttachmentSnapshot::Loaded(_))
            };
            assert!(loaded("sent-while-away"));
            assert!(!loaded("from-another-device"));
        });
    }

    /// An older message that ended badly says so under itself, and Retry
    /// there names that message.
    #[gpui::test]
    fn an_older_failed_message_has_its_retry_under_it(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(Default::default(), dir.path(), cx);
        });
        let state = cloud_chat_state(cx, "computer");
        let sent = |id: &str| -> SessionMessageEntry {
            let mut entry = assistant(id, MessageStatus::Complete, vec![text_part("t", id)]);
            entry.role = MessageRole::User;
            entry
        };
        state.update(cx, |state, _| {
            state.apply_transcript(vec![sent("first"), sent("second")]);
            state.message_notes.insert(
                "first".into(),
                crate::state::MessageNote {
                    settings_kept: false,
                    failed: Some(crate::state::FailedNote {
                        said: "The turn failed.".into(),
                        can_retry: true,
                        open: true,
                    }),
                },
            );
        });
        let (view, cx) = cx.add_window_view(|_, cx| Transcript::new(state.clone(), cx));
        let retried = Rc::new(RefCell::new(Vec::new()));
        cx.update(|_, cx| {
            let retried = retried.clone();
            cx.subscribe(&view, move |_, event, _| {
                let (act, id) = match event {
                    TranscriptEvent::RetryMessage(id) => ("retry", id),
                    TranscriptEvent::DismissMessage(id) => ("dismiss", id),
                    TranscriptEvent::DiagnoseMessage(id) => ("diagnose", id),
                    _ => return,
                };
                retried.borrow_mut().push(format!("{act} {id}"));
            })
            .detach();
        });
        cx.simulate_resize(gpui::size(px(900.), px(700.)));
        cx.run_until_parked();
        let note = cx.debug_bounds("message-failed-first").expect("the note");
        let first = cx.debug_bounds("user-message-first").expect("the first");
        let second = cx.debug_bounds("user-message-second").expect("the second");
        assert!(note.top() >= first.bottom() && note.bottom() <= second.top());
        assert!(cx.debug_bounds("message-failed-second").is_none());
        for button in ["retry-message", "dismiss-message", "diagnose-message"] {
            let button = cx.debug_bounds(button).expect("the button");
            cx.simulate_click(button.center(), gpui::Modifiers::default());
            cx.run_until_parked();
        }
        assert_eq!(
            *retried.borrow(),
            ["retry first", "dismiss first", "diagnose first"]
        );
    }

    /// Steering a queued message ends the running reply, so every one of its
    /// rows changes in the frame the message arrives. The view starts from
    /// where the reader was, not from the top of the chat.
    #[gpui::test]
    fn steering_a_queued_message_keeps_the_view_near_the_end(cx: &mut gpui::TestAppContext) {
        for authored_here in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            cx.update(|cx| {
                gpui_base::init(cx);
                cx.set_global(Theme::dark());
                crate::settings::init(Default::default(), dir.path(), cx);
            });
            let state = cloud_chat_state(cx, "computer");
            let user = |id: &str| {
                let mut entry = assistant(id, MessageStatus::Complete, vec![text_part("t", id)]);
                entry.role = MessageRole::User;
                entry
            };
            let body = (0..80)
                .map(|ix| format!("Paragraph {ix} of a long reply."))
                .collect::<Vec<_>>()
                .join("\n\n");
            let reply = |status| assistant("reply", status, vec![text_part("body", &body)]);
            state.update(cx, |state, _| {
                state.apply_transcript(vec![user("first"), reply(MessageStatus::Streaming)])
            });
            let (view, cx) = cx.add_window_view(|_, cx| Transcript::new(state.clone(), cx));
            cx.simulate_resize(gpui::size(px(900.), px(700.)));
            cx.run_until_parked();
            let before = view.update(cx, |view, cx| {
                assert!(view.pinned && view.is_glued());
                if authored_here {
                    view.on_own_queued_send("cloud-chat".into(), "steered".into(), cx);
                }
                view.row_model.rows().len()
            });
            assert!(before > 60, "the reply spans many rows: {before}");

            state.update(cx, |state, cx| {
                state.apply_transcript(vec![
                    user("first"),
                    reply(MessageStatus::Complete),
                    user("steered"),
                ]);
                cx.notify();
            });
            view.read_with(cx, |view, _| {
                assert_eq!(view.own_turn.is_some(), authored_here);
                let top = view.list.logical_scroll_top().item_ix;
                assert!(top + 30 > before, "jumped to row {top} of {before}");
            });
        }
    }

    #[gpui::test]
    fn a_long_intern_reply_is_one_unbroken_bubble(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(Default::default(), dir.path(), cx);
        });
        let state = cloud_chat_state(cx, "intern-host");
        state.update(cx, |state, _| {
            state.interns = vec![
                serde_json::from_value(serde_json::json!({
                    "id":"seo","revision":1,"status":"active",
                    "config":{"name":"seo","purpose":"","homeDeviceId":"intern-host",
                        "repositories":[],"coordinatorModel":{"harness":"mock"},
                        "workerDeviceId":"intern-host","maxConcurrentWorkers":1,"maxFollowups":1},
                    "coordinatorChatId":"cloud-chat","previousCoordinatorChats":[],
                    "workers":[],"decisions":[]
                }))
                .unwrap(),
            ];
            let long = "The pages already have titles, sitemaps and structured data. ".repeat(6);
            state.apply_transcript(vec![assistant(
                "answer",
                MessageStatus::Complete,
                vec![text_part(
                    "body",
                    &format!(
                        "Short start.\n\n{long}\n\n## Priorities\n\n### 1. Homepage\n\n{long}\n\nI would test:\n\n> A clearer title\n\n- One\n- Two\n\nSource: `page.json`"
                    ),
                )],
            )])
        });
        let (view, cx) = cx.add_window_view(|_, cx| Transcript::new(state.clone(), cx));
        cx.simulate_resize(gpui::size(px(900.), px(1400.)));
        cx.run_until_parked();
        let count = view.read_with(cx, |view, _| view.row_model.rows().len());
        assert!(count > 7, "the reply spans several rows: {count}");
        let bubbles: Vec<_> = (0..count)
            .map(|ix| {
                let selector: &'static str = format!("intern-reply-{ix}").leak();
                cx.debug_bounds(selector).expect("every row is on screen")
            })
            .collect();
        for (ix, pair) in bubbles.windows(2).enumerate() {
            let gap = f32::from(pair[1].top() - pair[0].bottom());
            assert!(gap.abs() < 0.5, "{gap}px between rows {ix} and {}", ix + 1);
            assert_eq!(pair[0].size.width, pair[1].size.width);
        }
        // The Intern is named once, over its first words.
        assert!(cx.debug_bounds("intern-name-0").is_some());
        assert!(cx.debug_bounds("intern-name-1").is_none());

        // What it said before working is a message of its own, tucked close.
        state.update(cx, |state, cx| {
            state.apply_transcript(vec![assistant(
                "answer",
                MessageStatus::Complete,
                vec![
                    text_part("before", "Reading the pages now."),
                    text_part("after", "Done.\n\nHere is what I found."),
                ],
            )]);
            cx.notify();
        });
        cx.run_until_parked();
        let bubble = |ix: usize, cx: &mut gpui::VisualTestContext| {
            let selector: &'static str = format!("intern-reply-{ix}").leak();
            cx.debug_bounds(selector).expect("every row is on screen")
        };
        let (first, second, third) = (bubble(0, cx), bubble(1, cx), bubble(2, cx));
        assert_eq!(f32::from(second.top() - first.bottom()), 4.);
        assert_eq!(second.bottom(), third.top());
        assert!(first.size.width < second.size.width);
    }

    #[gpui::test]
    fn linked_images_read_only_from_the_owning_chats_machine(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
        });
        // A chat hosted on another machine, viewed from this desktop.
        let state = cloud_chat_state(cx, "linked-far-host");
        state.update(cx, |state, _| {
            state.hosted_on_cloud_computer = false;
            state.local_device_id = Some("linked-desk".into());
        });
        let image = "/home/zuse/workspace/same-name.png";
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(8, 8)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        // This desktop happens to hold a different file at the same path.
        crate::attachments::store_loaded_for(
            &crate::attachments::AttachmentKey::new("linked-desk", image, None),
            "same-name.png".into(),
            Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                png.into_inner(),
            )),
        );
        let (transcript, cx) = cx.add_window_view(|_, cx| Transcript::new(state.clone(), cx));
        let forwarded = recording_link_handler(&transcript, cx);
        click_transcript_link(&transcript, image, cx);
        cx.run_until_parked();
        transcript.read_with(cx, |this, _| {
            assert!(
                this.attachment_preview.is_none(),
                "the desktop's same-named file never stands in for the chat's"
            );
        });
        // Unreadable here, the image goes on to a tab that reads it through
        // the chat (and says so if it cannot).
        assert_eq!(*forwarded.borrow(), [image]);

        // A relative inline image joins the chat's checkout like a link.
        transcript.update(cx, |this, cx| {
            assert_eq!(
                this.inline_image_file("artifacts/shot.png", cx),
                LinkedFile::Image {
                    path: "/home/zuse/workspace/artifacts/shot.png".into(),
                    chat: Some("cloud-chat".into()),
                }
            );
            assert_eq!(
                this.linked_file_device(Some("cloud-chat"), cx).as_deref(),
                Some("linked-far-host")
            );
        });
    }

    pub(super) fn tool_part(id: &str, command: &str) -> MessagePart {
        MessagePart::Tool {
            id: id.into(),
            call: ToolCall::Exec {
                command: command.into(),
            },
            is_error: false,
            resolved: true,
            output: None,
            diff: None,
            output_ref: None,
            output_bytes: None,
            computer_label: None,
            diff_ref: None,
            diff_stats: None,
            subagent_ref: None,
            subagent_status: None,
            subagent_tail: None,
        }
    }

    #[test]
    fn intern_progress_stays_in_the_current_turn() {
        let mut tool = tool_part("handoff", "pwd");
        if let MessagePart::Tool { call, resolved, .. } = &mut tool {
            *call = ToolCall::Mcp {
                server: "zuse".into(),
                tool: "intern_command".into(),
                input: Some(serde_json::json!({"action":{"type":"delegate"}})),
            };
            *resolved = false;
        }
        let mut entry = assistant("turn", MessageStatus::Streaming, vec![tool]);
        assert_eq!(
            intern_progress(&entry),
            Some((InternActivity::Delegate, "Starting a thread"))
        );
        entry.parts.push(text_part("reply", "I’ve handed it off."));
        assert_eq!(intern_progress(&entry), None);
        entry.parts.pop();
        entry.status = Some(MessageStatus::Complete);
        assert_eq!(intern_progress(&entry), None);
    }

    #[test]
    fn intern_motion_tracks_the_active_tool() {
        let entry = assistant(
            "run",
            MessageStatus::Streaming,
            vec![
                tool_part("read", "git status"),
                tool_part("build", "cargo test --workspace"),
            ],
        );
        let rows = rows_for_entry(&entry, false, false, &mut |_, _| unreachable!());
        let RowKind::ToolGroup { tools, .. } = &rows[0].kind else {
            panic!("expected a tool receipt")
        };
        assert_eq!(intern_activity(&tools[0]), InternActivity::Command);
        assert_eq!(intern_activity(&tools[1]), InternActivity::Build);
    }

    fn compaction_part(id: &str, resolved: bool, output: Option<&str>) -> MessagePart {
        let MessagePart::Tool {
            id,
            is_error,
            output_ref,
            output_bytes,
            diff_ref,
            diff_stats,
            subagent_ref,
            subagent_status,
            subagent_tail,
            ..
        } = tool_part(id, "")
        else {
            unreachable!()
        };
        MessagePart::Tool {
            id,
            call: ToolCall::Unknown {
                name: "Compact context".into(),
                input: None,
            },
            is_error,
            resolved,
            output: output.map(Into::into),
            diff: None,
            output_ref,
            output_bytes,
            computer_label: None,
            diff_ref,
            diff_stats,
            subagent_ref,
            subagent_status,
            subagent_tail,
        }
    }

    fn compaction_rows(entry: &SessionMessageEntry, compact: bool) -> Vec<Row> {
        rows_for_entry(entry, false, compact, &mut |_, _| {
            unreachable!("no text parts")
        })
    }

    fn compactions(rows: &[Row]) -> Vec<Compaction> {
        rows.iter()
            .filter_map(|row| match row.kind {
                RowKind::Compaction(state) => Some(state),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_settled_turn_folds_its_compactions_with_the_work() {
        let compacted = || {
            compaction_part(
                "c1",
                true,
                Some("Context reduced from 182000 to 24000 tokens."),
            )
        };
        let done = Compaction::Done {
            tokens: Some((182_000, 24_000)),
        };
        // Compactions left standing, those that show once the fold opens, the
        // calls the header counts and the compactions it names.
        let shown = |status, compact, parts| {
            let rows = compaction_rows(&assistant("a", status, parts), compact);
            let (calls, named) = rows
                .iter()
                .filter(|row| row.compact_fold.is_none())
                .filter_map(|row| match &row.kind {
                    RowKind::ToolGroup {
                        tools, compactions, ..
                    } => Some((tools.len(), *compactions)),
                    _ => None,
                })
                .fold((0, 0), |sum, group| (sum.0 + group.0, sum.1 + group.1));
            let (folded, standing): (Vec<_>, Vec<_>) =
                rows.into_iter().partition(|row| row.compact_fold.is_some());
            (compactions(&standing), compactions(&folded), calls, named)
        };
        let work = || vec![tool_part("t1", "ls"), compacted(), tool_part("t2", "pwd")];
        let live = MessageStatus::Streaming;
        let settled = MessageStatus::Complete;
        assert_eq!(shown(live, false, work()), (vec![done], vec![], 2, 0));
        assert_eq!(shown(settled, true, work()), (vec![], vec![done], 2, 1));
        // Nothing else to fold: it is what the turn did.
        let alone = shown(settled, true, vec![compacted()]);
        assert_eq!(alone, (vec![done], vec![], 0, 0));
        // In compact mode the one still running stays in sight.
        let mut running = work();
        running.push(compaction_part("c2", false, None));
        assert_eq!(
            shown(live, true, running),
            (vec![Compaction::Running], vec![done], 2, 1)
        );
        // One that never finished is a failure to see, not a step to fold.
        let mut stopped = work();
        stopped.push(compaction_part("c2", false, None));
        assert_eq!(
            shown(settled, true, stopped),
            (vec![Compaction::Failed], vec![done], 2, 1)
        );
    }

    #[test]
    fn a_moved_chat_reads_where_it_moved_as_a_divider() {
        for (destination, back, label) in [
            ("Cloud", false, "Moved to Cloud"),
            ("Studio Linux", true, "Moved back to Studio Linux"),
            ("", true, "Moved back to this device"),
        ] {
            let entry = SessionMessageEntry {
                role: MessageRole::System,
                ..assistant(
                    "moved:chat",
                    MessageStatus::Complete,
                    vec![MessagePart::Moved {
                        id: "moved:chat".into(),
                        destination: destination.into(),
                        back,
                    }],
                )
            };
            let rows = compaction_rows(&entry, false);
            let labels: Vec<_> = rows
                .iter()
                .filter_map(|row| match &row.kind {
                    RowKind::Moved { label } => Some(label.to_string()),
                    _ => None,
                })
                .collect();
            assert_eq!(labels, [label]);
            // A seam, not a message: no timestamp or copy strip under it.
            assert!(rows.iter().all(|row| row.timestamp.is_none()));
        }
    }

    #[test]
    fn visuals_and_ui_blocks_keep_their_position_when_a_turn_settles() {
        let parts = vec![
            tool_part("t1", "ls"),
            MessagePart::UiBlock {
                id: "ui1".into(),
                spec: r#"root = BarChart("Sales", [{label: "A", value: 1}], "")"#.into(),
            },
            MessagePart::Visual {
                id: "v1".into(),
                path: "/tmp/chart.luau".into(),
                title: "Chart".into(),
            },
            tool_part("t2", "map"),
            MessagePart::McpApp {
                id: "t2:view".into(),
                tool_id: "t2".into(),
                title: "Map".into(),
                server: "places".into(),
            },
            text_part("reply", "Here is the summary."),
        ];
        let mut parse = |_: &str, text: &str| Arc::new(parse_full(text));
        let streaming_entry = assistant("m1", MessageStatus::Streaming, parts.clone());
        let settled_entry = assistant("m1", MessageStatus::Complete, parts);

        let visible_kinds = |rows: &[Row]| {
            rows.iter()
                .filter(|row| row.compact_fold.is_none())
                .map(|row| match &row.kind {
                    RowKind::ToolGroup { .. } => "tools",
                    RowKind::UiBlock { .. } => "uiBlock",
                    RowKind::Visual { .. } => "visual",
                    RowKind::McpApp(_) => "mcpApp",
                    RowKind::LiveMarkdown { .. } | RowKind::Markdown { .. } => "text",
                    _ => "other",
                })
                .collect::<Vec<_>>()
        };

        let live = rows_for_entry(
            &streaming_entry,
            false,
            folds_turn(&streaming_entry, false),
            &mut parse,
        );
        let settled = rows_for_entry(
            &settled_entry,
            false,
            folds_turn(&settled_entry, false),
            &mut parse,
        );
        assert_eq!(
            visible_kinds(&live),
            ["tools", "uiBlock", "visual", "tools", "mcpApp", "text"]
        );
        assert_eq!(
            visible_kinds(&settled),
            ["tools", "uiBlock", "visual", "mcpApp", "text"]
        );
    }

    #[test]
    fn compaction_runs_only_while_its_turn_streams() {
        let running = assistant(
            "a",
            MessageStatus::Streaming,
            vec![compaction_part("c1", false, None)],
        );
        assert_eq!(
            compactions(&compaction_rows(&running, false)),
            [Compaction::Running]
        );
        let stopped = assistant(
            "a",
            MessageStatus::Complete,
            vec![compaction_part("c1", false, None)],
        );
        assert_eq!(
            compactions(&compaction_rows(&stopped, true)),
            [Compaction::Failed]
        );
    }

    #[test]
    fn shimmer_strip_spans_bounds_and_merges_quantized_levels() {
        assert!(shimmer_strip_spans(0.0, 0.5).is_empty());
        assert!(shimmer_strip_spans(-10.0, 0.5).is_empty());
        for step in 0..=20 {
            let phase = step as f32 / 20.0;
            let spans = shimmer_strip_spans(200.0, phase);
            assert!(
                spans.len() <= 16,
                "phase={phase} produced {} spans (>16)",
                spans.len()
            );
            for (ix, &(left, right, q)) in spans.iter().enumerate() {
                assert!(left >= 0.0 && left < right && right <= 200.0);
                assert!(q > 0.0 && q <= 1.0);
                if ix > 0 {
                    assert!(spans[ix - 1].1 <= left + f32::EPSILON);
                }
            }
        }
    }

    // Exercise the real Transcript handlers with GPUI's Linux headless
    // platform; no renderer, display server, or test-only dependency needed.
}

#[cfg(feature = "appshots-fixture")]
impl Transcript {
    /// Show the note that a refused cloud message went back to the draft.
    pub fn fixture_refused_note(&mut self, cx: &mut Context<Self>) {
        self.set_turn_source(|_| {
            Some(TurnActivity {
                line: Line::Refused,
                ..TurnActivity::default()
            })
        });
        cx.notify();
    }
    pub fn fixture_appshots_start(&mut self, cx: &mut Context<Self>) {
        self.list.scroll_to(gpui::ListOffset::default());
        cx.notify();
    }

    /// Open agent `index` of the first workflow board, as a row click would.
    pub fn fixture_open_workflow_agent(&mut self, index: u32, cx: &mut Context<Self>) {
        let row = self.row_model.rows().iter().find_map(|row| {
            matches!(row.kind, RowKind::WorkflowRun { .. }).then(|| row.id.clone())
        });
        if let Some(row) = row {
            self.workflow_board_action(&row, crate::workflow_board::BoardAction::Open(index), cx);
        }
    }

    /// Open or close every tool group and image chip, as clicks would.
    pub fn fixture_tool_images(&mut self, open: bool, cx: &mut Context<Self>) {
        let now = Instant::now();
        for row in self.row_model.rows() {
            let RowKind::ToolGroup { tools, .. } = &row.kind else {
                continue;
            };
            let fold = self.folds.entry(row.id.clone()).or_default();
            fold.open = Some(open);
            for (ix, tool) in tools.iter().enumerate() {
                if chip_has_images(tool) {
                    let chip = self
                        .tool_details
                        .entry(SharedString::from(format!("{}#d{ix}", row.id)))
                        .or_default();
                    chip.open = Some(open);
                    chip.epoch += 1;
                    chip.toggled_at = Some(now);
                }
            }
        }
        self.list.remeasure();
        cx.notify();
    }

    /// Open every Intern turn's full prompt, as clicking "Show full prompt" would.
    pub fn fixture_open_intern_prompts(&mut self, cx: &mut Context<Self>) {
        for row in self.row_model.rows() {
            if matches!(
                row.kind,
                RowKind::User {
                    full_prompt: Some(_),
                    ..
                }
            ) {
                self.intern_prompts_open.insert(row.id.clone());
            }
        }
        self.list.remeasure();
        cx.notify();
    }

    /// Open the first user message's images in the lightbox at `index`, as a
    /// thumbnail click would. False while they are still loading.
    pub fn fixture_open_user_gallery(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(paths) = self
            .row_model
            .rows()
            .iter()
            .find_map(|row| match &row.kind {
                RowKind::User { attachments, .. } if !attachments.is_empty() => Some(
                    attachments
                        .iter()
                        .map(|att| att.path.to_string())
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
        else {
            return false;
        };
        let devices = self.attachment_device_ids(cx);
        let mut items = Vec::new();
        for path in paths {
            match self.attachment_state(&devices, &path, None, cx) {
                crate::attachments::AttachmentSnapshot::Loaded(image) => items.push(
                    crate::attachments::PreviewImage::new(image.name, image.image),
                ),
                _ => return false,
            }
        }
        self.open_gallery(items, index, window, cx);
        true
    }

    /// Step the open gallery, as an arrow key or swipe would.
    pub fn fixture_step_gallery(
        &mut self,
        step: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_gallery(step, window, cx);
    }

    /// `(previews resident, retained bytes)`.
    pub fn fixture_tool_image_stats(&self) -> (usize, usize) {
        self.tool_images.stats()
    }

    pub fn fixture_image_menu(
        &mut self,
        path: String,
        action: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let devices = self.image_host(cx).0.into_iter().collect();
        self.open_image_menu(path, devices, gpui::point(px(420.), px(260.)), window, cx);
        if let Some(action) = action {
            self.dispatch_image_menu(action, cx);
        }
    }
}

#[cfg(test)]
mod intern_start_tests {
    use super::*;

    /// An Intern starting, a send on its way and a turn that hasn't said what
    /// it does all show one thinking row, never a delivery step ("Sending…")
    /// or the computer; a degraded path, subagents and the agent's own
    /// notice still say what they are.
    #[test]
    fn starting_and_sending_read_as_the_thinking_row() {
        let thinking = (InternActivity::Thinking, INTERN_THINKING.to_owned());
        assert_eq!(intern_working_row(false, 0, None, None, false, 0), thinking);
        assert_eq!(
            intern_working_row(false, 0, Some("  ".into()), None, false, 12),
            thinking,
            "a blank notice is no notice"
        );
        assert_eq!(
            intern_working_row(false, 0, None, None, true, 3),
            (InternActivity::Stream, "Writing a reply".into())
        );
        assert_eq!(
            intern_working_row(
                false,
                0,
                None,
                Some((InternActivity::Read, "Reading")),
                true,
                3
            ),
            (InternActivity::Read, "Reading".into())
        );
        assert_eq!(
            intern_working_row(true, 0, None, None, false, 0),
            (
                InternActivity::Wait,
                "Queued — will send automatically".into()
            )
        );
        assert_eq!(
            intern_working_row(false, 2, None, None, false, 0).0,
            InternActivity::Delegate
        );
        assert_eq!(
            intern_working_row(
                false,
                0,
                Some("Reconnecting to the model".into()),
                None,
                false,
                0
            ),
            (InternActivity::Wait, "Reconnecting to the model".into())
        );
    }

    /// The label over an Intern's first message.
    #[test]
    fn the_opening_label_names_the_day_and_time() {
        let tz = chrono::Utc;
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-20T15:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let at = |rfc: &str| {
            chrono::DateTime::parse_from_rfc3339(rfc)
                .unwrap()
                .timestamp_millis()
        };
        let label = |rfc: &str| day_time_label(at(rfc), now, &tz).unwrap();
        assert_eq!(label("2026-12-20T12:37:00Z"), "Today 12:37 PM");
        assert_eq!(label("2026-12-19T09:05:00Z"), "Yesterday 9:05 AM");
        assert_eq!(label("2026-12-03T16:10:00Z"), "Dec 3, 4:10 PM");
        assert_eq!(label("2025-12-03T16:10:00Z"), "Dec 3, 2025, 4:10 PM");
    }
}
