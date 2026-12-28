//! The kind of boss a year with agents makes of someone.
use crate::{
    told::{HOUR_MS, Told},
    words::Words,
};
use zuse_i18n::messages::wrapped as text;

pub struct Style {
    pub title: String,
    /// What in the year earned it.
    pub reason: String,
    pub mascot: (&'static str, &'static str),
}

/// Nothing counts for more than this many times what it takes, so one
/// extreme number does not hide something rarer.
const MOST: f32 = 2.;

/// The style that stands out most, the rarer of two equal ones, or the
/// all-rounder when nothing does.
pub fn style(told: &Told, words: &Words) -> Style {
    let w = &words.0;
    let hours = told.hours();
    let share = |turns: u32| (told.share(turns), words.percent(told.share(turns)));
    let (night, night_percent) = share(hours[22..].iter().chain(&hours[..5]).sum());
    let (early, early_percent) = share(hours[5..9].iter().sum());
    let (weekend, weekend_percent) = share(told.weekend_turns());
    let (delegated, delegated_percent) = share(told.interns().map_or(0, |interns| interns.turns));
    let models = told.models();
    let (favourite, uses) = models.first().map_or((String::new(), 0), |(model, uses)| {
        ((*model).clone(), *uses)
    });
    let (loyal, loyal_percent) = share(uses);
    let varied = if loyal < 0.5 { models.len() } else { 0 };
    let streak = told.streak().map_or(0, |streak| streak.days);
    let longest = told.longest().map_or(0, |turn| turn.worked_ms);
    let opened = told.pull_requests().map_or(0, |made| made.opened);

    let styles = [
        (
            night / 0.25,
            text::style_night(w),
            text::style_night_reason(w, night_percent),
            ("viking", "blue"),
        ),
        (
            weekend / 0.4,
            text::style_weekend(w),
            text::style_weekend_reason(w, weekend_percent),
            ("breeze", "teal"),
        ),
        (
            early / 0.25,
            text::style_early(w),
            text::style_early_reason(w, early_percent),
            ("goggles", "orange"),
        ),
        (
            delegated / 0.3,
            text::style_delegator(w),
            text::style_delegator_reason(w, delegated_percent),
            ("hex", "teal"),
        ),
        (
            varied as f32 / 5.,
            text::style_explorer(w),
            text::style_explorer_reason(w, words.number(varied as u32)),
            ("nova", "pink"),
        ),
        (
            streak as f32 / 14.,
            text::style_streak(w),
            text::style_streak_reason(w, words.number(streak)),
            ("champ", "coral"),
        ),
        (
            longest as f32 / (3 * HOUR_MS) as f32,
            text::style_marathon(w),
            text::style_marathon_reason(w, words.duration(longest)),
            ("ace", "orange"),
        ),
        (
            opened as f32 / 100.,
            text::style_shipper(w),
            text::style_shipper_reason(w, words.number(opened)),
            ("rogue", "violet"),
        ),
        (
            loyal / 0.85,
            text::style_loyal(w),
            text::style_loyal_reason(w, favourite, loyal_percent),
            ("blush", "pink"),
        ),
    ];
    let mut best = Style {
        title: text::style_all_rounder(w),
        reason: text::style_all_rounder_reason(w),
        mascot: ("bones", "coral"),
    };
    let mut highest = 0.;
    for (score, title, reason, mascot) in styles {
        let score = score.min(MOST);
        if score >= 1. && score > highest {
            highest = score;
            best = Style {
                title,
                reason,
                mascot,
            };
        }
    }
    best
}
