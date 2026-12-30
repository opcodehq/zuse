//! The transcript's row model. Entries, echoes, the replay baseline, compact
//! mode and fold pins go in; ordered rows, each tool's arrival and the veil
//! baseline come out. The background preparation and the UI thread build
//! rows through the same [`RowCache`], so an entry is built once per content
//! and mode wherever it is first needed.

use super::turn::{Turn, take_footer};
use super::*;

/// Progress messages a reply shows before the rest fold together.
const PROGRESS_SHOWN: usize = 3;
/// A longer message is worth reading in full wherever it came.
const PROGRESS_MAX: usize = 500;

/// Folds the short messages an Intern wrote between steps, past the first few,
/// into one row that opens. What it said last always stays.
fn fold_progress(rows: &mut Vec<Row>) {
    let Some(last_work) = rows
        .iter()
        .rposition(|row| matches!(row.kind, RowKind::ToolGroup { .. }))
    else {
        return;
    };
    // One message is a run of blocks from the same part.
    let mut messages: Vec<std::ops::Range<usize>> = vec![];
    for (ix, row) in rows.iter().enumerate().filter(|(_, r)| r.is_reply_text()) {
        match messages.last_mut() {
            Some(run)
                if run.end == ix && part_prefix(&rows[run.start].id) == part_prefix(&row.id) =>
            {
                run.end = ix + 1;
            }
            _ => messages.push(ix..ix + 1),
        }
    }
    messages.pop();
    let folded: Vec<_> = messages
        .into_iter()
        .filter(|run| run.start < last_work)
        .skip(PROGRESS_SHOWN)
        .filter_map(|run| {
            let (RowKind::Markdown { tree, .. } | RowKind::LiveMarkdown { tree, .. }) =
                &rows[run.start].kind
            else {
                return None;
            };
            let note = note_item(part_prefix(&rows[run.start].id), tree, false);
            let Some(ToolDetail::Thought { lines, .. }) = note.detail.as_deref() else {
                return None;
            };
            let bytes: usize = lines.iter().flatten().map(|run| run.text.len()).sum();
            (bytes <= PROGRESS_MAX).then_some((run, note))
        })
        .collect();
    // Never past a question: what was said after it stays after it.
    let mut stretches: Vec<Vec<_>> = vec![];
    for (run, note) in folded {
        let card = |row: &Row| matches!(row.kind, RowKind::InputChip { .. });
        match stretches.last_mut() {
            Some(stretch) if !rows[last_end(stretch)..run.start].iter().any(card) => {
                stretch.push((run, note));
            }
            _ => stretches.push(vec![(run, note)]),
        }
    }
    for stretch in stretches.into_iter().rev() {
        fold_messages(rows, stretch);
    }
}

fn last_end(stretch: &[(Range<usize>, ToolItem)]) -> usize {
    stretch.last().map_or(0, |(run, _)| run.end)
}

fn fold_messages(rows: &mut Vec<Row>, stretch: Vec<(Range<usize>, ToolItem)>) {
    // One folded message would take as much room as it saves.
    if stretch.len() < 2 {
        return;
    }
    let (runs, tools): (Vec<_>, Vec<_>) = stretch.into_iter().unzip();
    let at = runs[0].start;
    let mut group = rows[at].clone();
    group.id = format!("{}-notes", part_prefix(&group.id)).into();
    group.version = tool_fingerprint(&tools, false);
    group.timestamp = None;
    group.copy_text = None;
    group.kind = RowKind::ToolGroup {
        summary: tool_group_summary(&tools, false),
        tools: Arc::new(tools),
        live: false,
        compact_shell: false,
        compactions: 0,
    };
    for run in runs.into_iter().rev() {
        rows.drain(run);
    }
    rows.insert(at, group);
}

/// Whether a group holds only an Intern's folded messages.
fn is_folded_progress(tools: &[ToolItem]) -> bool {
    tools.iter().all(|tool| tool.kind == ToolItemKind::Note)
}

/// The question the composer is serving lives there while open; the
/// transcript shows it only once it is answered (the same rule
/// [`crate::composer::pending_input_request`] gives the composer), so the two
/// never show it at once. While the composer moves an answer here
/// (`in_flight`), the row is laid out unpainted with the answered card, so
/// the card lands exactly in its place and the handoff moves nothing. Older
/// unanswered questions stay as chips.
fn hide_open_question(
    rows: &mut Vec<Row>,
    pending: &str,
    in_flight: Option<&crate::question_card::AnswerInFlight>,
) {
    rows.retain_mut(|row| {
        let RowKind::InputChip {
            request_id,
            resolved: false,
            answered,
            reserved,
            ..
        } = &mut row.kind
        else {
            return true;
        };
        if **request_id != *pending {
            return true;
        }
        match in_flight.filter(|answer| answer.request_id == pending) {
            Some(answer) => {
                *answered = answer.answered.clone();
                *reserved = true;
                row.version = !row.version;
                true
            }
            None => false,
        }
    });
}

// Project only the desktop chat. The cached rows and stored transcript
// remain complete for worker views and for the provider.
fn coordinator_rows(rows: &mut Vec<Row>) {
    let footer = rows.last().map(|r| (r.timestamp, r.copy_text.clone()));
    fold_progress(rows);
    rows.retain_mut(|row| match &mut row.kind {
        RowKind::ToolGroup { tools, .. } if is_folded_progress(tools) => true,
        RowKind::ToolGroup { tools, .. } => {
            let Some((label, thread)) = intern_outcome(tools) else {
                return false;
            };
            row.kind = RowKind::InternOutcome {
                label: label.into(),
                thread,
            };
            true
        }
        // The open question lives in the composer; once answered it stays,
        // the same answered card a chat shows.
        // An answer on its way keeps its landing row (`hide_open_question`).
        RowKind::InputChip {
            resolved, reserved, ..
        } => *resolved || *reserved,
        RowKind::WorkflowRun { .. } | RowKind::AgentSwitch { .. } | RowKind::Compaction(_) => false,
        RowKind::User { full_prompt, .. } => {
            *full_prompt = None;
            true
        }
        _ => true,
    });
    // A new streamed paragraph changes the preceding block's corners,
    // padding and width even if that block's own contents stayed the same.
    for i in 0..rows.len() {
        if rows[i].is_reply_text() {
            let edge = |join: Option<ReplyJoin>| match join {
                None => 0u64,
                Some(ReplyJoin::Text) => 1,
                Some(ReplyJoin::Message) => 2,
            };
            let above = edge(i.checked_sub(1).and_then(|p| rows[p].reply_join(&rows[i])));
            let below = edge(rows.get(i + 1).and_then(|next| rows[i].reply_join(next)));
            rows[i].version ^= 0x5a00 | (above << 2) | below;
        }
    }
    if let Some(first) = rows.first_mut() {
        first.turn_start = true;
    }
    if let (Some(last), Some((timestamp, copy))) = (rows.last_mut(), footer) {
        last.timestamp = timestamp;
        last.copy_text = copy;
    }
}

/// A standalone emoji is a reaction only after a completed coordinator turn.
/// Never swallow an error, a work update, or a reply to an automated event.
fn attach_agent_reaction(
    previous: Option<&mut Row>,
    entry: &SessionMessageEntry,
    reply: &[Row],
) -> bool {
    if entry.role != MessageRole::Assistant
        || entry.status != Some(MessageStatus::Complete)
        || reply.len() != 1
        || !reply[0].is_reply_text()
    {
        return false;
    }
    let Some(text) = reply[0].copy_text.as_deref() else {
        return false;
    };
    let Some(&(emoji, _)) = zuse_protocol::interns::REACTIONS
        .iter()
        .find(|(emoji, _)| *emoji == text.trim())
    else {
        return false;
    };
    let Some(row) = previous else { return false };
    let RowKind::User {
        agent_reaction,
        sender: None,
        text,
        pending: false,
        ..
    } = &mut row.kind
    else {
        return false;
    };
    if text.is_empty() || agent_reaction.is_some() {
        return false;
    }
    *agent_reaction = Some(emoji);
    row.version ^= fnv1a(emoji.as_bytes());
    true
}

