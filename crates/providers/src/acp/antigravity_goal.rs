//! Live `/goal` tracking from Antigravity's SQLite conversation DB.
//!
//! `agy acp` does not emit ACP `session/update` notifications for `/goal` mode.
//! Instead, Antigravity records `/goal` activation on `USER_INPUT` steps
//! (`step_type = 14`, slash command scope item `"goal"`), automatic stop-hook
//! continuations on `SYSTEM_MESSAGE` steps (`step_type = 101`), and terminates
//! the active goal when a `PLANNER_RESPONSE` step (`step_type = 15`) includes
//! `<!-- GOAL_COMPLETE -->` or `<!-- GOAL_CANCELLED -->` in its response text.
//!
//! Reading `<app data>/conversations/<sessionId>.db` read-only with an
//! incremental `settled_idx` cursor keeps every poll O(changed rows) while
//! re-checking in-flight streaming `PLANNER_RESPONSE` rows until they settle.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use zuse_protocol::{AgentEvent, ThreadGoal};

use super::antigravity_outcome::{open_readonly, read_varint};

/// Antigravity `steps.step_type` enum codes (verified live against `agy 1.6.7`).
const STEP_TYPE_USER_INPUT: i64 = 14;
const STEP_TYPE_PLANNER_RESPONSE: i64 = 15;
const STEP_TYPE_SYSTEM_MESSAGE: i64 = 101;

/// `CortexStepStatus` terminal codes: DONE (3), INVALID (4), CLEARED (5),
/// CANCELED (6), ERROR (7), INTERRUPTED (12). Active/streaming rows (PENDING=1,
/// RUNNING=2, GENERATING=8, WAITING=9, QUEUED=11) must be re-read until settled.
fn is_settled_step(step_type: i64, status: i64) -> bool {
    step_type == STEP_TYPE_USER_INPUT || matches!(status, 3 | 4 | 5 | 6 | 7 | 12)
}

const GOAL_COMPLETE_MARKER: &str = "<!-- GOAL_COMPLETE -->";
const GOAL_CANCELLED_MARKER: &str = "<!-- GOAL_CANCELLED -->";
const STOP_HOOK_CONTINUATION_MARKER: &[u8] = b"Stop hook blocked termination:";
const RECOVERY_MARKER: &str = "\n\nThe request you were working on:\n\n";
const HANDOFF_PREFIX: &str =
    "Continue this conversation using the following prior conversation as context.";
const HANDOFF_END_TAG: &str = "</conversation>";
const DEFAULT_GOAL_OBJECTIVE: &str = "Continue until complete";

/// Initial delay after starting a prompt/steer before polling SQLite for the
/// newly written `USER_INPUT` step.
pub(crate) const INITIAL_POLL_DELAY: Duration = Duration::from_millis(250);
/// Cadence for checking goal state while a turn is running.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
enum GoalRunState {
    Active,
    Paused { elapsed_secs: Option<u64> },
    UsageLimited { elapsed_secs: Option<u64> },
}

#[derive(Debug, Clone, Default)]
struct GoalCursor {
    settled_idx: i64,
    settled_goal: Option<ThreadGoal>,
    /// `idx` of the `USER_INPUT` step that started `settled_goal`.
    settled_goal_step_idx: Option<i64>,
}

/// Incrementally mirrors Antigravity's active `/goal` state from its local
/// conversation SQLite DB into `AgentEvent::ThreadGoal`.
pub(crate) struct AntigravityGoalTracker {
    db_path: PathBuf,
    cursor: GoalCursor,
    /// Latest goal parsed from SQLite before applying turn pause/limit status.
    current_raw: Option<ThreadGoal>,
    current_goal_step_idx: Option<i64>,
    run_state: GoalRunState,
    /// Last goal emitted to the engine (`None` before initial read on resume;
    /// `Some(None)` on a fresh session where the engine already cleared it).
    last_emitted: Option<Option<ThreadGoal>>,
}

