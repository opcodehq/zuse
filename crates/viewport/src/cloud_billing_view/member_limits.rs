//! Per-member monthly machine-minute limits of a workspace: a default for
//! every member and per-member overrides, off unless set. Shown as a section
//! on the Billing page and as "used of limit" meters in Usage → Team.
use super::*;
use crate::budgets::card::BudgetCard;
use zuse_model::cloud_billing::grouped;
use zuse_protocol::cloud_billing::MemberLimits;

/// One member's line: who, machine minutes used this period and the limit
/// that applies to them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitRow {
    pub membership_id: String,
    pub name: String,
    pub used_machine_minutes: i64,
    pub limit_machine_minutes: Option<i64>,
    /// The member has their own limit (which may be "no limit").
    pub custom: bool,
    /// The member reached their limit; their cloud computers are paused.
    pub limited: bool,
}

/// Every known member (roster first, in roster order) plus anyone with usage
/// or an override this period who is not in the roster. Pure, so the host
/// resolves `Action::EditMemberLimit(index)` against the same list.
pub fn limit_rows(limits: &MemberLimits, members: &[(String, String)]) -> Vec<LimitRow> {
    let mut ids: Vec<String> = members.iter().map(|(id, _)| id.clone()).collect();
    for id in limits
        .usage
        .iter()
        .map(|u| &u.membership_id)
        .chain(limits.overrides.iter().map(|o| &o.membership_id))
    {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids.into_iter()
        .map(|id| {
            let usage = limits.usage.iter().find(|u| u.membership_id == id);
            let limit = limits.limit_for(&id);
            let used = usage.map_or(0, |u| u.used_machine_minutes);
            LimitRow {
                name: members
                    .iter()
                    .find(|(m, _)| *m == id)
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| "Former member".into()),
                used_machine_minutes: used,
                limit_machine_minutes: limit,
                custom: limits.overrides.iter().any(|o| o.membership_id == id),
                limited: usage.map_or(limit == Some(0), |u| u.limited),
                membership_id: id,
            }
        })
        .collect()
}

/// Whether any limit is set, so Usage → Team measures members against them.
pub(super) fn any_limit(limits: &MemberLimits) -> bool {
    limits.default_machine_minutes.is_some()
        || limits.overrides.iter().any(|o| o.machine_minutes.is_some())
}

/// Machine minutes typed in a limit field: blank is "no limit".
pub fn parse_minutes(text: &str) -> Result<Option<i64>, ()> {
    let text = text.trim().replace(',', "");
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<i64>()
        .ok()
        .filter(|m| (0..=zuse_protocol::cloud_billing::MEMBER_LIMIT_MAX_MINUTES).contains(m))
        .map(Some)
        .ok_or(())
}

/// Whether the default field differs from the saved default.
pub fn default_dirty(limits: &MemberLimits, text: &str) -> bool {
    parse_minutes(text) != Ok(limits.default_machine_minutes)
}

/// Up to two initials, from the first two words (or the first two letters).
fn initials(name: &str) -> String {
    // "Alice (you)" is still Alice.
    let name = name.strip_suffix(" (you)").unwrap_or(name);
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let mut out = String::new();
    match words.as_slice() {
        [] => out.push('?'),
        [only] => out.extend(only.chars().take(2)),
        [first, second, ..] => {
            out.extend(first.chars().take(1));
            out.extend(second.chars().take(1));
        }
    }
    out.to_uppercase()
}

/// A member's monogram, in the same stable hues the Workspace page uses.
pub(super) fn avatar(seed: &str, name: &str, size: f32) -> Div {
    const HUES: [f32; 6] = [92., 150., 192., 36., 262., 330.];
    let hash = seed
        .bytes()
        .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    let h = HUES[hash as usize % HUES.len()] / 360.;
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px((size * 0.28).round()))
        .bg(palette::tone(
            hsla(h, 0.28, 0.24, 1.),
            hsla(h, 0.38, 0.88, 1.),
        ))
        .border_1()
        .border_color(palette::tone(
            hsla(h, 0.3, 0.34, 0.6),
            hsla(h, 0.3, 0.72, 0.6),
        ))
        .text_color(palette::tone(
            hsla(h, 0.55, 0.82, 1.),
            hsla(h, 0.45, 0.28, 1.),
        ))
        .text_size(px((size * 0.42).max(9.)))
        .line_height(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .child(initials(name))
}