/// Rows built for one entry under one key.
#[derive(Clone)]
pub(crate) struct CachedRows {
    key: RowKey,
    rows: Arc<Vec<Row>>,
}

/// Whether the entry's work folds is part of every key: the row split differs.
#[derive(Clone, PartialEq)]
struct RowKey {
    folds: bool,
    basis: Basis,
}

/// What a build was made from. Its rows stay valid while that is unchanged.
#[derive(Clone)]
enum Basis {
    /// Valid until a transcript frame names the entry. The background
    /// preparation sees every frame, so it never fingerprints content.
    Frame,
    /// The same content the preparation built these rows from. Holding the
    /// rows keeps their address from being reused by a later build.
    Prepared(Arc<Vec<Row>>),
    /// Content fingerprint, for echoes and transcripts nobody prepared.
    Content(u64),
}

impl PartialEq for Basis {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Frame, Self::Frame) => true,
            (Self::Prepared(a), Self::Prepared(b)) => Arc::ptr_eq(a, b),
            (Self::Content(a), Self::Content(b)) => a == b,
            _ => false,
        }
    }
}

/// Built rows and the parsers that produced them.
#[derive(Default)]
pub(crate) struct RowCache {
    entries: HashMap<String, CachedRows>,
    /// Rows of the part of an entry the replay baseline covered.
    historical: HashMap<String, CachedRows>,
    live_parsers: HashMap<String, IncrementalParser>,
    tree_cache: HashMap<String, (usize, Arc<BlockTree>)>,
}

/// `part`'s text as the preparation parsed it: another split of the same
/// content parses nothing again on the UI thread.
fn parsed_in(rows: &[Row], part: &str) -> Option<Arc<BlockTree>> {
    rows.iter().find_map(|row| match &row.kind {
        RowKind::Markdown { tree, .. } if part_prefix(&row.id) == part => Some(tree.clone()),
        _ => None,
    })
}

impl RowCache {
    fn rows(&mut self, entry: &SessionMessageEntry, pending: bool, key: RowKey) -> Arc<Vec<Row>> {
        if let Some(cached) = self.entries.get(&entry.id)
            && cached.key == key
        {
            return cached.rows.clone();
        }
        let streaming = entry.status == Some(MessageStatus::Streaming);
        let (live_parsers, tree_cache) = (&mut self.live_parsers, &mut self.tree_cache);
        // Render-cache invalidation rides on the row diff: only rows whose
        // version changed are spliced.
        let rows = Arc::new(rows_for_entry(
            entry,
            pending,
            key.folds,
            &mut |part, text| {
                let parsed = match &key.basis {
                    Basis::Prepared(rows) if !streaming => parsed_in(rows, part),
                    _ => None,
                };
                parsed.unwrap_or_else(|| {
                    parse_for_row(streaming, part, text, live_parsers, tree_cache).0
                })
            },
        ));
        self.entries.insert(
            entry.id.clone(),
            CachedRows {
                key,
                rows: rows.clone(),
            },
        );
        rows
    }

    /// Rows for the prefix of an entry the baseline covered. A fresh full
    /// parse: the live parsers belong to the entry's current text.
    fn historical(&mut self, prefix: &SessionMessageEntry, folds: bool) -> CachedRows {
        let key = RowKey {
            folds,
            basis: Basis::Content(entry_fingerprint(prefix, false)),
        };
        if let Some(cached) = self.historical.get(&prefix.id)
            && cached.key == key
        {
            return cached.clone();
        }
        let cached = CachedRows {
            key,
            rows: Arc::new(rows_for_entry(prefix, false, folds, &mut |_, text| {
                Arc::new(parse_full(text))
            })),
        };
        self.historical.insert(prefix.id.clone(), cached.clone());
        cached
    }

    /// Forget every entry a frame touches; a reset forgets everything.
    fn forget(&mut self, frame: &zuse_doc::TranscriptFrame) {
        match frame {
            zuse_doc::TranscriptFrame::Reset { .. } => {
                self.entries.clear();
                self.tree_cache.clear();
                self.live_parsers.clear();
            }
            zuse_doc::TranscriptFrame::Delta {
                upsert,
                append,
                remove,
                ..
            } => {
                if !upsert.is_empty() {
                    self.tree_cache.clear();
                }
                for id in upsert
                    .iter()
                    .map(|u| &u.entry.id)
                    .chain(append.iter().map(|a| &a.entry))
                    .chain(remove.iter())
                {
                    self.entries.remove(id);
                }
            }
        }
    }

    fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.entries.retain(|id, _| keep(id));
        self.historical.retain(|id, _| keep(id));
    }
}

/// Expensive presentation work belongs to the subscription's background job,
/// never to a GPUI observer/render callback. Shared rows survive navigation.
#[derive(Default)]
pub(crate) struct TranscriptPreparation {
    entries: Vec<SessionMessageEntry>,
    cache: RowCache,
    baseline: Option<zuse_doc::TranscriptBaseline>,
}

pub(crate) struct PreparedTranscript {
    rows: HashMap<String, Arc<Vec<Row>>>,
    historical: HashMap<String, CachedRows>,
    fully_historical: HashSet<String>,
    pub(crate) navigation_baseline: Arc<zuse_doc::TranscriptBaseline>,
    pub(crate) bytes: usize,
}

impl TranscriptPreparation {
    pub(crate) fn from_retained(
        entries: Vec<SessionMessageEntry>,
        prepared: Option<Arc<PreparedTranscript>>,
    ) -> Self {
        let mut cache = RowCache::default();
        if let Some(prepared) = &prepared {
            cache.entries = entries
                .iter()
                .filter_map(|entry| {
                    let key = RowKey {
                        folds: folds_turn(entry, false),
                        basis: Basis::Frame,
                    };
                    let rows = prepared.rows.get(&entry.id)?.clone();
                    Some((entry.id.clone(), CachedRows { key, rows }))
                })
                .collect();
            cache.historical = prepared.historical.clone();
        }
        Self {
            entries,
            cache,
            baseline: prepared.map(|p| (*p.navigation_baseline).clone()),
        }
    }

    pub(crate) fn prepare(
        &mut self,
        update: &zuse_doc::TranscriptUpdate,
    ) -> Result<Arc<PreparedTranscript>, zuse_doc::TranscriptDesync> {
        self.cache.forget(&update.frame);
        zuse_doc::apply_transcript_frame(&mut self.entries, update.frame.clone())?;
        if let Some(baseline) = &update.replay_baseline {
            self.baseline = Some(baseline.clone());
        }
        let mut rows = HashMap::new();
        let mut historical = HashMap::new();
        let mut fully_historical = HashSet::new();
        let mut bytes = 0;
        for entry in &self.entries {
            let key = RowKey {
                folds: folds_turn(entry, false),
                basis: Basis::Frame,
            };
            rows.insert(entry.id.clone(), self.cache.rows(entry, false, key));
            if let Some(baseline) = &self.baseline {
                if baseline.covers(entry) {
                    fully_historical.insert(entry.id.clone());
                } else if let Some(prefix) = baseline.historical_entry(entry) {
                    let folds = folds_turn(&prefix, false);
                    historical.insert(entry.id.clone(), self.cache.historical(&prefix, folds));
                }
            }
            bytes += std::mem::size_of::<SessionMessageEntry>()
                + entry.id.len()
                + entry
                    .parts
                    .iter()
                    .map(|part| std::mem::size_of::<MessagePart>() + part.byte_len())
                    .sum::<usize>();
        }
        self.cache.retain(|id| rows.contains_key(id));
        Ok(Arc::new(PreparedTranscript {
            rows,
            historical,
            fully_historical,
            bytes,
            navigation_baseline: Arc::new(zuse_doc::TranscriptBaseline::capture(&self.entries)),
        }))
    }
}

/// Entrance epochs for one collapsible tool group. `None` means the row was
/// already present when the transcript attached (or arrived as history), so
/// replaying history and scrolling a virtualized row back into view stay
/// completely still.
#[derive(Default)]
pub(super) struct ToolArrival {
    /// A newly streamed task header participates in the same height/fade/lift
    /// reveal as its steps. Replayed headers leave this unset.
    pub(super) header_started_at: Option<Instant>,
    pub(super) starts: Vec<Option<Instant>>,
    /// A title sweep begins with this group instead of inheriting the shared
    /// loader clock at an arbitrary point midway across the label.
    pub(super) shimmer_started_at: Option<Instant>,
}