impl AntigravityGoalTracker {
    pub(crate) fn new(db_path: PathBuf, resumed: bool) -> Self {
        Self {
            db_path,
            cursor: GoalCursor {
                settled_idx: -1,
                settled_goal: None,
                settled_goal_step_idx: None,
            },
            current_raw: None,
            current_goal_step_idx: None,
            run_state: GoalRunState::Active,
            last_emitted: (!resumed).then_some(None),
        }
    }

    /// Mark the active goal running again (e.g. a new turn or steer started).
    pub(crate) fn mark_active(&mut self) -> Option<AgentEvent> {
        self.run_state = GoalRunState::Active;
        self.emit_if_changed()
    }

    /// Mark the active goal paused after the user interrupted/paused the turn,
    /// freezing its elapsed duration so the UI stops ticking while paused.
    pub(crate) fn mark_paused(&mut self) -> Option<AgentEvent> {
        let elapsed_secs = self.current_raw.as_ref().and_then(elapsed_secs_now);
        self.run_state = GoalRunState::Paused { elapsed_secs };
        self.emit_if_changed()
    }

    /// Mark the active goal usage-limited after a quota refusal.
    pub(crate) fn mark_usage_limited(&mut self) -> Option<AgentEvent> {
        let elapsed_secs = self.current_raw.as_ref().and_then(elapsed_secs_now);
        self.run_state = GoalRunState::UsageLimited { elapsed_secs };
        self.emit_if_changed()
    }

    /// Inspect newly written or unsettled steps in the conversation DB and
    /// return a `ThreadGoal` event whenever the effective goal changed.
    /// Fails soft when the DB is not yet created or temporarily unreadable.
    pub(crate) async fn sync(&mut self) -> Option<AgentEvent> {
        let path = self.db_path.clone();
        let cursor = self.cursor.clone();
        let (next_cursor, current_goal, current_step_idx) =
            tokio::task::spawn_blocking(move || sync_db(&path, cursor))
                .await
                .ok()??;
        self.cursor = next_cursor;
        if current_goal.is_none() || current_step_idx != self.current_goal_step_idx {
            // A brand-new `/goal` or a cleared goal resets any prior pause/limit overlay.
            self.run_state = GoalRunState::Active;
        }
        self.current_raw = current_goal;
        self.current_goal_step_idx = current_step_idx;
        self.emit_if_changed()
    }

    fn effective_goal(&self) -> Option<ThreadGoal> {
        let mut goal = self.current_raw.clone()?;
        match self.run_state {
            GoalRunState::Active => {
                goal.status = "active".into();
            }
            GoalRunState::Paused { elapsed_secs } => {
                goal.status = "paused".into();
                if let Some(secs) = elapsed_secs {
                    goal.time_used_seconds = Some(secs);
                }
            }
            GoalRunState::UsageLimited { elapsed_secs } => {
                goal.status = "usageLimited".into();
                if let Some(secs) = elapsed_secs {
                    goal.time_used_seconds = Some(secs);
                }
            }
        }
        Some(goal)
    }

