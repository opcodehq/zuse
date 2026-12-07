//! Composer skill suggestions follow the desktop catalogue's names and compact rows.
use super::*;

pub(super) const ROW_HEIGHT: f32 = 32.;
const NAME_COLUMN: f32 = 0.34;
const HINT_COLUMN: f32 = 0.3;

pub(super) fn description(candidate: &InvocationCandidate) -> String {
    candidate
        .description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn input_hint(candidate: &InvocationCandidate) -> Option<String> {
    let hint = candidate.input_hint.as_ref()?;
    Some(hint.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The open catalogue reads alphabetically, commands ahead of skills, since
/// providers list a user's many skills ahead of their built-in commands.
pub(super) fn catalog_order(candidates: &mut [InvocationCandidate]) {
    candidates.sort_by_cached_key(|row| (row.invocation.prefix() == '$', row.name.to_lowercase()));
}

/// The row that opens the Skills section. Only the whole catalogue is grouped:
/// ranked results read best as one list.
pub(super) fn first_skill_row(
    query: &str,
    filtered: &[usize],
    candidates: &[InvocationCandidate],
) -> Option<usize> {
    if !query.is_empty() {
        return None;
    }
    let is_skill = |&ix: &usize| {
        candidates
            .get(ix)
            .is_some_and(|c| c.invocation.prefix() == '$')
    };
    filtered.iter().position(is_skill).filter(|&row| row > 0)
}

/// Prefer names, then descriptions; compact subsequences support abbreviated queries.
fn match_score(query: &str, value: &str) -> Option<(usize, usize)> {
    if value.starts_with(query) {
        return Some((0, 0));
    }
    if let Some(at) = value.find(query) {
        return Some((1, at));
    }
    let mut needle = query.chars();
    let mut next = needle.next()?;
    let mut first = None;
    let mut matched = 0;
    for (position, ch) in value.chars().enumerate() {
        if ch != next {
            continue;
        }
        let start = *first.get_or_insert(position);
        matched += 1;
        let Some(ch) = needle.next() else {
            let span = position - start + 1;
            return (matched * 10 >= span * 3).then_some((2, span - matched));
        };
        next = ch;
    }
    None
}

pub(super) fn filter(query: &str, candidates: &[InvocationCandidate]) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return (0..candidates.len()).collect();
    }
    let mut ranked: Vec<_> = candidates
        .iter()
        .enumerate()
        .filter_map(|(index, candidate)| {
            let name = match_score(&query, &candidate.name.to_lowercase())
                .map(|(kind, gap)| (kind, 0, gap));
            let detail = match_score(&query, &description(candidate).to_lowercase())
                .map(|(kind, gap)| (kind, 1, gap));
            name.into_iter()
                .chain(detail)
                .min()
                .map(|score| (score, index))
        })
        .collect();
    // Equal matches favor the shorter name: it is the closer one to the query.
    ranked.sort_by_key(|&(score, index)| (score, candidates[index].name.len(), index));
    ranked
        .into_iter()
        .take(50)
        .map(|(_, index)| index)
        .collect()
}

pub(super) fn row(
    theme: &Theme,
    candidate: &InvocationCandidate,
    selected: bool,
    index: usize,
) -> gpui::Stateful<gpui::Div> {
    let skill = candidate.invocation.prefix() == '$';
    let name = if skill {
        candidate.name.clone()
    } else {
        format!("/{}", candidate.name)
    };
    crate::popover::menu_row(theme, selected, format!("slash-result-{index}"))
        .id(("slash-result", index))
        .debug_selector(move || format!("slash-result-{index}"))
        .role(gpui::Role::ListBoxOption)
        .aria_selected(selected)
        .w_full()
        .h(px(ROW_HEIGHT))
        .min_h(px(ROW_HEIGHT))
        .max_h(px(ROW_HEIGHT))
        .flex_none()
        .overflow_hidden()
        .gap(px(12.))
        .rounded(px(8.))
        // A shared name column lines the descriptions up down the list.
        .child(
            div()
                .min_w_0()
                .w(gpui::relative(NAME_COLUMN))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .when(skill, |column| {
                    column.child(
                        crate::icons::icon(crate::icons::SKILL)
                            .size(px(14.))
                            .flex_none()
                            .text_color(theme.accent.opacity(0.75)),
                    )
                })
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .h(px(20.))
                        .font_family(theme.font_mono.clone())
                        .font_weight(gpui::FontWeight::NORMAL)
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .truncate()
                        .line_clamp(1)
                        .text_color(theme.text)
                        .child(name),
                ),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .h(px(16.))
                .text_size(px(12.))
                .line_height(px(16.))
                .truncate()
                .line_clamp(1)
                .text_color(theme.text_muted)
                .child(description(candidate)),
        )
        // Arguments matter once a row is chosen; on every row they would
        // crowd out the descriptions.
        .when_some(input_hint(candidate).filter(|_| selected), |row, hint| {
            row.child(
                div()
                    .min_w_0()
                    .max_w(gpui::relative(HINT_COLUMN))
                    .flex_none()
                    .h(px(16.))
                    .font_family(theme.font_mono.clone())
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .truncate()
                    .line_clamp(1)
                    .text_color(theme.text_muted)
                    .child(hint),
            )
        })
}
