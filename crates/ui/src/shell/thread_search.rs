//! Scored thread search for the command palette, modeled on the mobile
//! workspace view's `score_row` (`zuse_client`): every query word must match
//! some field; a match scores its field's weight, plus half again when it
//! starts a word. Archived threads score half, and ties go to the most
//! recently active thread.

/// Field weights: a title hit outranks any number of metadata hits.
const TITLE: u32 = 100;
const PROJECT: u32 = 40;
const BRANCH: u32 = 30;
const DEVICE: u32 = 20;
const PULL_REQUEST: u32 = 20;

/// The searchable text of one thread.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct ThreadFields<'a> {
    pub title: &'a str,
    pub project: &'a str,
    pub branch: &'a str,
    pub device: &'a str,
    /// Number, title and refs of the thread's pull request.
    pub pull_request: &'a str,
    pub archived: bool,
}

/// Thread-management filters typed into search (`is:settled`, `is:snoozed`,
/// `is:quiet`, `is:active`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttentionFilter {
    Settled,
    Snoozed,
    /// Settled or snoozed.
    Quiet,
    Active,
}

impl AttentionFilter {
    pub(super) fn matches(self, state: zuse_protocol::AttentionState) -> bool {
        use zuse_protocol::AttentionState as S;
        match self {
            Self::Settled => state == S::Settled,
            Self::Snoozed => matches!(state, S::Snoozed { .. }),
            Self::Quiet => state.quiet(),
            Self::Active => !state.quiet(),
        }
    }
}

/// Remove filter words from `terms`; the last one given wins.
pub(super) fn take_attention_filter(terms: &mut Vec<String>) -> Option<AttentionFilter> {
    let mut filter = None;
    terms.retain(|term| {
        let parsed = match term.as_str() {
            "is:settled" => AttentionFilter::Settled,
            "is:snoozed" => AttentionFilter::Snoozed,
            "is:quiet" => AttentionFilter::Quiet,
            "is:active" => AttentionFilter::Active,
            _ => return true,
        };
        filter = Some(parsed);
        false
    });
    filter
}

/// Lowercased whitespace-separated query words.
pub(super) fn search_terms(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// `None` when some term matches no field (or there are no terms).
pub(super) fn score_thread(fields: &ThreadFields, terms: &[String]) -> Option<u32> {
    if terms.is_empty() {
        return None;
    }
    let haystacks = [
        (fields.title.to_lowercase(), TITLE),
        (fields.project.to_lowercase(), PROJECT),
        (fields.branch.to_lowercase(), BRANCH),
        (fields.device.to_lowercase(), DEVICE),
        (fields.pull_request.to_lowercase(), PULL_REQUEST),
    ];
    let mut total = 0;
    for term in terms {
        total += haystacks
            .iter()
            .filter_map(|(haystack, weight)| field_score(haystack, term, *weight))
            .max()?;
    }
    Some(if fields.archived { total / 2 } else { total })
}

fn field_score(haystack: &str, term: &str, weight: u32) -> Option<u32> {
    let mut best = None;
    for (at, _) in haystack.match_indices(term) {
        let starts_word = haystack[..at]
            .chars()
            .next_back()
            .is_none_or(|previous| !previous.is_alphanumeric());
        if starts_word {
            return Some(weight + weight / 2);
        }
        best = Some(weight);
    }
    best
}

/// Best first: higher score, then more recent activity, then the caller's
/// order. Keeps at most `limit`.
pub(super) fn rank<T>(mut scored: Vec<(T, u32, i64)>, limit: usize) -> Vec<T> {
    scored.sort_by(|(_, score_a, active_a), (_, score_b, active_b)| {
        score_b.cmp(score_a).then(active_b.cmp(active_a))
    });
    scored.truncate(limit);
    scored.into_iter().map(|(item, _, _)| item).collect()
}
