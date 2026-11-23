//! Who used the workspace's machine minutes and on what. Usage items are
//! aggregated client-side: "You" keeps the signed-in account's items, "Team"
//! keeps all of them, and either can be split by usage kind or by member.
use super::pages::Kind;
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    You,
    #[default]
    Team,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Split {
    #[default]
    Kind,
    Member,
}

/// One horizontal bar of the breakdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slice {
    pub key: String,
    pub label: String,
    pub amount: i64,
    /// The slice is the signed-in account's own usage.
    pub you: bool,
    pub kind: Option<Kind>,
}

/// Whether an item belongs in the scope. Without a known viewer, "You" is empty.
pub(super) fn in_scope(item: &BillingUsageItem, scope: Scope, viewer: Option<&str>) -> bool {
    scope == Scope::Team || viewer.is_some_and(|v| item.creator_user_id.as_deref() == Some(v))
}

/// Short, stable label for a member whose name is not visible here.
fn fallback_member(id: &str) -> String {
    let short: String = id
        .rsplit(['-', '_', ':'])
        .next()
        .unwrap_or(id)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(4)
        .collect();
    if short.is_empty() {
        "Member".into()
    } else {
        format!("Member {short}")
    }
}

/// How a usage line names who created it: their name, "You", or a short fallback.
pub(super) fn member_label(
    membership: Option<&str>,
    user: Option<&str>,
    viewer: Option<&str>,
    members: &[(String, String)],
) -> Option<String> {
    let you = viewer.is_some() && user == viewer;
    let named = membership
        .and_then(|id| members.iter().find(|(m, _)| m == id))
        .map(|(_, name)| name.clone());
    match (named, you) {
        (Some(name), true) => Some(format!("{name} (you)")),
        (Some(name), false) => Some(name),
        (None, true) => Some("You".into()),
        (None, false) => membership.or(user).map(fallback_member),
    }
}

pub fn slices(
    items: &[BillingUsageItem],
    scope: Scope,
    split: Split,
    viewer: Option<&str>,
    members: &[(String, String)],
) -> Vec<Slice> {
    measured_slices(
        items,
        scope,
        split,
        viewer,
        members,
        super::pages::entry_minutes,
    )
}

pub(super) fn measured_slices(
    items: &[BillingUsageItem],
    scope: Scope,
    split: Split,
    viewer: Option<&str>,
    members: &[(String, String)],
    measure: impl Fn(&BillingUsageItem) -> i64,
) -> Vec<Slice> {
    let mut groups: BTreeMap<String, Slice> = BTreeMap::new();
    for item in items.iter().filter(|i| in_scope(i, scope, viewer)) {
        let amount = measure(item).max(0);
        let you = viewer.is_some_and(|v| item.creator_user_id.as_deref() == Some(v));
        let (key, label, kind) = match split {
            Split::Kind => {
                let kind = Kind::of(item);
                (format!("{kind:?}"), kind.label().to_owned(), Some(kind))
            }
            Split::Member => {
                let key = item
                    .creator_membership_id
                    .clone()
                    .or_else(|| item.creator_user_id.clone().map(|u| format!("user:{u}")))
                    .unwrap_or_else(|| "unattributed".into());
                let label = member_label(
                    item.creator_membership_id.as_deref(),
                    item.creator_user_id.as_deref(),
                    viewer,
                    members,
                )
                .unwrap_or_else(|| "Workspace".into());
                (key, label, None)
            }
        };
        let slice = groups.entry(key.clone()).or_insert(Slice {
            key,
            label,
            amount: 0,
            you: false,
            kind,
        });
        slice.amount += amount;
        slice.you |= you;
    }
    let mut out: Vec<Slice> = groups.into_values().collect();
    out.sort_by(|a, b| b.amount.cmp(&a.amount).then(a.label.cmp(&b.label)));
    out
}

/// Compact segmented control built from settings choices, sized for a
/// section header (28px).
pub(super) fn segmented<T: 'static, V: Copy + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    options: &[(V, &'static str, &'static str)],
    selected: V,
    to_action: fn(V) -> Action,
    cx: &mut Context<T>,
    act: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> Stateful<Div> {
    let mut group = div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(label)
        .flex()
        .flex_none()
        .items_center()
        .p(px(2.))
        .rounded(px(8.))
        .border_1()
        .border_color(palette::rgb(BORDER).opacity(0.6))
        .bg(s::frame_bg());
    for &(value, option_id, text) in options {
        let on = value == selected;
        group = group.child(
            s::choice(option_id, text, on)
                .h(px(22.))
                .px(px(8.))
                .flex()
                .items_center()
                .whitespace_nowrap()
                .text_size(px(11.))
                .when(on, |v| v.bg(palette::rgb(crate::shell::BG)))
                .on_click(
                    cx.listener(move |this, _, window, cx| act(this, to_action(value), window, cx)),
                ),
        );
    }
    group
}

fn member_color(you: bool) -> Hsla {
    if you {
        kit::accent()
    } else {
        palette::tone(
            hsla(190. / 360., 0.5, 0.55, 1.),
            hsla(190. / 360., 0.55, 0.42, 1.),
        )
    }
}

