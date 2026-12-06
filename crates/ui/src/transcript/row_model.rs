//! The transcript's row model. Entries, echoes, the replay baseline, compact
//! mode and fold pins go in; ordered rows, each tool's arrival and the veil
//! baseline come out. The background preparation and the UI thread build
//! rows through the same [`RowCache`], so an entry is built once per content
//! and mode wherever it is first needed.

use super::*;

/// Rows built for one entry under one key.
#[derive(Clone)]
pub(crate) struct CachedRows {
    key: RowKey,
    rows: Arc<Vec<Row>>,
}

/// Compact mode is part of every key: the row split differs by mode.
#[derive(Clone, PartialEq)]
struct RowKey {
    compact: bool,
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
            folds_turn(entry, key.compact),
            &mut |part, text| parse_for_row(streaming, part, text, live_parsers, tree_cache).0,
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
    fn historical(&mut self, prefix: &SessionMessageEntry, compact: bool) -> CachedRows {
        let key = RowKey {
            compact,
            basis: Basis::Content(entry_fingerprint(prefix, false)),
        };
        if let Some(cached) = self.historical.get(&prefix.id)
            && cached.key == key
        {
            return cached.clone();
        }
        let cached = CachedRows {
            key,
            rows: Arc::new(rows_for_entry(
                prefix,
                false,
                folds_turn(prefix, compact),
                &mut |_, text| Arc::new(parse_full(text)),
            )),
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
            cache.entries = prepared
                .rows
                .iter()
                .map(|(id, rows)| {
                    let key = RowKey {
                        compact: false,
                        basis: Basis::Frame,
                    };
                    let rows = rows.clone();
                    (id.clone(), CachedRows { key, rows })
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
        let key = RowKey {
            compact: false,
            basis: Basis::Frame,
        };
        let mut rows = HashMap::new();
        let mut historical = HashMap::new();
        let mut fully_historical = HashSet::new();
        let mut bytes = 0;
        for entry in &self.entries {
            rows.insert(entry.id.clone(), self.cache.rows(entry, false, key.clone()));
            if let Some(baseline) = &self.baseline {
                if baseline.covers(entry) {
                    fully_historical.insert(entry.id.clone());
                } else if let Some(prefix) = baseline.historical_entry(entry) {
                    historical.insert(entry.id.clone(), self.cache.historical(&prefix, false));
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
    /// Unconfirmed echoes, in send order. Shown after the entries.
    pub(super) echoes: &'a [SessionMessageEntry],
    pub(super) prepared: Option<&'a PreparedTranscript>,
    pub(super) baseline: Option<&'a Arc<zuse_doc::TranscriptBaseline>>,
    pub(super) compact: bool,
    /// The host confirmed this transcript is empty.
    pub(super) authoritative_empty: bool,
    /// Last live elapsed seconds per assistant entry, for turns that settle
    /// before their `duration_ms` lands.
    pub(super) last_elapsed: &'a HashMap<String, i64>,
    /// Whether a work fold shows its body rows.
    pub(super) fold_open: &'a dyn Fn(&SharedString) -> bool,
    pub(super) now: Instant,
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
    /// Settled turns' worked duration in seconds, by entry id.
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

    /// Fixture rows for viewport tests that need no transcript behind them.
    #[cfg(test)]
    pub(super) fn rows_mut(&mut self) -> &mut Vec<Row> {
        &mut self.rows
    }

    pub(super) fn arrival(&self, row_id: &str) -> Option<&ToolArrival> {
        self.arrivals.get(row_id)
    }

    #[cfg(test)]
    pub(super) fn arrivals(&self) -> impl Iterator<Item = &ToolArrival> {
        self.arrivals.values()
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
                let key = RowKey {
                    compact: source.compact,
                    basis: Basis::Content(entry_fingerprint(&prefix, false)),
                };
                let built = match source
                    .prepared
                    .and_then(|p| p.historical.get(&entry.id))
                    .filter(|cached| cached.key == key)
                {
                    Some(cached) => cached.rows.clone(),
                    None => self.cache.historical(&prefix, source.compact).rows,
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
        let mut rows = Vec::new();
        for (entry, pending) in source
            .entries
            .iter()
            .map(|entry| (entry, false))
            .chain(echoes.map(|echo| (echo, true)))
        {
            let prepared = source
                .prepared
                .filter(|_| !pending)
                .and_then(|p| p.rows.get(&entry.id));
            let built = match prepared {
                Some(prepared) if !source.compact => prepared.clone(),
                Some(prepared) => self.cache.rows(
                    entry,
                    false,
                    RowKey {
                        compact: true,
                        basis: Basis::Prepared(prepared.clone()),
                    },
                ),
                None => self.cache.rows(
                    entry,
                    pending,
                    RowKey {
                        compact: source.compact,
                        basis: Basis::Content(entry_fingerprint(entry, pending)),
                    },
                ),
            };
            let mut entry_rows = built.to_vec();
            if let Some(secs) = worked_secs(entry, source.last_elapsed) {
                // A settled turn's duration rides on its fold header and the
                // reply's timestamp strip.
                self.worked_secs.insert(entry.id.clone().into(), secs);
                for row in &mut entry_rows {
                    if let RowKind::ToolGroup {
                        worked_secs,
                        compact_shell: true,
                        ..
                    } = &mut row.kind
                    {
                        *worked_secs = Some(secs);
                    }
                }
            }
            // A closed work fold hides its body rows.
            entry_rows.retain(|row| {
                row.compact_fold
                    .as_ref()
                    .is_none_or(|fold| (source.fold_open)(fold))
            });
            rows.extend(entry_rows);
        }
        // Departed entries leave the cache once it outgrows the transcript.
        if self.cache.entries.len() > source.entries.len() + source.echoes.len() {
            let shown: HashSet<&str> = source
                .entries
                .iter()
                .chain(source.echoes)
                .map(|e| e.id.as_str())
                .collect();
            self.cache.retain(|id| shown.contains(id));
        }
        rows
    }
}

fn worked_secs(entry: &SessionMessageEntry, last_elapsed: &HashMap<String, i64>) -> Option<i64> {
    if entry.role != MessageRole::Assistant || entry.status == Some(MessageStatus::Streaming) {
        return None;
    }
    if let Some(ms) = entry.duration_ms {
        return (ms > 0).then_some((ms / 1000).max(1));
    }
    last_elapsed
        .get(&entry.id)
        .copied()
        .filter(|&secs| secs > 0)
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
            echoes: frame.echoes,
            prepared: frame.prepared,
            baseline: frame.baseline,
            compact: frame.compact,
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

    fn prepare(
        worker: &mut TranscriptPreparation,
        frame: TranscriptFrame,
        baseline: Option<TranscriptBaseline>,
    ) -> Arc<PreparedTranscript> {
        worker
            .prepare(&TranscriptUpdate {
                frame,
                context_usage: None,
                replay_baseline: baseline,
            })
            .unwrap()
    }

    /// A chat whose settled tool group was replayed on attach.
    fn replayed() -> (RowModel, Vec<SessionMessageEntry>) {
        let mut model = RowModel::default();
        let entries = vec![assistant(
            "tools",
            MessageStatus::Complete,
            vec![tool_part("call", "pwd")],
        )];
        feed(&mut model, &entries, None);
        (model, entries)
    }

    fn ids(rows: &[Row]) -> Vec<(SharedString, u64)> {
        rows.iter()
            .map(|row| (row.id.clone(), row.version))
            .collect()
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
    fn coalesced_live_updates_keep_the_replay_cutoff() {
        let (mut model, _) = replayed();
        let history = vec![assistant(
            "tools",
            MessageStatus::Streaming,
            vec![tool_part("call", "pwd"), tool_part("away", "ls")],
        )];
        let mut live = history.clone();
        live[0].parts.push(tool_part("live", "git diff"));
        live.push(assistant(
            "new-live-group",
            MessageStatus::Streaming,
            vec![tool_part("new", "git status")],
        ));
        // The baseline frame and the live frame after it land in one update.
        feed(&mut model, &live, Some(&baseline(&history)));
        assert_eq!(starts(&model, "tools#g0"), [false, false, true]);
        assert!(!header_animates(&model, "tools#g0"));
        assert_eq!(starts(&model, "new-live-group#g0"), [true]);
        assert!(header_animates(&model, "new-live-group#g0"));
    }

    #[test]
    fn interleaved_history_keeps_live_entrance_epochs() {
        let (mut model, _) = replayed();
        let mut entries = vec![assistant(
            "mixed",
            MessageStatus::Streaming,
            vec![tool_part("live-a", "pwd"), tool_part("live-b", "pwd")],
        )];
        feed(&mut model, &entries, None);
        let epochs = model.arrival("mixed#g0").unwrap().starts.clone();
        let header = model.arrival("mixed#g0").unwrap().header_started_at;
        assert!(epochs.iter().all(Option::is_some));
        // Older work arrives before and between the animating tools.
        entries[0].parts.insert(0, tool_part("old-a", "pwd"));
        entries[0].parts.insert(2, tool_part("old-b", "pwd"));
        let mut historical = entries.clone();
        historical[0].parts.retain(|p| p.id().starts_with("old"));
        feed(&mut model, &entries, Some(&baseline(&historical)));
        let arrival = model.arrival("mixed#g0").unwrap();
        assert_eq!(arrival.starts, vec![None, epochs[0], None, epochs[1]]);
        assert_eq!(arrival.header_started_at, header);
        // A further mixed frame animates only its new live tool.
        entries[0].parts.push(tool_part("old-c", "pwd"));
        historical[0].parts.push(tool_part("old-c", "pwd"));
        entries[0].parts.push(tool_part("live-c", "pwd"));
        feed(&mut model, &entries, Some(&baseline(&historical)));
        let arrival = model.arrival("mixed#g0").unwrap();
        assert_eq!(
            arrival.starts[..5],
            [None, epochs[0], None, epochs[1], None]
        );
        assert!(arrival.starts[5].is_some());
    }

    #[test]
    fn first_live_tool_after_an_empty_replay_animates() {
        let mut model = RowModel::default();
        let empty = Arc::new(TranscriptBaseline::default());
        feed(&mut model, &[], Some(&empty));
        let live = vec![assistant(
            "first",
            MessageStatus::Streaming,
            vec![tool_part("first-call", "pwd")],
        )];
        feed(&mut model, &live, Some(&empty));
        assert!(header_animates(&model, "first#g0"));
        assert_eq!(starts(&model, "first#g0"), [true]);
    }

    #[test]
    fn a_live_reset_without_baseline_is_not_history() {
        let (mut model, mut entries) = replayed();
        for ix in 0..5 {
            entries.push(assistant(
                &format!("live-{ix}"),
                MessageStatus::Streaming,
                vec![tool_part("call", "pwd")],
            ));
        }
        feed(&mut model, &entries, None);
        for ix in 0..5 {
            let row = format!("live-{ix}#g0");
            assert!(header_animates(&model, &row));
            assert_eq!(starts(&model, &row), [true]);
        }
    }

    #[test]
    fn replayed_live_text_is_the_veil_baseline() {
        let mut model = RowModel::default();
        // The attach-time update is still empty; it must not use up the replay.
        feed(&mut model, &[], None);
        let mut entries = vec![assistant(
            "reply",
            MessageStatus::Streaming,
            vec![text_part("p", "Already streamed.")],
        )];
        feed(&mut model, &entries, None);
        let replayed = model.rows()[0].id.clone();
        assert!(model.veil_seeded(&replayed), "the existing reply faded in");
        entries[0].parts[0] = text_part("p", "Already streamed.\n\nNew paragraph.");
        feed(&mut model, &entries, None);
        let appended = model.rows().last().unwrap().id.clone();
        assert_ne!(appended, replayed);
        assert!(model.veil_seeded(&replayed));
        assert!(
            !model.veil_seeded(&appended),
            "a fresh append did not fade in"
        );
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
    fn unprepared_rows_follow_the_compact_flag() {
        let entries = vec![assistant(
            "b",
            MessageStatus::Streaming,
            vec![tool_part("t", "pwd"), text_part("p", "Working")],
        )];
        let mut model = RowModel::default();
        let frame = |compact| Frame {
            entries: &entries,
            compact,
            ..Frame::default()
        };
        apply(&mut model, frame(false));
        let plain = ids(model.rows());
        apply(&mut model, frame(true));
        assert_ne!(ids(model.rows()), plain);
        apply(&mut model, frame(false));
        assert_eq!(ids(model.rows()), plain, "compact rows outlived the mode");
    }

    #[test]
    fn historical_rows_are_built_once() {
        let mut worker = TranscriptPreparation::default();
        let opening = vec![assistant(
            "turn",
            MessageStatus::Streaming,
            vec![text_part("p", "Earlier text")],
        )];
        let opening_baseline = TranscriptBaseline::capture(&opening);
        prepare(
            &mut worker,
            TranscriptFrame::reset(&opening),
            Some(opening_baseline.clone()),
        );
        let mut grown = opening.clone();
        grown[0].parts[0] = text_part("p", "Earlier text and more");
        let first = prepare(&mut worker, diff_transcript(&opening, &grown), None);
        let mut more = grown.clone();
        more[0].parts[0] = text_part("p", "Earlier text and more still");
        let second = prepare(&mut worker, diff_transcript(&grown, &more), None);
        assert!(Arc::ptr_eq(
            &first.historical["turn"].rows,
            &second.historical["turn"].rows
        ));

        // The UI takes the prepared prefix instead of parsing it again.
        let mut model = RowModel::default();
        FORBID_ROW_PREPARATION.with(|flag| flag.set(true));
        apply(
            &mut model,
            Frame {
                entries: &more,
                prepared: Some(&second),
                baseline: Some(&Arc::new(opening_baseline)),
                ..Frame::default()
            },
        );
        FORBID_ROW_PREPARATION.with(|flag| flag.set(false));
        let live = model.rows()[0].id.clone();
        assert!(model.historical_markdown(&live).is_some());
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