/// Everything one update reads.
pub(super) struct RowSource<'a> {
    pub(super) entries: &'a [SessionMessageEntry],
    /// Messages that ended without running, in send order. Each stands after
    /// every entry that was there when it was sent.
    pub(super) unrun: &'a [&'a SessionMessageEntry],
    /// Unconfirmed echoes, in send order. Shown after the entries.
    pub(super) echoes: &'a [SessionMessageEntry],
    pub(super) prepared: Option<&'a PreparedTranscript>,
    pub(super) baseline: Option<&'a Arc<zuse_doc::TranscriptBaseline>>,
    pub(super) compact: bool,
    pub(super) coordinator: bool,
    /// The composer serves this transcript's open question (the chat's own
    /// view, not a worker's), so its row stays out until answered.
    pub(super) open_question_in_composer: bool,
    /// An answer the composer is moving here: its row is laid out unpainted
    /// so the card lands exactly where it will stay.
    pub(super) answer_in_flight: Option<&'a crate::question_card::AnswerInFlight>,
    /// The host confirmed this transcript is empty.
    pub(super) authoritative_empty: bool,
    /// Last live elapsed seconds per assistant entry, for turns that settle
    /// before their `duration_ms` lands.
    pub(super) last_elapsed: &'a HashMap<String, i64>,
    /// Whether a work fold shows its body rows.
    pub(super) fold_open: &'a dyn Fn(&SharedString) -> bool,
    pub(super) now: Instant,
}

impl RowSource<'_> {
    /// Whether `entry`'s work folds under one header. An Intern's chat has no
    /// such header: its messages, cards and handoffs stay where they happened,
    /// once the turn has ended too.
    fn folds(&self, entry: &SessionMessageEntry) -> bool {
        !self.coordinator && folds_turn(entry, self.compact)
    }
}

/// What one update changed.
#[derive(Default)]
pub(super) struct RowChange {
    /// The replaced row range and the new row count there; `None` when no
    /// row's identity or version changed.
    pub(super) splice: Option<(Range<usize>, usize)>,
    /// Ids of the rows the splice replaced.
    pub(super) replaced: Vec<SharedString>,
    /// A new replay baseline was applied.
    pub(super) baseline_changed: bool,
    /// This update was the replay after an attach: no arrival or closing
    /// animation may resume.
    pub(super) replayed: bool,
    /// Groups the new baseline made historical. Their fold tweens stop.
    pub(super) settled_groups: Vec<SharedString>,
    /// Historical markdown rows whose text changed. Their veils reseed.
    pub(super) reseeded: Vec<SharedString>,
}

/// The transcript's current rows and the arrival state derived with them.
pub(super) struct RowModel {
    cache: RowCache,
    rows: Vec<Row>,
    arrivals: HashMap<SharedString, ToolArrival>,
    baseline: Option<Arc<zuse_doc::TranscriptBaseline>>,
    /// Parsed historical prefixes, used to seed text before a coalesced live
    /// suffix is painted. The wire watermark contains lengths, not text.
    historical_markdown: HashMap<SharedString, Row>,
    /// Live rows present in the replay after (re)attaching: their veils are
    /// created pre-seeded, so text streamed before the switch never fades in;
    /// only appends after it do.
    veil_baseline: HashSet<SharedString>,
    /// Armed at attach, disarmed on the first update whose transcript is
    /// non-empty (or confirmed empty): the baseline comes from the replay
    /// frame, not the attach-time update, whose transcript is still empty.
    awaiting_replay: bool,
    live_markdown: HashSet<SharedString>,
    /// Settled turns' worked duration in seconds, by entry id: each
    /// counts its whole turn up to there.
    worked_secs: HashMap<SharedString, i64>,
}

impl Default for RowModel {
    fn default() -> Self {
        Self {
            cache: RowCache::default(),
            rows: Vec::new(),
            arrivals: HashMap::new(),
            baseline: None,
            historical_markdown: HashMap::new(),
            veil_baseline: HashSet::new(),
            awaiting_replay: true,
            live_markdown: HashSet::new(),
            worked_secs: HashMap::new(),
        }
    }
}

impl RowModel {
    pub(super) fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub(super) fn arrival(&self, row_id: &str) -> Option<&ToolArrival> {
        self.arrivals.get(row_id)
    }

    pub(super) fn historical_markdown(&self, row_id: &str) -> Option<&Row> {
        self.historical_markdown.get(row_id)
    }

    /// Whether a live row's veil starts seeded rather than fading in.
    pub(super) fn veil_seeded(&self, row_id: &str) -> bool {
        self.veil_baseline.contains(row_id)
    }

    /// Text already painted without a veil (reduced motion) never fades in.
    pub(super) fn seed_veil(&mut self, row_id: SharedString) {
        self.veil_baseline.insert(row_id);
    }

    pub(super) fn is_live_markdown(&self, row_id: &str) -> bool {
        self.live_markdown.contains(row_id)
    }

    pub(super) fn worked_secs(&self, entry_id: &str) -> Option<i64> {
        self.worked_secs.get(entry_id).copied()
    }

    /// The next non-empty update is a replay: its rows are history.
    pub(super) fn await_replay(&mut self) {
        self.awaiting_replay = true;
    }

    /// A fresh subscription: forget the previous replay's veil baseline too.
    pub(super) fn restart_replay(&mut self) {
        self.veil_baseline.clear();
        self.awaiting_replay = true;
    }