    fn emit_if_changed(&mut self) -> Option<AgentEvent> {
        let effective = self.effective_goal();
        if self.last_emitted.as_ref() == Some(&effective) {
            return None;
        }
        self.last_emitted = Some(effective.clone());
        Some(AgentEvent::ThreadGoal { goal: effective })
    }
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn elapsed_secs_now(goal: &ThreadGoal) -> Option<u64> {
    let started = goal.started_at?;
    let delta_ms = now_unix_ms().saturating_sub(started).max(0);
    Some((delta_ms / 1000) as u64)
}

fn sync_db(
    path: &Path,
    mut cursor: GoalCursor,
) -> Option<(GoalCursor, Option<ThreadGoal>, Option<i64>)> {
    let conn = open_readonly(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT idx, step_type, status, step_payload \
             FROM steps \
             WHERE idx > ?1 AND step_type IN (14, 15, 101) \
             ORDER BY idx ASC",
        )
        .ok()?;
    let rows = stmt
        .query_map([cursor.settled_idx], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<Vec<u8>>>(3)?,
            ))
        })
        .ok()?;

    let mut goal = cursor.settled_goal.clone();
    let mut goal_step_idx = cursor.settled_goal_step_idx;
    let mut all_settled = true;

    for row in rows.flatten() {
        let (idx, step_type, status, payload) = row;
        if let Some(payload) = payload.as_deref() {
            match step_type {
                STEP_TYPE_USER_INPUT => {
                    if let Some((next_goal, preserved_prior)) =
                        parse_user_input_goal(payload, goal.as_ref())
                    {
                        goal = Some(next_goal);
                        if !preserved_prior || goal_step_idx.is_none() {
                            goal_step_idx = Some(idx);
                        }
                    }
                }
                STEP_TYPE_PLANNER_RESPONSE if goal.is_some() => {
                    if planner_response_ends_goal(payload) {
                        goal = None;
                        goal_step_idx = None;
                    }
                }
                STEP_TYPE_SYSTEM_MESSAGE if goal.is_some() => {
                    if payload
                        .windows(STOP_HOOK_CONTINUATION_MARKER.len())
                        .any(|w| w == STOP_HOOK_CONTINUATION_MARKER)
                        && let Some(active) = goal.as_mut()
                    {
                        active.continuations =
                            Some(active.continuations.unwrap_or(0).saturating_add(1));
                    }
                }
                _ => {}
            }
        }
        if all_settled && is_settled_step(step_type, status) {
            cursor.settled_idx = idx;
            cursor.settled_goal = goal.clone();
            cursor.settled_goal_step_idx = goal_step_idx;
        } else {
            all_settled = false;
        }
    }

    Some((cursor, goal, goal_step_idx))
}

/// Iterate fields of a protobuf message, invoking `on_varint` for wire type 0
/// and `on_bytes` for wire type 2 (length-delimited).
fn for_each_field<'a>(
    bytes: &'a [u8],
    mut on_varint: impl FnMut(u64, u64),
    mut on_bytes: impl FnMut(u64, &'a [u8]),
) {
    let mut i = 0;
    while i < bytes.len() {
        let Some((tag, next)) = read_varint(bytes, i) else {
            break;
        };
        i = next;
        let field_num = tag >> 3;
        let wire_type = (tag & 0x07) as u8;
        match wire_type {
            0 => {
                let Some((val, n)) = read_varint(bytes, i) else {
                    break;
                };
                i = n;
                on_varint(field_num, val);
            }
            1 => {
                if i + 8 > bytes.len() {
                    break;
                }
                i += 8;
            }
            2 => {
                let Some((len, n)) = read_varint(bytes, i) else {
                    break;
                };
                i = n;
                let Ok(len) = usize::try_from(len) else {
                    break;
                };
                if i.saturating_add(len) > bytes.len() {
                    break;
                }
                let slice = &bytes[i..i + len];
                i += len;
                on_bytes(field_num, slice);
            }
            5 => {
                if i + 4 > bytes.len() {
                    break;
                }
                i += 4;
            }
            _ => break,
        }
    }
}

/// Iterate length-delimited (`wire_type == 2`) fields of a protobuf message.
fn for_each_len_delimited<'a>(bytes: &'a [u8], on_bytes: impl FnMut(u64, &'a [u8])) {
    for_each_field(bytes, |_, _| {}, on_bytes);
}

/// Extract `CortexStep.metadata (f5) -> created_at (f1) -> Timestamp { seconds (f1), nanos (f2) }`
/// as Unix milliseconds.
fn parse_step_created_at_ms(step_payload: &[u8]) -> Option<i64> {
    let mut created_ms: Option<i64> = None;
    for_each_len_delimited(step_payload, |field, data| {
        if field != 5 || created_ms.is_some() {
            return;
        }
        for_each_len_delimited(data, |mf, mdata| {
            if mf != 1 || created_ms.is_some() {
                return;
            }
            let mut secs: Option<i64> = None;
            let mut nanos: i64 = 0;
            for_each_field(
                mdata,
                |tf, val| match tf {
                    1 => secs = i64::try_from(val).ok(),
                    2 => nanos = i64::try_from(val).unwrap_or(0),
                    _ => {}
                },
                |_, _| {},
            );
            if let Some(secs) = secs.filter(|&s| s > 0) {
                created_ms = secs
                    .checked_mul(1_000)
                    .and_then(|ms| ms.checked_add((nanos / 1_000_000).clamp(0, 999)));
            }
        });
    });
    created_ms
}