/// A compact "used of limit" figure over a dithered meter, `width` wide.
/// Without a limit it reads "No limit" instead of a meter.
pub(super) fn usage_meter(used: i64, limit: Option<i64>, width: f32) -> Div {
    let figure = match limit {
        Some(limit) => format!("{} / {}", grouped(used), grouped(limit)),
        None => grouped(used),
    };
    div()
        .w(px(width))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_end()
                .gap(px(4.))
                .whitespace_nowrap()
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette::rgb(TEXT))
                        .child(figure),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(palette::rgb(MUTED))
                        .child("min"),
                ),
        )
        .child(match limit {
            Some(limit) => {
                let fraction = if limit > 0 {
                    (used as f32 / limit as f32).clamp(0., 1.)
                } else {
                    1.
                };
                let full = limit == 0 || used >= limit;
                kit::meter_colored(
                    fraction,
                    4.,
                    if full {
                        s::destructive_text()
                    } else {
                        kit::accent()
                    },
                )
                .into_any_element()
            }
            None => div()
                .text_right()
                .whitespace_nowrap()
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(palette::rgb(MUTED))
                .child("No limit")
                .into_any_element(),
        })
}

/// The minutes field of a limit row: the host's input and a unit.
fn minutes_field(input: AnyElement) -> Div {
    div()
        .w(px(150.))
        .h(px(28.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .px(px(9.))
        .rounded(px(7.))
        .border_1()
        .border_color(palette::rgb(BORDER))
        .bg(s::card_bg())
        .child(div().flex_1().min_w_0().child(input))
        .child(
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(palette::rgb(MUTED))
                .child("min / mo"),
        )
}

const TIP: &str = "Everyone shares the workspace's machine minutes. A member who reaches their monthly limit has only their own cloud computers paused; everyone else keeps working. Limits reset when the plan renews.";
const READ_ONLY_TIP: &str = "Everyone shares the workspace's machine minutes. A member who reaches their monthly limit has only their own cloud computers paused. Owners, admins and billing members can change limits.";

/// The ⋯ menu of one member row.
fn member_menu<T: 'static>(
    index: usize,
    row: &LimitRow,
    budgets: Option<&Entity<BudgetCard>>,
    open: bool,
    disabled: bool,
    cx: &mut Context<T>,
    act: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> Div {
    let mut trigger = div().relative().child(
        crate::cloud_settings::style::icon_button(
            ("member-limit-menu", index),
            "more-horizontal",
            format!("Limit options for {}", row.name),
            disabled,
            false,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            if !disabled {
                act(
                    this,
                    Action::LimitMenu((!open).then_some(index)),
                    window,
                    cx,
                )
            }
        })),
    );
    if open && !disabled {
        let mut items: Vec<(&'static str, &'static str, &'static str, Action)> = vec![(
            "member-limit-set",
            "pen",
            "Set limit…",
            Action::EditMemberLimit(index),
        )];
        if row.custom {
            items.push((
                "member-limit-default",
                "restart",
                "Use default",
                Action::MemberDefault(index),
            ));
        }
        if !(row.custom && row.limit_machine_minutes.is_none()) {
            items.push((
                "member-limit-none",
                "close",
                "No limit",
                Action::MemberNoLimit(index),
            ));
        }
        let mut menu = kit::menu_surface()
            .id(("member-limit-menu-list", index))
            .role(Role::Menu)
            .on_mouse_down_out(cx.listener(move |this, _, window, cx| {
                act(this, Action::LimitMenu(None), window, cx)
            }));
        for (id, glyph, label, action) in items {
            menu =
                menu.child(kit::menu_item((id, index), glyph, label, false).on_click(
                    cx.listener(move |this, _, window, cx| act(this, action, window, cx)),
                ));
        }
        // Their part of the workspace budget, on the same row and menu.
        if let Some(card) = budgets {
            let mut items = vec![("member-budget-set", "pen", "Set budget…", false)];
            if card.read(cx).has_budget(&row.membership_id) {
                items.push(("member-budget-remove", "close", "Remove budget", true));
            }
            for (id, glyph, label, remove) in items {
                let (card, member) = (card.clone(), row.membership_id.clone());
                menu = menu.child(kit::menu_item((id, index), glyph, label, false).on_click(
                    cx.listener(move |this, _, window, cx| {
                        act(this, Action::LimitMenu(None), window, cx);
                        card.update(cx, |card, cx| match remove {
                            true => card.remove_member(member.clone(), cx),
                            false => card.edit_member(member.clone(), cx),
                        });
                    }),
                ));
            }
        }
        trigger = trigger.child(
            div()
                .absolute()
                .right(px(0.))
                .top(relative(1.))
                .child(deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .offset(point(px(0.), px(4.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(menu),
                )),
        );
    }
    trigger
}

/// Billing → Member limits: the default for every member, then each member
/// with their minutes and budget against their limits and a ⋯ menu to change
/// them. Edits collect in place and save from the floating unsaved bar.
pub(super) fn card<T: 'static>(
    data: &Data<'_>,
    limits: &MemberLimits,
    [default_input, member_input]: [AnyElement; 2],
    cx: &mut Context<T>,
    act: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> Div {
    let manage = data.manage_limits;
    let busy = data.pending.limits;
    let disabled = busy || data.pending.loading;
    let mut body = div().flex().flex_col();
    let default_value = match limits.default_machine_minutes {
        Some(minutes) => format!("{} min / mo", grouped(minutes)),
        None => "No limit".into(),
    };
    body = body.child(kit::row_item(
        true,
        None,
        "Default per member",
        if manage {
            "Applies to members without their own limit. Blank for no limit."
        } else {
            "Applies to members without their own limit."
        },
        Some(if manage {
            minutes_field(default_input).into_any_element()
        } else {
            div()
                .whitespace_nowrap()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette::rgb(TEXT))
                .child(default_value)
                .into_any_element()
        }),
    ));
    let rows = limit_rows(limits, data.members);
    let mut member_input = Some(member_input);
    for (i, row) in rows.iter().enumerate() {
        let editing = manage && data.limit_member == Some(row.membership_id.as_str());
        let detail = match (row.custom, row.limit_machine_minutes) {
            (true, Some(_)) => "Own limit",
            (true, None) => "Own setting",
            (false, _) => "Workspace default",
        };
        let mut detail = detail.to_owned();
        let mut money = None;
        let mut spending = false;
        if let Some(card) = data.budgets.as_ref().filter(|_| manage) {
            let id = row.membership_id.as_str();
            card.update(cx, |card, cx| {
                spending = card.edits(id);
                match card.member_detail(id, cx) {
                    Some(about) if spending => detail = about,
                    Some(about) => detail = format!("{detail} · {about}"),
                    None => {}
                }
                money = card.member_control(id, cx);
            });
        }
        let mut trailing = div().flex().items_center().gap(px(8.));
        if row.limited {
            trailing = trailing.child(kit::pill("Paused", kit::Tone::Attention));
        }
        trailing = trailing.children(money);
        if !spending {
            trailing = trailing.child(if editing {
                minutes_field(
                    member_input
                        .take()
                        .unwrap_or_else(|| div().into_any_element()),
                )
            } else {
                usage_meter(row.used_machine_minutes, row.limit_machine_minutes, 150.)
            });
        }
        if manage && data.members.iter().any(|(id, _)| *id == row.membership_id) {
            trailing = trailing.child(member_menu(
                i,
                row,
                data.budgets
                    .as_ref()
                    .filter(|card| card.read(cx).editable().is_some()),
                data.limit_menu == Some(i),
                disabled,
                cx,
                act,
            ));
        }
        body = body.child(kit::row_item(
            false,
            Some(avatar(&row.membership_id, &row.name, 24.).into_any_element()),
            SharedString::from(row.name.clone()),
            detail,
            Some(trailing.into_any_element()),
        ));
    }
    kit::section(
        "Member limits",
        if manage { TIP } else { READ_ONLY_TIP },
        None,
        body,
    )
}