    pub(super) fn update(&mut self, source: RowSource) -> RowChange {
        let mut change = RowChange::default();
        let rows = self.build_rows(&source);
        let entries_empty = source.entries.is_empty();

        change.baseline_changed = source.baseline.is_some_and(|baseline| {
            self.baseline
                .as_ref()
                .is_none_or(|previous| !Arc::ptr_eq(previous, baseline))
        });
        let mut historical_tools: HashMap<SharedString, HashSet<String>> = HashMap::new();
        let mut fully_historical: HashSet<SharedString> = HashSet::new();
        if change.baseline_changed {
            let baseline = source.baseline.unwrap();
            let previous_markdown = std::mem::take(&mut self.historical_markdown);
            let mut historical_rows = Vec::new();
            for entry in source.entries {
                let covered = source.prepared.map_or_else(
                    || baseline.covers(entry),
                    |p| {
                        Arc::ptr_eq(baseline, &p.navigation_baseline)
                            || p.fully_historical.contains(&entry.id)
                    },
                );
                if covered {
                    fully_historical.insert(entry.id.clone().into());
                    continue;
                }
                let Some(prefix) = baseline.historical_entry(entry) else {
                    continue;
                };
                let folds = source.folds(&prefix);
                let key = RowKey {
                    folds,
                    basis: Basis::Content(entry_fingerprint(&prefix, false)),
                };
                let built = match source
                    .prepared
                    .and_then(|p| p.historical.get(&entry.id))
                    .filter(|cached| cached.key == key)
                {
                    Some(cached) => cached.rows.clone(),
                    None => self.cache.historical(&prefix, folds).rows,
                };
                historical_rows.extend(built.iter().cloned());
            }
            // A normal opening snapshot is entirely historical. Share its
            // parsed trees instead of parsing the whole transcript twice;
            // only an entry mixing historical and live parts needs a prefix.
            historical_rows.extend(
                rows.iter()
                    .filter(|row| {
                        fully_historical.contains(&row.entry_id)
                            && matches!(row.kind, RowKind::LiveMarkdown { .. })
                    })
                    .cloned(),
            );
            for row in historical_rows {
                match &row.kind {
                    RowKind::ToolGroup { tools, .. }
                        if !fully_historical.contains(&row.entry_id) =>
                    {
                        historical_tools
                            .entry(row.entry_id.clone())
                            .or_default()
                            .extend(tools.iter().map(|tool| tool.part_id.clone()));
                    }
                    RowKind::LiveMarkdown { .. } => {
                        if previous_markdown
                            .get(&row.id)
                            .is_none_or(|old| old.version != row.version)
                        {
                            change.reseeded.push(row.id.clone());
                        }
                        self.historical_markdown.insert(row.id.clone(), row);
                    }
                    _ => {}
                }
            }
            self.baseline = Some(baseline.clone());
        }

        // Give only rows that ARRIVE after the replay baseline an entrance.
        // The first populated frame after a chat attach may already contain a
        // live tool group; treating it as history prevents a whole existing
        // task tree from reanimating on every chat switch.
        change.replayed = self.awaiting_replay && !entries_empty;
        if change.replayed {
            self.arrivals.clear();
        }
        let previous_tools: HashMap<SharedString, HashMap<String, Option<Instant>>> = self
            .rows
            .iter()
            .filter(|row| !fully_historical.contains(&row.entry_id))
            .filter_map(|row| match &row.kind {
                RowKind::ToolGroup { tools, .. } => {
                    let arrival = self.arrivals.get(&row.id);
                    Some((
                        row.id.clone(),
                        tools
                            .iter()
                            .enumerate()
                            .map(|(ix, tool)| {
                                (
                                    tool.part_id.clone(),
                                    arrival.and_then(|a| a.starts.get(ix).copied().flatten()),
                                )
                            })
                            .collect(),
                    ))
                }
                _ => None,
            })
            .collect();
        let now = source.now;
        let mut live_tool_groups = HashSet::new();
        for row in &rows {
            let RowKind::ToolGroup {
                tools,
                compact_shell,
                ..
            } = &row.kind
            else {
                continue;
            };
            // Agent/spawn groups are standalone cards, not task trees —
            // except under compact mode, where they collapse like the rest.
            if !compact_shell && !tool_group_collapses(tools) {
                continue;
            }
            live_tool_groups.insert(row.id.clone());
            let historical = historical_tools.get(&row.entry_id);
            let whole_group_historical = fully_historical.contains(&row.entry_id)
                || (change.replayed && source.baseline.is_none());
            let is_historical = |tool: &ToolItem| {
                whole_group_historical || historical.is_some_and(|ids| ids.contains(&tool.part_id))
            };
            let historical_count = tools.iter().filter(|tool| is_historical(tool)).count();
            let previous = previous_tools.get(&row.id);
            let is_new_group = historical_count == 0 && previous.is_none();
            let arrival = self.arrivals.entry(row.id.clone()).or_default();
            if change.baseline_changed && historical_count > 0 {
                change.settled_groups.push(row.id.clone());
            }
            arrival.shimmer_started_at.get_or_insert(now);
            if is_new_group {
                arrival.header_started_at.get_or_insert(now);
            }
            if change.baseline_changed && historical_count == tools.len() {
                arrival.header_started_at = None;
            }
            if whole_group_historical {
                arrival.starts.clear();
                arrival.starts.resize(tools.len(), None);
                continue;
            }
            let first_row_delay = is_new_group.then_some(TOOL_FIRST_ROW_DELAY_MS).unwrap_or(0);
            let mut arrival_ix = 0;
            arrival.starts = tools
                .iter()
                .map(|tool| {
                    if is_historical(tool) {
                        return None;
                    }
                    if let Some(start) = previous.and_then(|tools| tools.get(&tool.part_id)) {
                        return *start;
                    }
                    let start = now
                        + Duration::from_millis(first_row_delay + arrival_ix * TOOL_ROW_STAGGER_MS);
                    arrival_ix += 1;
                    Some(start)
                })
                .collect();
        }
        self.arrivals
            .retain(|row_id, _| live_tool_groups.contains(row_id));

        // Text already streamed before this (re)attach is the veil baseline:
        // its rows' veils seed instead of fading, so only post-switch appends
        // animate. Captured from the first non-empty transcript after attach,
        // the replay frame.
        if self.awaiting_replay
            && (!entries_empty || source.authoritative_empty || change.baseline_changed)
        {
            self.awaiting_replay = false;
            self.veil_baseline = rows
                .iter()
                .filter(|r| {
                    source.baseline.is_none() && matches!(r.kind, RowKind::LiveMarkdown { .. })
                })
                .map(|r| r.id.clone())
                .collect();
        }
        self.live_markdown = rows
            .iter()
            .filter(|row| matches!(row.kind, RowKind::LiveMarkdown { .. }))
            .map(|row| row.id.clone())
            .collect();
        let live = &self.live_markdown;
        self.veil_baseline.retain(|id| live.contains(id));
        self.historical_markdown.retain(|id, _| live.contains(id));

        change.splice = diff_rows(&self.rows, &rows);
        if let Some((range, _)) = &change.splice {
            change.replaced = self.rows[range.clone()]
                .iter()
                .map(|row| row.id.clone())
                .collect();
        }
        self.rows = rows;
        change
    }

    /// Entries' rows, then the echoes the entries don't already carry.
    fn build_rows(&mut self, source: &RowSource) -> Vec<Row> {
        // A message the transcript already carries shows once, as the host's
        // copy: an echo pushed after its frame landed must not repeat it.
        let carried: HashSet<&str> = if source.echoes.is_empty() {
            HashSet::new()
        } else {
            source.entries.iter().map(|e| e.id.as_str()).collect()
        };
        let echoes = source
            .echoes
            .iter()
            .filter(|echo| !carried.contains(echo.id.as_str()));
        // The question the composer serves (see `hide_open_question`).
        let open_question = source
            .open_question_in_composer
            .then(|| crate::composer::pending_input_request(source.entries))
            .flatten()
            .map(|(request_id, _)| request_id);
        let mut shown: Vec<(&SessionMessageEntry, bool)> =
            source.entries.iter().map(|entry| (entry, false)).collect();
        for entry in source.unrun {
            let before = |(it, _): &(&SessionMessageEntry, bool)| it.created_at <= entry.created_at;
            let at = shown.iter().rposition(before).map_or(0, |at| at + 1);
            shown.insert(at, (*entry, false));
        }
        shown.extend(echoes.map(|echo| (echo, true)));
        let mut turn = Turn::default();
        let mut rows = Vec::new();
        for (entry, pending) in shown {
            if entry.role == MessageRole::User {
                turn = Turn::default();
            }
            let prepared = source
                .prepared
                .filter(|_| !pending)
                .and_then(|p| p.rows.get(&entry.id));
            let folds = source.folds(entry);
            let built = match prepared {
                Some(prepared) if folds == folds_turn(entry, false) => prepared.clone(),
                Some(prepared) => self.cache.rows(
                    entry,
                    false,
                    RowKey {
                        folds,
                        basis: Basis::Prepared(prepared.clone()),
                    },
                ),
                None => self.cache.rows(
                    entry,
                    pending,
                    RowKey {
                        folds,
                        basis: Basis::Content(entry_fingerprint(entry, pending)),
                    },
                ),
            };
            let mut entry_rows = built.to_vec();
            if let Some(open) = &open_question {
                hide_open_question(&mut entry_rows, open, source.answer_in_flight);
            }
            if source.coordinator {
                coordinator_rows(&mut entry_rows);
                if attach_agent_reaction(rows.last_mut(), entry, &entry_rows) {
                    continue;
                }
            } else {
                let answers = entry.role == MessageRole::Assistant;
                let footer = answers.then(|| take_footer(&mut entry_rows)).flatten();
                entry_rows.retain(|row| row.compact_fold.as_ref().is_none_or(source.fold_open));
                if answers {
                    let worked = worked_ms(entry, source.last_elapsed);
                    turn.push(&mut rows, entry_rows, footer, worked);
                    if let Some(secs) = turn.worked_secs() {
                        self.worked_secs.insert(entry.id.clone().into(), secs);
                    }
                    continue;
                }
            }
            rows.extend(entry_rows);
        }
        // Departed entries leave the cache once it outgrows the transcript.
        if self.cache.entries.len()
            > source.entries.len() + source.unrun.len() + source.echoes.len()
        {
            let shown: HashSet<&str> = source
                .entries
                .iter()
                .chain(source.unrun.iter().copied())
                .chain(source.echoes)
                .map(|e| e.id.as_str())
                .collect();
            self.cache.retain(|id| shown.contains(id));
        }
        rows
    }
}