/// Parse a `CortexStep` (`step_type = 14`) and return `(ThreadGoal, preserved_prior)`
/// when Antigravity parsed a `/goal` slash command scope item in `user_input.items`.
fn parse_user_input_goal(
    step_payload: &[u8],
    prior: Option<&ThreadGoal>,
) -> Option<(ThreadGoal, bool)> {
    let mut user_response: Option<&str> = None;
    let mut has_goal_scope = false;
    let mut text_before = String::new();
    let mut text_after = String::new();

    for_each_len_delimited(step_payload, |field, data| {
        if field != 19 {
            return;
        }
        // `CortexStepUserInput` (field 19):
        //   field 2: `user_response` (string)
        //   field 3: repeated `TextOrScopeItem`
        for_each_len_delimited(data, |uf, udata| match uf {
            2 => {
                if let Ok(s) = std::str::from_utf8(udata) {
                    user_response = Some(s);
                }
            }
            3 => {
                for_each_len_delimited(udata, |item_f, idata| match item_f {
                    1 => {
                        if let Ok(s) = std::str::from_utf8(idata) {
                            if has_goal_scope {
                                text_after.push_str(s);
                            } else {
                                text_before.push_str(s);
                            }
                        }
                    }
                    2 => {
                        if scope_item_is_goal_command(idata) {
                            has_goal_scope = true;
                        }
                    }
                    _ => {}
                });
            }
            _ => {}
        });
    });

    if !has_goal_scope {
        return None;
    }

    let raw = user_response.unwrap_or_default();
    let objective = extract_goal_objective(raw, &text_before, &text_after, prior);
    let is_recovery = raw.contains(RECOVERY_MARKER);
    let same_as_prior = prior.is_some_and(|p| p.objective == objective);
    let preserved_prior = is_recovery && same_as_prior;
    let (started_at, continuations) = if preserved_prior {
        let prev = prior.expect("guarded by same_as_prior");
        (
            prev.started_at
                .or_else(|| parse_step_created_at_ms(step_payload)),
            prev.continuations,
        )
    } else {
        (parse_step_created_at_ms(step_payload), None)
    };

    Some((
        ThreadGoal {
            objective,
            status: "active".into(),
            started_at,
            time_used_seconds: None,
            continuations,
        },
        preserved_prior,
    ))
}

/// Check `ContextScopeItem` (`f2`) -> `slash_command` (`f27`) -> `f1` -> `name` (`f1`) == `"goal"`.
fn scope_item_is_goal_command(scope_bytes: &[u8]) -> bool {
    let mut found = false;
    for_each_len_delimited(scope_bytes, |f, data| {
        if f != 27 || found {
            return;
        }
        for_each_len_delimited(data, |sf, sdata| {
            if sf != 1 || found {
                return;
            }
            for_each_len_delimited(sdata, |cf, cdata| {
                if cf == 1 && cdata == b"goal" {
                    found = true;
                }
            });
        });
    });
    found
}

/// Check whether a `CortexStep` (`step_type = 15`, `CortexStepPlannerResponse`
/// field 20) emits `<!-- GOAL_COMPLETE -->` or `<!-- GOAL_CANCELLED -->` in its
/// response (`f1`) or modified response (`f8`).
fn planner_response_ends_goal(step_payload: &[u8]) -> bool {
    let mut ended = false;
    for_each_len_delimited(step_payload, |field, data| {
        if field != 20 || ended {
            return;
        }
        for_each_len_delimited(data, |pf, pdata| {
            if matches!(pf, 1 | 8)
                && let Ok(text) = std::str::from_utf8(pdata)
                && (text.contains(GOAL_COMPLETE_MARKER) || text.contains(GOAL_CANCELLED_MARKER))
            {
                ended = true;
            }
        });
    });
    ended
}