/// One bar for everything on the page that isn't saved: minutes and budgets.
pub(super) fn unsaved<T: 'static>(
    data: &Data<'_>,
    viewport: Size<Pixels>,
    cx: &mut Context<T>,
    act: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> Option<AnyElement> {
    let limits = data.manage_limits && (data.limits_dirty || data.limit_member.is_some());
    let budgets = data
        .budgets
        .clone()
        .filter(|card| card.read(cx).editable().is_some() && card.read(cx).dirty(cx));
    if !limits && budgets.is_none() {
        return None;
    }
    let busy = data.pending.limits || budgets.as_ref().is_some_and(|c| c.read(cx).saving());
    let disabled = busy || data.pending.loading;
    let edited = budgets.clone();
    let reset = kit::reset_button("member-limits-reset", !busy).when(!busy, |b| {
        b.on_click(cx.listener(move |this, _, window, cx| {
            if let Some(card) = &edited {
                card.update(cx, |card, cx| card.reset(cx));
            }
            if limits {
                act(this, Action::ResetLimits, window, cx);
            }
        }))
    });
    let save = kit::primary_button(
        "member-limits-save",
        if busy { "Saving…" } else { "Save" },
        !disabled,
    )
    .when(!disabled, |b| {
        b.on_click(cx.listener(move |this, _, window, cx| {
            if let Some(card) = &budgets {
                card.update(cx, |card, cx| card.save(cx));
            }
            if limits {
                act(this, Action::SaveLimits, window, cx);
            }
        }))
    });
    Some(kit::unsaved_bar(viewport, reset, save).into_any_element())
}

/// One member's line in Usage → Team: minutes against their limit.
pub(super) fn limit_for(
    limits: &MemberLimits,
    members: &[(String, String)],
    id: &str,
) -> Option<LimitRow> {
    limit_rows(limits, members)
        .into_iter()
        .find(|row| row.membership_id == id)
}

#[cfg(test)]
mod tests {
    use super::parse_minutes;
    #[std::prelude::v1::test]
    fn limit_input_accepts_blank_and_whole_minutes_only() {
        assert_eq!(parse_minutes(" 8,000 "), Ok(Some(8_000)));
        assert_eq!(parse_minutes(""), Ok(None));
        assert!(parse_minutes("-1").is_err() && parse_minutes("lots").is_err());
    }
}