/// How long a settled assistant entry worked.
fn worked_ms(entry: &SessionMessageEntry, last_elapsed: &HashMap<String, i64>) -> i64 {
    if entry.status == Some(MessageStatus::Streaming) {
        return 0;
    }
    entry
        .duration_ms
        .or_else(|| last_elapsed.get(&entry.id).map(|secs| secs * 1000))
        .unwrap_or(0)
        .max(0)
}

#[cfg(test)]
mod tests {
    use super::super::FORBID_ROW_PREPARATION;
    use super::super::tests::{assistant, text_part, tool_part};
    use super::*;
    use zuse_doc::{TranscriptBaseline, TranscriptFrame, TranscriptUpdate, diff_transcript};

    #[derive(Default)]
    struct Frame<'a> {
        entries: &'a [SessionMessageEntry],
        echoes: &'a [SessionMessageEntry],
        prepared: Option<&'a PreparedTranscript>,
        baseline: Option<&'a Arc<TranscriptBaseline>>,
        compact: bool,
    }

    fn apply(model: &mut RowModel, frame: Frame) -> RowChange {
        model.update(RowSource {
            entries: frame.entries,
            unrun: &[],
            echoes: frame.echoes,
            prepared: frame.prepared,
            baseline: frame.baseline,
            compact: frame.compact,
            coordinator: false,
            open_question_in_composer: false,
            answer_in_flight: None,
            authoritative_empty: false,
            last_elapsed: &HashMap::new(),
            fold_open: &|_| false,
            now: Instant::now(),
        })
    }

    fn feed(
        model: &mut RowModel,
        entries: &[SessionMessageEntry],
        baseline: Option<&Arc<TranscriptBaseline>>,
    ) -> RowChange {
        apply(
            model,
            Frame {
                entries,
                baseline,
                ..Frame::default()
            },
        )
    }

    fn baseline(entries: &[SessionMessageEntry]) -> Arc<TranscriptBaseline> {
        Arc::new(TranscriptBaseline::capture(entries))
    }

    fn starts(model: &RowModel, row: &str) -> Vec<bool> {
        let arrival = model.arrival(row).expect("tool group arrival");
        arrival.starts.iter().map(Option::is_some).collect()
    }

    fn header_animates(model: &RowModel, row: &str) -> bool {
        model.arrival(row).unwrap().header_started_at.is_some()
    }

    fn user(id: &str, part: &str, text: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            role: MessageRole::User,
            status: None,
            ..assistant(id, MessageStatus::Complete, vec![text_part(part, text)])
        }
    }

    #[test]
    fn only_automated_intern_summaries_get_compact_spacing() {
        let mut entry = user("notice", "body", "1 thread report");
        let mut rows = rows_for_entry(&entry, false, false, &mut |_, _| unreachable!());
        coordinator_rows(&mut rows);
        assert!(!rows[0].is_intern_update());
        entry.parts.push(
            serde_json::from_value(serde_json::json!({
                "id": "source", "kind": "messageSource",
                "source": {"_tag":"intern", "text":"1 thread report",
                    "sender":{"internId":"z", "chatId":"c", "name":"ai", "activity":false}}
            }))
            .unwrap(),
        );
        let mut report = rows_for_entry(&entry, false, false, &mut |_, _| unreachable!());
        coordinator_rows(&mut report);
        assert!(report[0].is_intern_update());
        assert_eq!(top_gap_for(Some(&rows[0]), &report[0]), Theme::SPACE_SM);
        assert_eq!(top_gap_for(Some(&report[0]), &rows[0]), Theme::SPACE_SM);
        // Nobody wrote the message that has a new Intern speak first.
        entry.id = zuse_protocol::presentation::intern_message::introduction_id("c");
        assert!(rows_for_entry(&entry, false, false, &mut |_, _| unreachable!()).is_empty());
    }

    fn question_part(resolved: bool, answers: Vec<zuse_protocol::UserInputAnswer>) -> MessagePart {
        MessagePart::Input {
            id: "in-req".into(),
            request_id: "req".into(),
            questions: vec![zuse_protocol::UserInputQuestion {
                approval_prompt: None,
                approval: None,
                id: "deploy".into(),
                header: "Deploy".into(),
                question: "Where should it deploy?".into(),
                options: vec!["Staging".into(), "Production".into()],
                multi_select: true,
                prefill: None,
                multiline: false,
                takes_files: false,
            }],
            resolved,
            answers,
        }
    }

    fn answered_of(rows: &[Row]) -> Option<(bool, Vec<AnsweredQuestion>)> {
        rows.iter().find_map(|row| match &row.kind {
            RowKind::InputChip {
                resolved, answered, ..
            } => Some((*resolved, answered.to_vec())),
            _ => None,
        })
    }

    #[test]
    fn an_answered_question_stays_as_an_answered_card_in_chats_and_interns() {
        let answer = zuse_protocol::UserInputAnswer {
            question_id: "deploy".into(),
            labels: vec!["Staging".into(), "Production".into()],
            attachments: Vec::new(),
        };
        let answered = assistant(
            "a",
            MessageStatus::Complete,
            vec![question_part(true, vec![answer])],
        );
        let expected = vec![AnsweredQuestion {
            question: "Where should it deploy?".into(),
            answer: "Staging, Production".into(),
            choice: None,
            files: Vec::new(),
        }];
        let mut rows = rows_for_entry(&answered, false, false, &mut |_, _| unreachable!());
        assert_eq!(answered_of(&rows), Some((true, expected.clone())));
        // An Intern's chat keeps it too: the same card, never dropped.
        coordinator_rows(&mut rows);
        assert_eq!(answered_of(&rows), Some((true, expected)));

        // The saved transcript round-trips the answers (reload, cloud docs).
        let json = serde_json::to_value(&answered).unwrap();
        let reloaded: SessionMessageEntry = serde_json::from_value(json).unwrap();
        let rows = rows_for_entry(&reloaded, false, false, &mut |_, _| unreachable!());
        assert_eq!(answered_of(&rows).unwrap().1.len(), 1);
    }

    #[test]
    fn an_open_question_lives_in_the_composer_not_a_interns_transcript() {
        let open = assistant(
            "a",
            MessageStatus::Streaming,
            vec![question_part(false, Vec::new())],
        );
        let mut rows = rows_for_entry(&open, false, false, &mut |_, _| unreachable!());
        assert_eq!(answered_of(&rows), Some((false, Vec::new())));
        coordinator_rows(&mut rows);
        assert_eq!(answered_of(&rows), None);
    }

    fn chat_rows(entries: &[SessionMessageEntry], coordinator: bool) -> Vec<Row> {
        chat_rows_with(entries, coordinator, None)
    }

    fn chat_rows_with(
        entries: &[SessionMessageEntry],
        coordinator: bool,
        answer_in_flight: Option<&crate::question_card::AnswerInFlight>,
    ) -> Vec<Row> {
        let mut model = RowModel::default();
        model.update(RowSource {
            entries,
            unrun: &[],
            echoes: &[],
            prepared: None,
            baseline: None,
            compact: false,
            coordinator,
            open_question_in_composer: true,
            answer_in_flight,
            authoritative_empty: false,
            last_elapsed: &HashMap::new(),
            fold_open: &|_| false,
            now: Instant::now(),
        });
        model.rows().to_vec()
    }

    /// The answered cards a chat's transcript paints.
    fn answered_cards(rows: &[Row]) -> Vec<Vec<AnsweredQuestion>> {
        rows.iter()
            .filter_map(|row| match &row.kind {
                RowKind::InputChip {
                    answered,
                    reserved: false,
                    ..
                } if !answered.is_empty() => Some(answered.to_vec()),
                _ => None,
            })
            .collect()
    }

    /// The unpainted landing row laid out for an answer on its way: its id
    /// and what it holds.
    fn landing_row(rows: &[Row]) -> Option<(SharedString, Vec<AnsweredQuestion>)> {
        rows.iter().find_map(|row| match &row.kind {
            RowKind::InputChip {
                answered,
                reserved: true,
                ..
            } => Some((row.id.clone(), answered.to_vec())),
            _ => None,
        })
    }

    /// From the click until the transcript keeps the answer, exactly one
    /// question card shows: the composer's (moving, then settled while the
    /// answer travels), then the transcript's, never both and never
    /// neither. Chats and Interns alike.
    #[test]
    fn exactly_one_question_card_shows_while_an_answer_lands() {
        use crate::question_card::tests::{answer, page, question};
        use crate::question_card::{AnswerMorph, MORPH, Stage};
        use std::time::Duration;

        let options = ["Close paying teams", "Ship product", "Write a post"];
        let questions = vec![question("focus", &options)];
        let answers = vec![answer("focus", "Ship product")];
        let input = |resolved: bool| MessagePart::Input {
            id: "in-req".into(),
            request_id: "req".into(),
            questions: questions.clone(),
            resolved,
            answers: if resolved {
                answers.clone()
            } else {
                Vec::new()
            },
        };
        let open = vec![assistant("a", MessageStatus::Streaming, vec![input(false)])];
        let kept = vec![assistant("a", MessageStatus::Streaming, vec![input(true)])];
        let start = Instant::now();
        let morph = AnswerMorph::new(
            "req".into(),
            "chat".into(),
            &questions,
            &answers,
            page(&options),
            None,
            false,
            start,
        )
        .unwrap();
        let in_flight = crate::question_card::AnswerInFlight {
            request_id: "req".into(),
            answered: morph.answered.clone().into(),
        };
        for coordinator in [false, true] {
            // Before the click the open question is the composer's alone:
            // no transcript chip doubles it.
            assert_eq!(answered_of(&chat_rows(&open, coordinator)), None);
            for (at, entries) in [
                // Moving; the answer leaves only once settled.
                (Duration::ZERO, &open),
                (Duration::from_millis(130), &open),
                // Settled and sent, not back yet.
                (MORPH.total() + Duration::from_millis(400), &open),
                // Back: the transcript keeps it.
                (MORPH.total() + Duration::from_millis(600), &kept),
            ] {
                let composer = morph.stage("chat", entries) == Stage::Composer;
                let rows = chat_rows_with(entries, coordinator, Some(&in_flight));
                let cards = answered_cards(&rows);
                assert!(
                    composer ^ (cards.len() == 1),
                    "at {at:?} (coordinator {coordinator}): composer {composer}, transcript {}",
                    cards.len()
                );
                if composer {
                    // While the composer holds it, the transcript lays out
                    // the very row it will keep, unpainted, for the card to
                    // land in: same row, same card.
                    let (id, held) = landing_row(&rows).expect("a landing row");
                    let kept_rows = chat_rows_with(&kept, coordinator, Some(&in_flight));
                    assert_eq!(
                        kept_rows.iter().position(|r| r.id == id),
                        rows.iter().position(|r| r.id == id)
                    );
                    assert_eq!(held, morph.answered);
                } else {
                    assert_eq!(landing_row(&rows), None);
                    // The card the transcript keeps is the one the composer
                    // settled on, with the chosen answer.
                    assert_eq!(cards[0], morph.answered);
                    assert_eq!(&*cards[0][0].answer, "Ship product");
                    assert_eq!(cards[0][0].choice, Some(1));
                }
            }
        }
        // Another chat in front: this card waits.
        assert_eq!(morph.stage("other", &open), Stage::Away);
        // A newer turn took over without the answer landing: let go.
        let mut superseded = open.clone();
        superseded.push(assistant("b", MessageStatus::Streaming, Vec::new()));
        assert_eq!(morph.stage("chat", &superseded), Stage::Done);
        // A transcript still loading proves nothing.
        assert_eq!(morph.stage("chat", &[]), Stage::Composer);
        // An older unanswered question the composer no longer serves keeps
        // its chip.
        let rows = chat_rows(&superseded, false);
        assert_eq!(answered_of(&rows), Some((false, Vec::new())));
    }

    fn prepare(
        worker: &mut TranscriptPreparation,
        frame: TranscriptFrame,
        baseline: Option<TranscriptBaseline>,
    ) -> Arc<PreparedTranscript> {
        worker
            .prepare(&TranscriptUpdate {
                frame,
                context_usage: None,
                thread_goal: None,
                rewind: None,
                replay_baseline: baseline,
                rejected_sends: Vec::new(),
            })
            .unwrap()
    }

    fn ids(rows: &[Row]) -> Vec<(SharedString, u64)> {
        rows.iter()
            .map(|row| (row.id.clone(), row.version))
            .collect()
    }

    #[test]
    fn intern_standalone_reaction_belongs_to_the_previous_owner_message() {
        for (status, text, expected) in [
            (MessageStatus::Complete, "👍", true),
            (MessageStatus::Complete, "❤️", true),
            (MessageStatus::Complete, "👍 Done", false),
            (MessageStatus::Complete, "ok", false),
            (MessageStatus::Streaming, "👍", false),
        ] {
            let entries = [
                user("u", "q", "ok"),
                assistant("a", status, vec![text_part("p", text)]),
            ];
            let mut model = RowModel::default();
            feed(&mut model, &entries, Some(&baseline(&entries)));
            assert_eq!(model.rows().len(), 2, "ordinary chats keep emoji messages");
            let mut coordinator = RowModel::default();
            coordinator.update(RowSource {
                entries: &entries,
                unrun: &[],
                echoes: &[],
                prepared: None,
                baseline: Some(&baseline(&entries)),
                compact: false,
                coordinator: true,
                open_question_in_composer: false,
                answer_in_flight: None,
                authoritative_empty: false,
                last_elapsed: &HashMap::new(),
                fold_open: &|_| false,
                now: Instant::now(),
            });
            let rows = coordinator.rows();
            assert_eq!(rows.len(), if expected { 1 } else { 2 });
            assert!(matches!(&rows[0].kind, RowKind::User { agent_reaction, .. }
                if *agent_reaction == expected.then_some(text)));
        }
    }

    #[test]
    fn intern_keeps_progress_text_across_tools_and_completion() {
        for status in [MessageStatus::Streaming, MessageStatus::Complete] {
            let entries = [assistant(
                "work",
                status,
                vec![
                    text_part("start", "I’ll check the current layout."),
                    tool_part("read", "pwd"),
                    text_part("result", "The review is ready."),
                ],
            )];
            let prepared = prepare(
                &mut TranscriptPreparation::default(),
                TranscriptFrame::reset(&entries),
                None,
            );
            for prepared in [None, Some(prepared.as_ref())] {
                let mut model = RowModel::default();
                model.update(RowSource {
                    entries: &entries,
                    unrun: &[],
                    echoes: &[],
                    prepared,
                    baseline: None,
                    compact: true,
                    coordinator: true,
                    open_question_in_composer: false,
                    answer_in_flight: None,
                    authoritative_empty: false,
                    last_elapsed: &HashMap::new(),
                    fold_open: &|_| false,
                    now: Instant::now(),
                });
                assert_eq!(model.rows().len(), 2);
                assert!(model.rows().iter().all(Row::is_reply_text));
            }
        }
    }

    #[test]
    fn intern_folds_only_short_progress_past_the_first_few() {
        let mut parts = vec![];
        for n in 1..=6 {
            let text = if n == 5 {
                format!("Finding five. {}", "It matters a lot. ".repeat(40))
            } else {
                format!("Step {n}.\n\nMore on {n}.")
            };
            parts.push(text_part(&format!("t{n}"), &text));
            parts.push(tool_part(&format!("c{n}"), "pwd"));
        }
        let show = |parts: &[MessagePart]| {
            let entries = [assistant("work", MessageStatus::Complete, parts.to_vec())];
            let mut model = RowModel::default();
            model.update(RowSource {
                entries: &entries,
                unrun: &[],
                echoes: &[],
                prepared: None,
                baseline: None,
                compact: true,
                coordinator: true,
                open_question_in_composer: false,
                answer_in_flight: None,
                authoritative_empty: false,
                last_elapsed: &HashMap::new(),
                fold_open: &|_| false,
                now: Instant::now(),
            });
            model.rows().to_vec()
        };
        let folded = |rows: &[Row]| {
            rows.iter()
                .find_map(|row| match &row.kind {
                    RowKind::ToolGroup { tools, .. } => Some(tools.len()),
                    _ => None,
                })
                .unwrap_or(0)
        };
        // Nothing after the last step yet: what it said last stays in view,
        // so only one message could fold.
        assert_eq!(folded(&show(&parts)), 0);
        parts.push(text_part("answer", "All done."));
        let rows = show(&parts);
        // Four and six fold where four was; the long fifth stays.
        assert_eq!(folded(&rows), 2);
        assert!(matches!(rows[6].kind, RowKind::ToolGroup { .. }));
        assert_eq!(rows.len(), 6 + 1 + 1 + 1);
        assert!(rows.last().unwrap().is_reply_text());
        // A plain answer of many parts is not progress.
        let answer: Vec<_> = (0..8)
            .map(|n| text_part(&format!("a{n}"), "Part of the answer."))
            .collect();
        assert_eq!(folded(&show(&answer)), 0);
    }

    /// What an Intern's chat shows of `parts`, top to bottom, in every way it
    /// is built: as one view follows the turn to its end, and in a view
    /// opened later, from the rows the worker prepared or without them.
    fn intern_lines(parts: &[MessagePart]) -> Vec<Vec<String>> {
        let line = |row: &Row| match &row.kind {
            RowKind::Markdown { .. } | RowKind::LiveMarkdown { .. } => {
                part_prefix(&row.id).rsplit('#').next().unwrap().to_owned()
            }
            RowKind::InputChip { .. } => "card".to_owned(),
            RowKind::InternOutcome { label, .. } => label.to_string(),
            RowKind::ToolGroup { tools, .. } if is_folded_progress(tools) => {
                format!("{} folded", tools.len())
            }
            _ => panic!("unexpected row {}", row.id),
        };
        let mut lines = vec![];
        for compact in [false, true] {
            let mut show = |model: &mut RowModel, status, prepared: bool| {
                let entries = [assistant("turn", status, parts.to_vec())];
                let worker = prepared.then(|| {
                    let reset = TranscriptFrame::reset(&entries);
                    prepare(&mut TranscriptPreparation::default(), reset, None)
                });
                model.update(RowSource {
                    entries: &entries,
                    unrun: &[],
                    echoes: &[],
                    prepared: worker.as_deref(),
                    baseline: None,
                    compact,
                    coordinator: true,
                    open_question_in_composer: true,
                    answer_in_flight: None,
                    authoritative_empty: false,
                    last_elapsed: &HashMap::new(),
                    fold_open: &|_| false,
                    now: Instant::now(),
                });
                lines.push(model.rows().iter().map(line).collect());
            };
            for prepared in [false, true] {
                let mut followed = RowModel::default();
                show(&mut followed, MessageStatus::Streaming, prepared);
                show(&mut followed, MessageStatus::Complete, prepared);
                show(&mut RowModel::default(), MessageStatus::Complete, prepared);
            }
        }
        lines
    }
    fn asked(id: &str) -> MessagePart {
        let mut card = question_part(true, vec![]);
        if let MessagePart::Input {
            id: part,
            request_id,
            ..
        } = &mut card
        {
            *part = format!("in-{id}");
            *request_id = id.to_owned();
        }
        card
    }
    fn intern_action(id: &str, action: &str) -> MessagePart {
        let mut part = tool_part(id, "pwd");
        if let MessagePart::Tool { call, .. } = &mut part {
            *call = ToolCall::Mcp {
                server: "zuse".into(),
                tool: "intern_command".into(),
                input: Some(serde_json::json!({"action":{"type":action}})),
            };
        }
        part
    }

    /// Once the turn ended, what an Intern wrote between its questions stood
    /// above all of them (2026-12-24: one, two, both cards, three).
    #[test]
    fn an_interns_turn_keeps_its_order_when_it_ends() {
        let said = |id: &str| text_part(id, id);
        let plain = [
            said("one"),
            asked("tea"),
            said("two"),
            asked("milk"),
            said("three"),
        ];
        for lines in intern_lines(&plain) {
            assert_eq!(lines, ["one", "card", "two", "card", "three"]);
        }
        // Its handoffs too, each where it happened; other calls stay out.
        let worked = [
            tool_part("read", "ls"),
            said("one"),
            intern_action("issue", "createIssue"),
            asked("tea"),
            tool_part("look", "pwd"),
            intern_action("thread", "delegate"),
            said("two"),
        ];
        for lines in intern_lines(&worked) {
            let expected = [
                "one",
                "Created an issue",
                "card",
                "Delegated to a thread",
                "two",
            ];
            assert_eq!(lines, expected);
        }
    }

    /// The short messages that fold together do so on their side of a card.
    #[test]
    fn intern_progress_never_folds_past_a_question() {
        let mut parts = vec![];
        for n in 1..=9 {
            parts.push(text_part(&format!("t{n}"), &format!("Step {n}.")));
            parts.push(tool_part(&format!("c{n}"), "pwd"));
            if n == 6 {
                parts.push(asked("go-on"));
            }
        }
        parts.push(text_part("end", "Done."));
        for lines in intern_lines(&parts) {
            let expected = ["t1", "t2", "t3", "3 folded", "card", "3 folded", "end"];
            assert_eq!(lines, expected);
        }
    }

    #[test]
    fn intern_reply_remeasures_the_join_when_another_paragraph_arrives() {
        let mut model = RowModel::default();
        let entries = [assistant(
            "answer",
            MessageStatus::Streaming,
            vec![text_part(
                "message",
                "First paragraph.\n\nSecond paragraph.",
            )],
        )];
        feed(&mut model, &entries, Some(&baseline(&entries)));
        let mut both = model.rows().to_vec();
        assert_eq!(both.len(), 2);
        let mut first = both[..1].to_vec();
        coordinator_rows(&mut first);
        coordinator_rows(&mut both);
        assert_eq!(first[0].id, both[0].id);
        assert_ne!(first[0].version, both[0].version);
        assert!(both.iter().all(Row::is_reply_text));
    }

    /// A "Delegated to a thread" row names the thread it started, so it
    /// opens that thread beside the Intern's chat.
    #[test]
    fn a_delegated_row_names_the_thread_it_started() {
        let mut part = tool_part("thread", "pwd");
        if let MessagePart::Tool { call, .. } = &mut part {
            *call = ToolCall::Mcp {
                server: "zuse".into(),
                tool: "intern_command".into(),
                input: Some(serde_json::json!({"action":{"type":"delegate",
                    "worker":{"chatId":"zapper-worker-7","objective":"Audit"}}})),
            };
        }
        let entry = assistant("thread", MessageStatus::Complete, vec![part]);
        let mut rows = rows_for_entry(&entry, false, false, &mut |_, _| unreachable!());
        coordinator_rows(&mut rows);
        match &rows[..] {
            [row] => match &row.kind {
                RowKind::InternOutcome { label, thread } => {
                    assert_eq!(label.to_string(), "Delegated to a thread");
                    assert_eq!(thread.as_deref(), Some("zapper-worker-7"));
                }
                _ => panic!("unexpected row"),
            },
            _ => panic!("one row"),
        }
    }

    #[test]
    fn intern_chat_hides_routine_work_and_keeps_successful_handoffs() {
        let mut rows = vec![];
        for (id, action, failed) in [
            ("shell", None, false),
            ("issue", Some("createIssue"), false),
            ("thread", Some("delegate"), false),
            ("failed", Some("delegate"), true),
            ("update", Some("writeFile"), false),
        ] {
            let mut part = tool_part(id, "pwd");
            if let MessagePart::Tool { call, is_error, .. } = &mut part
                && let Some(action) = action
            {
                *call = ToolCall::Mcp {
                    server: "zuse".into(),
                    tool: "intern_command".into(),
                    input: Some(serde_json::json!({"action":{"type":action}})),
                };
                *is_error = failed;
            }
            let entry = assistant(id, MessageStatus::Complete, vec![part]);
            let mut built = rows_for_entry(&entry, false, false, &mut |_, _| unreachable!());
            coordinator_rows(&mut built);
            rows.extend(built);
        }
        let labels = rows
            .iter()
            .map(|row| match &row.kind {
                RowKind::InternOutcome { label, .. } => label.to_string(),
                _ => panic!("unexpected row"),
            })
            .collect::<Vec<_>>();
        assert_eq!(labels, ["Created an issue", "Delegated to a thread"]);
        let mut model = RowModel::default();
        let entries = [assistant(
            "reply",
            MessageStatus::Complete,
            vec![tool_part("read", "pwd"), text_part("result", "Ready")],
        )];
        feed(&mut model, &entries, Some(&baseline(&entries)));
        let mut chat = model.rows().to_vec();
        coordinator_rows(&mut chat);
        assert_eq!(chat.len(), 1);
        assert!(chat[0].turn_start);
        assert_eq!(chat[0].copy_text.as_deref(), Some("Ready"));
        assert!(model.rows().len() > chat.len());
    }

    #[test]
    fn switching_back_to_a_streaming_chat_reanimates_no_tool() {
        // Work the agent did while the chat was away lands as catch-up
        // batches, each with its own baseline, in the same streaming group.
        let mut model = RowModel::default();
        let cached = vec![assistant(
            "tools",
            MessageStatus::Streaming,
            vec![tool_part("call", "pwd")],
        )];
        feed(&mut model, &cached, Some(&baseline(&cached)));
        assert_eq!(starts(&model, "tools#g0"), [false]);
        let mut batch = cached.clone();
        for ids in [["away-1", "away-2"], ["away-3", "away-4"]] {
            batch[0]
                .parts
                .extend(ids.map(|id| tool_part(id, "git status")));
            feed(&mut model, &batch, Some(&baseline(&batch)));
            assert!(starts(&model, "tools#g0").iter().all(|s| !s));
            assert!(!header_animates(&model, "tools#g0"));
        }
        // Once caught up, a genuinely new tool still gets its entrance.
        let caught_up = baseline(&batch);
        feed(&mut model, &batch, Some(&caught_up));
        batch[0].parts.push(tool_part("live", "git diff"));
        feed(&mut model, &batch, Some(&caught_up));
        assert_eq!(
            starts(&model, "tools#g0"),
            [false, false, false, false, false, true]
        );
        assert!(!header_animates(&model, "tools#g0"));
    }

    #[test]
    fn compact_mode_shares_the_prepared_rows() {
        let mut worker = TranscriptPreparation::default();
        let mut entries = vec![
            assistant("a", MessageStatus::Complete, vec![text_part("p", "Done.")]),
            assistant(
                "b",
                MessageStatus::Streaming,
                vec![tool_part("t", "pwd"), text_part("p", "Working")],
            ),
        ];
        let prepared = prepare(&mut worker, TranscriptFrame::reset(&entries), None);
        let mut model = RowModel::default();
        let frame = |compact, prepared| Frame {
            entries: &entries,
            prepared: Some(prepared),
            compact,
            ..Frame::default()
        };

        FORBID_ROW_PREPARATION.with(|flag| flag.set(true));
        apply(&mut model, frame(false, &prepared));
        let plain = ids(model.rows());
        FORBID_ROW_PREPARATION.with(|flag| flag.set(false));
        apply(&mut model, frame(true, &prepared));
        let compact = ids(model.rows());
        assert_ne!(plain, compact, "compact mode reused the other split");
        // Both splits are cached now: flipping back and forth builds nothing.
        FORBID_ROW_PREPARATION.with(|flag| flag.set(true));
        apply(&mut model, frame(false, &prepared));
        assert_eq!(ids(model.rows()), plain);
        apply(&mut model, frame(true, &prepared));
        assert_eq!(ids(model.rows()), compact);
        FORBID_ROW_PREPARATION.with(|flag| flag.set(false));

        // New text for `b` reaches compact rows through the next preparation.
        let previous = entries.clone();
        entries[1].parts[1] = text_part("p", "Working on it");
        let next = prepare(&mut worker, diff_transcript(&previous, &entries), None);
        let change = apply(
            &mut model,
            Frame {
                entries: &entries,
                prepared: Some(&next),
                compact: true,
                ..Frame::default()
            },
        );
        let (range, _) = change.splice.expect("stale compact rows");
        assert!(range.start >= 1, "the unchanged entry was rebuilt");
    }

    #[test]
    fn background_preparation_reuses_unchanged_rows_and_replaces_same_length_text() {
        let mut worker = TranscriptPreparation::default();
        let original = vec![
            assistant("a", MessageStatus::Complete, vec![text_part("p", "alpha")]),
            assistant("b", MessageStatus::Complete, vec![tool_part("t", "pwd")]),
        ];
        let first = prepare(
            &mut worker,
            TranscriptFrame::reset(&original),
            Some(TranscriptBaseline::capture(&original)),
        );
        let mut changed = original.clone();
        changed[0].parts = vec![text_part("p", "omega")];
        let next = prepare(&mut worker, diff_transcript(&original, &changed), None);
        assert!(Arc::ptr_eq(&first.rows["b"], &next.rows["b"]));
        assert!(!Arc::ptr_eq(&first.rows["a"], &next.rows["a"]));
        assert!(diff_rows(&first.rows["a"], &next.rows["a"]).is_some());
    }

    #[test]
    fn only_rows_that_came_or_went_are_spliced() {
        let entries = |ids: &[&str]| -> Vec<Row> {
            let entries: Vec<_> = ids
                .iter()
                .map(|id| assistant(id, MessageStatus::Complete, vec![text_part("p", id)]))
                .collect();
            let mut model = RowModel::default();
            apply(
                &mut model,
                Frame {
                    entries: &entries,
                    ..Frame::default()
                },
            );
            model.rows().to_vec()
        };
        let splices = |old: &[&str], new: &[&str]| {
            let old: Vec<_> = entries(old).iter().map(|row| row.id.clone()).collect();
            structural_splices(5, &old, &entries(new))
        };
        // Same rows, and a row swapped for another, stay in place.
        assert!(splices(&["a", "b"], &["a", "b"]).is_empty());
        assert!(splices(&["a", "b"], &["a", "c"]).is_empty());
        // Added at the end, added between, and removed.
        assert_eq!(splices(&["a", "b"], &["a", "b", "c"]), [(7..7, 1)]);
        assert_eq!(splices(&["a", "b"], &["a", "x", "y", "b"]), [(6..6, 2)]);
        assert_eq!(splices(&["a", "b", "c"], &["a", "c"]), [(6..7, 0)]);
        // Several places at once, and a row that moved.
        assert_eq!(
            splices(&["a", "b", "c"], &["x", "a", "c", "d"]),
            [(5..5, 1), (6..7, 0), (8..8, 1)]
        );
        assert_eq!(splices(&["a", "b"], &["b", "a"]), [(5..6, 0), (7..7, 1)]);
    }

    #[test]
    fn echoes_follow_the_transcript_and_show_once() {
        let mut model = RowModel::default();
        let entries = vec![assistant(
            "a",
            MessageStatus::Complete,
            vec![text_part("p", "Hi.")],
        )];
        // A local send echoes as `t0`; a cloud steer under `text:{id}`.
        let mut echoes = vec![user("m1", "t0", "hello"), user("m2", "text:m2", "steer")];
        fn frame<'a>(
            entries: &'a [SessionMessageEntry],
            echoes: &'a [SessionMessageEntry],
        ) -> Frame<'a> {
            Frame {
                entries,
                echoes,
                ..Frame::default()
            }
        }
        apply(&mut model, frame(&entries, &echoes));
        let owners: Vec<&str> = model.rows().iter().map(|r| r.entry_id.as_ref()).collect();
        assert_eq!(owners, ["a", "m1", "m2"]);

        // After upload the echo is replaced under the same id.
        echoes[0] = user("m1", "t0", "hello ![shot](https://example.com/a.png)");
        let change = apply(&mut model, frame(&entries, &echoes));
        assert!(
            change.splice.is_some(),
            "the uploaded echo kept its old rows"
        );

        // The host's copy can land before the echo is dropped (an echo built
        // after admission): the message shows once, from the transcript.
        let mut confirmed = entries.clone();
        confirmed.push(user(
            "m1",
            "text:m1",
            "hello ![shot](https://example.com/a.png)",
        ));
        apply(&mut model, frame(&confirmed, &echoes));
        let owners: Vec<&str> = model.rows().iter().map(|r| r.entry_id.as_ref()).collect();
        assert_eq!(owners, ["a", "m1", "m2"]);
    }
}