/// Derive a readable single-line objective from a `/goal` `USER_INPUT` step.
fn extract_goal_objective(
    user_response: &str,
    items_before: &str,
    items_after: &str,
    prior: Option<&ThreadGoal>,
) -> String {
    let unwrapped = unwrap_synthetic_prompt(user_response);
    let cleaned = strip_trailing_goal_token(unwrapped);

    if let Some((before, after)) = split_goal_command(cleaned) {
        let after = collapse_whitespace(strip_trailing_goal_token(after));
        if !after.is_empty() {
            return after;
        }
        let before = collapse_whitespace(before);
        if !before.is_empty() {
            return before;
        }
    }

    let cleaned = collapse_whitespace(cleaned);
    if !cleaned.is_empty() && cleaned != "/goal" {
        return cleaned;
    }

    let after = collapse_whitespace(strip_trailing_goal_token(items_after));
    if !after.is_empty() {
        return after;
    }
    let before = collapse_whitespace(strip_trailing_goal_token(items_before));
    if !before.is_empty() {
        return before;
    }
    if let Some(prev) = prior
        .map(|g| collapse_whitespace(&g.objective))
        .filter(|s| !s.is_empty())
    {
        return prev;
    }
    DEFAULT_GOAL_OBJECTIVE.to_owned()
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn unwrap_synthetic_prompt(text: &str) -> &str {
    if let Some((_, rest)) = text.split_once(RECOVERY_MARKER) {
        return rest;
    }
    if text.starts_with(HANDOFF_PREFIX)
        && let Some((_, rest)) = text.rsplit_once(HANDOFF_END_TAG)
    {
        return rest;
    }
    text
}

/// Legacy `agy` / Zuse slash prompts can append a literal trailing `/goal`.
fn strip_trailing_goal_token(text: &str) -> &str {
    let trimmed = text.trim_end();
    if let Some(prefix) = trimmed.strip_suffix("/goal") {
        let trimmed_prefix = prefix.trim_end();
        if !trimmed_prefix.is_empty() {
            return trimmed_prefix;
        }
    }
    trimmed
}

/// Split at the first standalone `/goal` slash command token (at start of string
/// or preceded by whitespace, followed by end-of-string or whitespace).
fn split_goal_command(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let needle = b"/goal";
    let mut start = 0;
    while let Some(rel) = text[start..].find("/goal") {
        let idx = start + rel;
        let end = idx + needle.len();
        let before_ok = idx == 0
            || text[..idx]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        let after_ok =
            end == bytes.len() || text[end..].chars().next().is_some_and(char::is_whitespace);
        if before_ok && after_ok {
            return Some((&text[..idx], &text[end..]));
        }
        start = end;
    }
    None
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    fn push_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn encode_varint(field_num: u32, value: u64) -> Vec<u8> {
        let mut out = Vec::new();
        push_varint(&mut out, (field_num as u64) << 3);
        push_varint(&mut out, value);
        out
    }

    fn encode_bytes(field_num: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        push_varint(&mut out, ((field_num as u64) << 3) | 2);
        push_varint(&mut out, payload.len() as u64);
        out.extend_from_slice(payload);
        out
    }

    fn encode_user_input(
        user_response: &str,
        items: &[(&str, bool)],
        created_secs: Option<u64>,
    ) -> Vec<u8> {
        let mut step = Vec::new();
        if let Some(secs) = created_secs {
            let ts = encode_varint(1, secs);
            let meta = encode_bytes(1, &ts);
            step.extend(encode_bytes(5, &meta));
        }
        let mut u = Vec::new();
        u.extend(encode_bytes(2, user_response.as_bytes()));
        for (text, is_goal_cmd) in items {
            let mut item = Vec::new();
            if *is_goal_cmd {
                let mut cmd = Vec::new();
                cmd.extend(encode_bytes(1, b"goal"));
                cmd.extend(encode_bytes(2, b"The user has marked this task with /goal"));
                let wrapper = encode_bytes(1, &cmd);
                let scope = encode_bytes(27, &wrapper);
                item.extend(encode_bytes(2, &scope));
            } else {
                item.extend(encode_bytes(1, text.as_bytes()));
            }
            u.extend(encode_bytes(3, &item));
        }
        step.extend(encode_bytes(19, &u));
        step
    }

    fn encode_planner_response(response: &str) -> Vec<u8> {
        let pr = encode_bytes(1, response.as_bytes());
        encode_bytes(20, &pr)
    }

    fn create_test_db(path: &Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        conn.execute(
            "CREATE TABLE steps (
                idx INTEGER PRIMARY KEY,
                step_type INTEGER NOT NULL DEFAULT 0,
                status INTEGER NOT NULL DEFAULT 0,
                step_payload BLOB
            )",
            [],
        )
        .unwrap();
        conn
    }

    #[tokio::test]
    async fn tracks_goal_start_timing_continuations_pause_completion_and_resume() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sess.db");
        let mut tracker = AntigravityGoalTracker::new(db.clone(), false);

        // Missing DB fails soft without emitting anything.
        assert_eq!(tracker.sync().await, None);

        let conn = create_test_db(&db);

        // Plain prompt without /goal scope item emits nothing on a fresh chat.
        let plain = encode_user_input(
            "tell me about /goal in antigravity",
            &[("tell me about /goal in antigravity", false)],
            Some(1_700_000_000),
        );
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (0, 14, 3, ?1)",
            [&plain],
        )
        .unwrap();
        assert_eq!(tracker.sync().await, None);

        // Mid-message /goal activates the goal with its start timestamp.
        let goal_step = encode_user_input(
            "?? you found anything? /goal get me co primes for 2310",
            &[
                ("?? you found anything? ", false),
                ("", true),
                (" get me co primes for 2310", false),
            ],
            Some(1_700_000_123),
        );
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (1, 14, 3, ?1)",
            [&goal_step],
        )
        .unwrap();
        assert_eq!(
            tracker.sync().await,
            Some(AgentEvent::ThreadGoal {
                goal: Some(ThreadGoal {
                    objective: "get me co primes for 2310".into(),
                    status: "active".into(),
                    started_at: Some(1_700_000_123_000),
                    time_used_seconds: None,
                    continuations: None,
                }),
            })
        );
        // Unchanged poll emits nothing.
        assert_eq!(tracker.sync().await, None);

        // A stop-hook continuation increments `continuations`.
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (2, 101, 3, ?1)",
            [b"Stop hook blocked termination: keep working".as_slice()],
        )
        .unwrap();
        assert_eq!(
            tracker.sync().await,
            Some(AgentEvent::ThreadGoal {
                goal: Some(ThreadGoal {
                    objective: "get me co primes for 2310".into(),
                    status: "active".into(),
                    started_at: Some(1_700_000_123_000),
                    time_used_seconds: None,
                    continuations: Some(1),
                }),
            })
        );

        // Pausing flips status to "paused" and freezes elapsed seconds.
        let paused = tracker.mark_paused();
        match paused {
            Some(AgentEvent::ThreadGoal { goal: Some(g) }) => {
                assert_eq!(g.status, "paused");
                assert_eq!(g.started_at, Some(1_700_000_123_000));
                assert!(g.time_used_seconds.is_some());
                assert_eq!(g.continuations, Some(1));
            }
            other => panic!("expected paused goal event, got {other:?}"),
        }

        // Resuming flips status back to "active".
        assert_eq!(
            tracker.mark_active(),
            Some(AgentEvent::ThreadGoal {
                goal: Some(ThreadGoal {
                    objective: "get me co primes for 2310".into(),
                    status: "active".into(),
                    started_at: Some(1_700_000_123_000),
                    time_used_seconds: None,
                    continuations: Some(1),
                }),
            })
        );

        // In-flight streaming PLANNER_RESPONSE (status=8 GENERATING) without marker
        // does not clear the goal AND must not advance settled_idx past idx=3.
        let partial = encode_planner_response("Still working on it...");
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (3, 15, 8, ?1)",
            [&partial],
        )
        .unwrap();
        assert_eq!(tracker.sync().await, None);

        // Same row (idx=3) finishes with status=3 DONE and <!-- GOAL_COMPLETE -->.
        let done = encode_planner_response("Found it!\n\n<!-- GOAL_COMPLETE -->");
        conn.execute(
            "UPDATE steps SET status = 3, step_payload = ?1 WHERE idx = 3",
            [&done],
        )
        .unwrap();
        assert_eq!(
            tracker.sync().await,
            Some(AgentEvent::ThreadGoal { goal: None })
        );

        // A resumed tracker on this DB explicitly clears any stale persisted goal.
        let mut resumed_clear = AntigravityGoalTracker::new(db.clone(), true);
        assert_eq!(
            resumed_clear.sync().await,
            Some(AgentEvent::ThreadGoal { goal: None })
        );

        // New /goal with start timestamp, followed by a recovery prompt for the
        // same objective: started_at must be preserved across the recovery step.
        let goal2 = encode_user_input(
            "/goal ship the release",
            &[("", true), (" ship the release", false)],
            Some(1_700_001_000),
        );
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (4, 14, 3, ?1)",
            [&goal2],
        )
        .unwrap();
        assert_eq!(
            tracker.sync().await,
            Some(AgentEvent::ThreadGoal {
                goal: Some(ThreadGoal {
                    objective: "ship the release".into(),
                    status: "active".into(),
                    started_at: Some(1_700_001_000_000),
                    time_used_seconds: None,
                    continuations: None,
                }),
            })
        );

        let wrapped = format!(
            "Your last turn was interrupted before it finished.{RECOVERY_MARKER}/goal ship the release/goal"
        );
        let recovery = encode_user_input(
            &wrapped,
            &[(&wrapped, false), ("", true)],
            Some(1_700_002_000),
        );
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (5, 14, 3, ?1)",
            [&recovery],
        )
        .unwrap();
        // Original started_at (1_700_001_000_000) is preserved, so nothing changes.
        assert_eq!(tracker.sync().await, None);

        // A resumed tracker restores the active goal with its original started_at.
        let mut resumed_active = AntigravityGoalTracker::new(db.clone(), true);
        assert_eq!(
            resumed_active.sync().await,
            Some(AgentEvent::ThreadGoal {
                goal: Some(ThreadGoal {
                    objective: "ship the release".into(),
                    status: "active".into(),
                    started_at: Some(1_700_001_000_000),
                    time_used_seconds: None,
                    continuations: None,
                }),
            })
        );

        // Cancellation marker clears the goal.
        let cancelled =
            encode_planner_response("Stopping as requested.\n\n<!-- GOAL_CANCELLED -->");
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (6, 15, 3, ?1)",
            [&cancelled],
        )
        .unwrap();
        assert_eq!(
            tracker.sync().await,
            Some(AgentEvent::ThreadGoal { goal: None })
        );
    }

    #[test]
    fn extracts_objectives_from_handoff_prefix_suffix_and_bare_goal() {
        let handoff = format!(
            "{HANDOFF_PREFIX}\n<conversation>{{\"text\":\"and /goal old\"}}</conversation>\n\nmake an sdk and cli"
        );
        assert_eq!(
            extract_goal_objective(&handoff, "", "", None),
            "make an sdk and cli"
        );

        assert_eq!(
            extract_goal_objective("finish the migration /goal", "", "", None),
            "finish the migration"
        );

        let prior = ThreadGoal {
            objective: "existing objective".into(),
            status: "active".into(),
            started_at: None,
            time_used_seconds: None,
            continuations: None,
        };
        assert_eq!(
            extract_goal_objective("/goal", "", "", Some(&prior)),
            "existing objective"
        );
        assert_eq!(
            extract_goal_objective("/goal", "", "", None),
            DEFAULT_GOAL_OBJECTIVE
        );
        assert_eq!(
            extract_goal_objective(
                "/goal Ship the release\n\n1. Build\n2. Verify",
                "",
                "",
                None
            ),
            "Ship the release 1. Build 2. Verify"
        );
    }
}