fn kind_glyph(kind: Kind) -> &'static str {
    match kind {
        Kind::Tasks => "monitor",
        Kind::Builds => "refresh",
        Kind::Storage => "archive-minimalistic",
    }
}

/// One line per slice, most used first: who or what, a dithered meter of
/// its share (or of the member's limit, when limits are set), the amount
/// and the share. Numbers never wrap.
pub(super) fn rows(
    list: &[Slice],
    split: Split,
    limits: Option<&zuse_protocol::cloud_billing::MemberLimits>,
    members: &[(String, String)],
) -> Div {
    use zuse_model::cloud_billing::grouped;
    let total: i64 = list.iter().map(|s| s.amount).sum();
    let mut body = div().flex().flex_col();
    if list.is_empty() {
        return body.child(kit::row_item(
            true,
            None,
            "No usage in this view yet",
            "",
            None,
        ));
    }
    for (i, slice) in list.iter().enumerate() {
        let (leading, color) = match (split, slice.kind) {
            (Split::Kind, Some(kind)) => (
                kit::icon_tile(kind_glyph(kind), 24.).into_any_element(),
                kind.color(),
            ),
            _ => (
                super::member_limits::avatar(&slice.key, &slice.label, 24.).into_any_element(),
                member_color(slice.you),
            ),
        };
        let part = if total > 0 {
            slice.amount as f32 / total as f32
        } else {
            0.
        };
        let share = super::pages::percent(part);
        let limit = limits
            .filter(|_| split == Split::Member)
            .and_then(|limits| super::member_limits::limit_for(limits, members, &slice.key));
        let (fraction, figure, meter_color) = match limit
            .as_ref()
            .and_then(|row| row.limit_machine_minutes.map(|max| (row, max)))
        {
            Some((row, max)) => (
                if max > 0 {
                    (slice.amount as f32 / max as f32).clamp(0., 1.)
                } else {
                    1.
                },
                format!("{} / {} min", grouped(slice.amount), grouped(max)),
                if row.limited {
                    s::destructive_text()
                } else {
                    color
                },
            ),
            None => (part, format!("{} min", grouped(slice.amount)), color),
        };
        let paused = limit.as_ref().is_some_and(|row| row.limited);
        body = body.child(
            s::row(i == 0)
                .id(SharedString::from(format!("usage-slice-{}", slice.key)))
                .role(Role::Group)
                .aria_label(SharedString::from(format!(
                    "{}: {figure}, {share}",
                    slice.label
                )))
                .flex_nowrap()
                .child(leading)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .min_w_0()
                                .child(s::title_text(slice.label.clone()).truncate())
                                .when(paused, |v| v.child(kit::pill("Paused", kit::Tone::Attention))),
                        )
                        .child(kit::meter_colored(fraction.max(if slice.amount > 0 { 0.01 } else { 0. }), 4., meter_color)),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_baseline()
                        .gap(px(12.))
                        .whitespace_nowrap()
                        .child(
                            div()
                                .min_w(px(112.))
                                .text_right()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette::rgb(TEXT))
                                .child(figure),
                        )
                        .child(
                            div()
                                .w(px(32.))
                                .text_right()
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(palette::rgb(MUTED))
                                .child(share),
                        ),
                ),
        );
    }
    body
}

#[cfg(test)]
mod tests {
    use super::{Kind, Scope, Split, slices};
    use zuse_protocol::cloud_billing::BillingUsageItem;
    fn item(member: &str, user: &str, kind: &str, minutes: i64) -> BillingUsageItem {
        BillingUsageItem {
            awake_ms: None,
            machine_rate: None,
            machine_minutes: Some(minutes),
            workspace_id: None,
            creator_user_id: Some(user.into()),
            creator_membership_id: Some(member.into()),
            entry_id: format!("{member}-{kind}-{minutes}"),
            resource_kind: kind.into(),
            usage_kind: None,
            resource_id: "r".into(),
            provider: "boxd".into(),
            provider_execution_id: None,
            started_at: 0,
            ended_at: 1,
            vcpu_count: 2,
            memory_mib: 4096,
            provider_cost_micros: minutes * 595,
            status: "confirmed".into(),
        }
    }
    #[test]
    fn cloud_billing_team_usage_splits_machine_minutes_by_member_and_kind() {
        let items = [
            item("owner", "alice", "workspace", 300),
            item("owner", "alice", "build", 200),
            item("admin", "bruno", "workspace", 700),
            item("1a2b3c4d", "chen", "build", 50),
        ];
        let members = [("admin".to_owned(), "Bruno Silva".to_owned())];
        let team = slices(&items, Scope::Team, Split::Member, Some("alice"), &members);
        assert_eq!(team[0].label, "Bruno Silva");
        assert_eq!((team[1].label.as_str(), team[1].amount), ("You", 500));
        assert!(team[1].you);
        assert_eq!(team[2].label, "Member 1a2b");
        let mine = slices(&items, Scope::You, Split::Kind, Some("alice"), &members);
        assert_eq!(mine.len(), 2);
        assert_eq!(mine[0].kind, Some(Kind::Tasks));
        assert_eq!(mine[1].kind, Some(Kind::Builds));
        assert!(slices(&items, Scope::You, Split::Kind, None, &[]).is_empty());
    }
}
