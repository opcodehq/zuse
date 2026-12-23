//! Port of the automations PR's `automation-format.ts` and its English copy
//! (`locales/en/desktop/automations.json`): trigger, schedule, action and run
//! wording, schedule presets, and the library filter.
use chrono::{DateTime, Local, TimeZone, Utc};
use zuse_protocol::automation as a;
use zuse_protocol::issue_tracker::{IssueTracker, IssueTrigger};

pub(super) type TriggerKind = &'static str;

pub(super) fn trigger_kind(t: &a::AutomationTrigger) -> TriggerKind {
    match t {
        a::AutomationTrigger::Manual {} => "manual",
        a::AutomationTrigger::Schedule { .. } => "schedule",
        a::AutomationTrigger::Slack { .. } => "slack",
        a::AutomationTrigger::Github { .. } => "github",
        a::AutomationTrigger::Linear(_) => "linear",
        a::AutomationTrigger::Jira(_) => "jira",
        a::AutomationTrigger::Webhook {} => "webhook",
        a::AutomationTrigger::SecurityScan {} => "security_scan",
        a::AutomationTrigger::SnapshotBuild {} => "snapshot_build",
    }
}

pub(super) fn trigger_label(kind: &str) -> &'static str {
    match kind {
        "schedule" => "Schedule",
        "github" => "GitHub",
        "slack" => "Slack",
        "linear" => "Linear",
        "jira" => "Jira",
        "webhook" => "Webhook",
        "security_scan" => "Security scan",
        "snapshot_build" => "Snapshot build",
        _ => "Manual",
    }
}

pub(super) const GITHUB_EVENTS: &[(&str, &str)] = &[
    ("issue_comment", "Issue comment"),
    ("issues", "Issue"),
    ("pull_request", "Pull request"),
    ("pull_request_review", "PR review"),
    ("pull_request_review_comment", "PR review comment"),
    ("check_run", "Check run"),
    ("push", "Push"),
];

pub(super) const SLACK_EVENTS: &[(&str, &str)] = &[
    ("mention", "Mentions"),
    ("message", "Channel messages"),
    ("reaction", "Reactions"),
];

pub(super) const ISSUE_EVENTS: &[(&str, &str)] = &[
    ("assigned", "Assigned to me"),
    ("labeled", "Label added"),
    ("status", "Moved to a status"),
];

/// The events a trigger family offers.
pub(super) fn events_of(family: &str) -> &'static [(&'static str, &'static str)] {
    match family {
        "github" => GITHUB_EVENTS,
        "linear" | "jira" => ISSUE_EVENTS,
        _ => SLACK_EVENTS,
    }
}

/// The Action select: an action, whether it continues in one chat, its label
/// and what it does.
pub(super) const ACTIONS: &[(a::AutomationAction, bool, &str, &str)] = &[
    (
        a::AutomationAction::NewSession,
        false,
        "Start new session",
        "Start a fresh session for every trigger.",
    ),
    (
        a::AutomationAction::NewSession,
        true,
        "Continue one session",
        "The first run starts a session; later runs continue it.",
    ),
    (
        a::AutomationAction::ExistingSession,
        false,
        "Message existing session",
        "Send each trigger to one ongoing session.",
    ),
    (
        a::AutomationAction::Intern,
        false,
        "Send to Intern",
        "Deliver each trigger to the Intern's current coordinator.",
    ),
    (
        a::AutomationAction::AutoTriage,
        false,
        "Auto-triage",
        "Triage incoming Slack messages and reply in thread.",
    ),
    (
        a::AutomationAction::CodeScan,
        false,
        "Code scan",
        "Start a fresh read-only code scan for every trigger.",
    ),
];

pub(super) const RATE_WINDOWS: &[(i64, &str)] = &[(60, "minute"), (3600, "hour"), (86400, "day")];

/// The host's IANA zone, falling back to UTC.
pub(super) fn local_timezone() -> String {
    iana_time_zone::get_timezone()
        .ok()
        .filter(|z| z.parse::<chrono_tz::Tz>().is_ok())
        .unwrap_or_else(|| "UTC".into())
}

pub(super) fn new_trigger(kind: &str) -> a::AutomationTrigger {
    match kind {
        "schedule" => a::AutomationTrigger::Schedule {
            cron: "0 9 * * *".into(),
            timezone: local_timezone(),
            once_at: None,
        },
        "github" => a::AutomationTrigger::Github {
            events: vec!["issues".into()],
            repositories: vec![],
            actions: vec![],
        },
        "slack" => a::AutomationTrigger::Slack {
            events: vec!["mention".into()],
            channel_ids: vec![],
            keywords: vec![],
            include_bot_messages: false,
            bot_ids: vec![],
            alerts_only: false,
        },
        "linear" => a::AutomationTrigger::Linear(new_issue_trigger("assigned")),
        "jira" => a::AutomationTrigger::Jira(new_issue_trigger("assigned")),
        "webhook" => a::AutomationTrigger::Webhook {},
        "security_scan" => a::AutomationTrigger::SecurityScan {},
        "snapshot_build" => a::AutomationTrigger::SnapshotBuild {},
        _ => a::AutomationTrigger::Manual {},
    }
}

pub(super) fn new_issue_trigger(event: &str) -> IssueTrigger {
    IssueTrigger {
        events: vec![event.to_owned()],
        projects: vec![],
        labels: vec![],
        statuses: vec![],
        comment: true,
        start_status: None,
        review_status: None,
    }
}

/// What an issue trigger still needs before the host accepts it.
pub(super) fn issue_error(rules: &IssueTrigger) -> Option<&'static str> {
    let waits = |event: &str| rules.events.iter().any(|e| e == event);
    if rules.events.is_empty() {
        Some("Choose at least one event.")
    } else if waits("labeled") && rules.labels.is_empty() {
        Some("Enter the labels that start a run.")
    } else if waits("status") && rules.statuses.is_empty() {
        Some("Enter the statuses that start a run.")
    } else {
        None
    }
}

pub(super) fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

// ── Schedules ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScheduleKind {
    Hourly,
    Daily,
    Weekly,
    Once,
    Custom,
}

pub(super) const SCHEDULE_KINDS: &[(ScheduleKind, &str)] = &[
    (ScheduleKind::Hourly, "Every hour"),
    (ScheduleKind::Daily, "Every day"),
    (ScheduleKind::Weekly, "Every week"),
    (ScheduleKind::Once, "Run once"),
    (ScheduleKind::Custom, "Custom schedule"),
];

pub(super) const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const WEEKDAY_TOKENS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ScheduleForm {
    pub kind: ScheduleKind,
    pub hour: u32,
    pub minute: u32,
    pub weekday: u32,
}

fn field(value: &str, max: u32) -> Option<u32> {
    (!value.is_empty() && value.len() <= 2 && value.bytes().all(|b| b.is_ascii_digit()))
        .then(|| value.parse().ok())
        .flatten()
        .filter(|v| *v <= max)
}

fn weekday_field(value: &str) -> Option<u32> {
    if let Some(i) = WEEKDAY_TOKENS
        .iter()
        .position(|t| t.eq_ignore_ascii_case(value))
    {
        return Some(i as u32);
    }
    field(value, 7).map(|d| d % 7)
}

/// Recognise the presets the form can edit; anything else stays custom.
pub(super) fn schedule_form(cron: &str, once_at: Option<&str>) -> ScheduleForm {
    let fallback = |kind| ScheduleForm {
        kind,
        hour: 9,
        minute: 0,
        weekday: 1,
    };
    if once_at.is_some() {
        return fallback(ScheduleKind::Once);
    }
    let parts: Vec<&str> = cron.split_whitespace().collect();
    if parts.len() == 5 && parts[2] == "*" && parts[3] == "*" {
        let minute = field(parts[0], 59);
        if let Some(minute) = minute
            && parts[1] == "*"
            && parts[4] == "*"
        {
            return ScheduleForm {
                minute,
                ..fallback(ScheduleKind::Hourly)
            };
        }
        if let (Some(minute), Some(hour)) = (minute, field(parts[1], 23)) {
            if parts[4] == "*" {
                return ScheduleForm {
                    kind: ScheduleKind::Daily,
                    hour,
                    minute,
                    weekday: 1,
                };
            }
            if let Some(weekday) = weekday_field(parts[4]) {
                return ScheduleForm {
                    kind: ScheduleKind::Weekly,
                    hour,
                    minute,
                    weekday,
                };
            }
        }
    }
    fallback(ScheduleKind::Custom)
}

/// The cron for a preset; `custom` and `once` keep the caller's own value.
pub(super) fn preset_cron(form: ScheduleForm) -> String {
    match form.kind {
        ScheduleKind::Hourly => format!("{} * * * *", form.minute),
        ScheduleKind::Weekly => format!("{} {} * * {}", form.minute, form.hour, form.weekday),
        _ => format!("{} {} * * *", form.minute, form.hour),
    }
}

pub(super) fn format_clock(hour: u32, minute: u32) -> String {
    format!("{hour:02}:{minute:02}")
}

/// A new schedule trigger of `kind`, as the add menu creates it.
pub(super) fn schedule_trigger(kind: ScheduleKind) -> a::AutomationTrigger {
    let timezone = local_timezone();
    match kind {
        ScheduleKind::Once => a::AutomationTrigger::Schedule {
            cron: "0 9 * * *".into(),
            timezone,
            once_at: Some(
                (Utc::now() + chrono::Duration::hours(1))
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            ),
        },
        ScheduleKind::Custom => a::AutomationTrigger::Schedule {
            cron: "30 9 * * 1-5".into(),
            timezone,
            once_at: None,
        },
        kind => a::AutomationTrigger::Schedule {
            cron: preset_cron(ScheduleForm {
                kind,
                hour: 9,
                minute: 0,
                weekday: 1,
            }),
            timezone,
            once_at: None,
        },
    }
}

/// `datetime-local`-style `YYYY-MM-DDTHH:MM` in local time for an ISO instant.
pub(super) fn to_datetime_local(iso: &str) -> String {
    DateTime::parse_from_rfc3339(iso)
        .map(|at| {
            at.with_timezone(&Local)
                .format("%Y-%m-%dT%H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// Parse a local `YYYY-MM-DDTHH:MM` (or `YYYY-MM-DD HH:MM`) back to ISO UTC.
pub(super) fn from_datetime_local(value: &str) -> Option<String> {
    let value = value.trim().replace(' ', "T");
    let naive = chrono::NaiveDateTime::parse_from_str(&value, "%Y-%m-%dT%H:%M").ok()?;
    let at = naive.and_local_timezone(Local).earliest()?;
    Some(
        at.with_timezone(&Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )
}

// ── Summaries ────────────────────────────────────────────────────────────

/// `formatDate({month:"short", day:"numeric", hour:"numeric", minute:"2-digit"})`
/// in English: "Nov 16, 9:00 AM".
pub(super) fn format_time(ms: i64) -> String {
    let Some(at) = Utc.timestamp_millis_opt(ms).single() else {
        return String::new();
    };
    at.with_timezone(&Local)
        .format("%b %-d, %-I:%M %p")
        .to_string()
}

fn format_iso(iso: &str) -> String {
    DateTime::parse_from_rfc3339(iso)
        .map(|at| format_time(at.timestamp_millis()))
        .unwrap_or_else(|_| iso.to_owned())
}

pub(super) fn describe_schedule(cron: &str, timezone: &str, once_at: Option<&str>) -> String {
    let form = schedule_form(cron, once_at);
    let zone = if timezone == local_timezone() {
        String::new()
    } else {
        format!(" ({timezone})")
    };
    match (form.kind, once_at) {
        (ScheduleKind::Once, Some(at)) => format!("Once on {}", format_iso(at)),
        (ScheduleKind::Hourly, _) => format!("Every hour at :{:02}", form.minute),
        (ScheduleKind::Daily, _) => {
            format!(
                "Every day at {}{zone}",
                format_clock(form.hour, form.minute)
            )
        }
        (ScheduleKind::Weekly, _) => format!(
            "Every {} at {}{zone}",
            WEEKDAYS[form.weekday as usize % 7],
            format_clock(form.hour, form.minute)
        ),
        _ => match minute_interval(cron) {
            Some(1) => "Every minute".into(),
            Some(n) => format!("Every {n} minutes"),
            None => match days_and_hours(cron) {
                Some(text) => format!("{text}{zone}"),
                None => format!("Cron {cron}{zone}"),
            },
        },
    }
}

/// The shortest useful answer to "when": "Daily 08:00", "Weekdays", "Mon 10:00".
pub(super) fn short_triggers(triggers: &[a::AutomationTrigger]) -> String {
    let [
        a::AutomationTrigger::Schedule {
            cron,
            timezone,
            once_at,
        },
    ] = triggers
    else {
        return describe_triggers(triggers);
    };
    let form = schedule_form(cron, once_at.as_deref());
    let clock = format_clock(form.hour, form.minute);
    match form.kind {
        ScheduleKind::Hourly => "Hourly".into(),
        ScheduleKind::Daily => format!("Daily {clock}"),
        ScheduleKind::Weekly => {
            format!("{} {clock}", &WEEKDAYS[form.weekday as usize % 7][..3])
        }
        _ => match days_and_hours(cron).filter(|_| once_at.is_none()) {
            Some(text) if text.starts_with("Weekdays") => "Weekdays".into(),
            Some(_) => "Daily".into(),
            None => describe_schedule(cron, timezone, once_at.as_deref()),
        },
    }
}

/// "Weekdays at 9:00 AM and 3:00 PM" for a cron with up to four fixed times.
fn days_and_hours(cron: &str) -> Option<String> {
    let fields: Vec<&str> = cron.split_whitespace().collect();
    let [minute, hours, "*", "*", days] = fields[..] else {
        return None;
    };
    let days = match days {
        "*" => "Every day",
        "1-5" | "MON-FRI" => "Weekdays",
        _ => return None,
    };
    let minute: u32 = minute.parse().ok().filter(|m| *m < 60)?;
    let hours: Vec<String> = hours
        .split(',')
        .map(|h| {
            let hour: u32 = h.parse().ok().filter(|h| *h < 24)?;
            Some(format_clock(hour, minute))
        })
        .collect::<Option<_>>()?;
    let times = match hours.split_last()? {
        (last, []) => last.clone(),
        (last, rest) if rest.len() < 4 => format!("{} and {last}", rest.join(", ")),
        _ => return None,
    };
    Some(format!("{days} at {times}"))
}

/// A short plain-text glimpse of a run's output for the history list:
/// the first few non-empty lines without Markdown heading or list marks.
pub(super) fn output_preview(output: Option<&str>) -> Option<String> {
    let text = output?
        .lines()
        .map(|l| l.trim().trim_start_matches(['#', '-', '*', '>']).trim())
        .filter(|l| !l.is_empty() && !l.starts_with("```"))
        .take(3)
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
        .replace(['`'], "")
        .replace("**", "");
    if text.is_empty() {
        return None;
    }
    Some(match text.char_indices().nth(180) {
        Some((at, _)) => format!("{}\u{2026}", &text[..at]),
        None => text,
    })
}

/// `* * * * *` or `*/N * * * *`: a plain minute interval reads better in words.
fn minute_interval(cron: &str) -> Option<u32> {
    let parts: Vec<&str> = cron.split_whitespace().collect();
    if parts.len() != 5 || parts[1..].iter().any(|p| *p != "*") {
        return None;
    }
    match parts[0] {
        "*" => Some(1),
        step => step
            .strip_prefix("*/")
            .and_then(|n| n.parse().ok())
            .filter(|n| (1..60).contains(n)),
    }
}

fn labels_for(values: &[String], table: &[(&str, &str)]) -> String {
    values
        .iter()
        .map(|v| {
            table
                .iter()
                .find(|(id, _)| id == v)
                .map(|(_, label)| (*label).to_owned())
                .unwrap_or_else(|| v.clone())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Trigger summary without its family name, for places that already show it.
pub(super) fn trigger_detail(t: &a::AutomationTrigger) -> String {
    match t {
        a::AutomationTrigger::Schedule {
            cron,
            timezone,
            once_at,
        } => describe_schedule(cron, timezone, once_at.as_deref()),
        a::AutomationTrigger::Github {
            events,
            repositories,
            ..
        } => {
            let events = labels_for(events, GITHUB_EVENTS);
            if repositories.is_empty() {
                events
            } else {
                format!("{events} in {}", repositories.join(", "))
            }
        }
        a::AutomationTrigger::Slack {
            events,
            channel_ids,
            ..
        } => {
            let events = labels_for(events, SLACK_EVENTS);
            match channel_ids.len() {
                0 => events,
                1 => format!("{events} in 1 channel"),
                n => format!("{events} in {n} channels"),
            }
        }
        a::AutomationTrigger::Linear(rules) | a::AutomationTrigger::Jira(rules) => {
            let when = rules
                .events
                .iter()
                .map(|event| match event.as_str() {
                    "labeled" if rules.labels.is_empty() => "labeled".to_owned(),
                    "labeled" => format!("labeled {}", rules.labels.join(" or ")),
                    "status" if rules.statuses.is_empty() => "moved to a status".to_owned(),
                    "status" => format!("moved to {}", rules.statuses.join(" or ")),
                    _ => "assigned to me".to_owned(),
                })
                .collect::<Vec<_>>()
                .join(" or ");
            match rules.projects.is_empty() {
                true => format!("issue {when}"),
                false => format!("issue {when} in {}", rules.projects.join(", ")),
            }
        }
        a::AutomationTrigger::Webhook {}
        | a::AutomationTrigger::SecurityScan {}
        | a::AutomationTrigger::SnapshotBuild {} => "Incoming events".into(),
        a::AutomationTrigger::Manual {} => "Started by hand".into(),
    }
}

pub(super) fn describe_trigger(t: &a::AutomationTrigger) -> String {
    match t {
        a::AutomationTrigger::Schedule { .. } => trigger_detail(t),
        a::AutomationTrigger::Github { .. } | a::AutomationTrigger::Slack { .. } => format!(
            "{} {}",
            trigger_label(trigger_kind(t)),
            trigger_detail(t).to_lowercase()
        ),
        a::AutomationTrigger::Linear(_) | a::AutomationTrigger::Jira(_) => {
            format!("{} {}", trigger_label(trigger_kind(t)), trigger_detail(t))
        }
        a::AutomationTrigger::Webhook {} => "Webhook events".into(),
        a::AutomationTrigger::SecurityScan {} => "Security scan events".into(),
        a::AutomationTrigger::SnapshotBuild {} => "Snapshot build events".into(),
        a::AutomationTrigger::Manual {} => "Manual runs only".into(),
    }
}

pub(super) fn describe_triggers(triggers: &[a::AutomationTrigger]) -> String {
    triggers
        .iter()
        .map(describe_trigger)
        .collect::<Vec<_>>()
        .join(" or ")
}

/// Schedule problems the host would reject; `None` when valid.
pub(super) fn schedule_error(t: &a::AutomationTrigger) -> Option<String> {
    matches!(t, a::AutomationTrigger::Schedule { .. })
        .then(|| zuse_automations::schedule::validate(t).err())
        .flatten()
}

pub(super) fn next_scheduled(t: &a::AutomationTrigger) -> Option<i64> {
    zuse_automations::schedule::next(t, Utc::now().timestamp_millis())
        .ok()
        .flatten()
}

// ── Runs ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunTone {
    Success,
    Error,
    Info,
    Warning,
    Outline,
}

pub(super) fn run_status(status: a::AutomationRunStatus) -> (&'static str, RunTone) {
    use a::AutomationRunStatus as S;
    match status {
        S::Queued => ("Queued", RunTone::Outline),
        S::Running => ("Running", RunTone::Info),
        S::Completed => ("Completed", RunTone::Success),
        S::Failed => ("Failed", RunTone::Error),
        S::Cancelled => ("Cancelled", RunTone::Outline),
        S::Cancelling => ("Cancelling", RunTone::Warning),
        S::Skipped => ("Skipped", RunTone::Outline),
    }
}

pub(super) fn run_is_active(run: &a::AutomationRun) -> bool {
    use a::AutomationRunStatus as S;
    matches!(run.status, S::Queued | S::Running | S::Cancelling)
}

pub(super) fn run_source_label(source: &str) -> String {
    match source {
        "manual" => "Manual run".into(),
        "schedule" => "Schedule".into(),
        "github" => "GitHub event".into(),
        "slack" => "Slack event".into(),
        "linear" => "Linear issue".into(),
        "jira" => "Jira issue".into(),
        "webhook" => "Webhook".into(),
        "security_scan" => "Security scan".into(),
        "snapshot_build" => "Snapshot build".into(),
        other => other.replace('_', " "),
    }
}

/// What started a run: the issue itself when one did.
pub(super) fn run_source(run: &a::AutomationRun) -> String {
    run.issue
        .clone()
        .unwrap_or_else(|| run_source_label(&run.source))
}

pub(super) fn format_duration(ms: i64) -> String {
    let seconds = (ms.max(0) as f64 / 1000.0).round() as i64;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return if seconds % 60 != 0 {
            format!("{minutes}m {}s", seconds % 60)
        } else {
            format!("{minutes}m")
        };
    }
    if minutes % 60 != 0 {
        format!("{}h {}m", minutes / 60, minutes % 60)
    } else {
        format!("{}h", minutes / 60)
    }
}

pub(super) fn run_duration(run: &a::AutomationRun, now: i64) -> Option<String> {
    let start = run.started_at?;
    Some(format_duration(run.finished_at.unwrap_or(now) - start))
}

// ── Row status ───────────────────────────────────────────────────────────

pub(super) fn status(record: &a::Automation) -> String {
    if record.needs_approval {
        "Review".into()
    } else if record.paused_reason.is_some() && !record.config.enabled {
        "Paused".into()
    } else if !record.config.enabled {
        "Off".into()
    } else if record.problem.is_some() {
        "Needs attention".into()
    } else if let Some(next) = record.next_run_at {
        format!("Next {}", format_time(next))
    } else {
        "On".into()
    }
}

/// The issue tracker whose account keeps a row that is on from working.
pub(super) fn connect_target(record: &a::Automation) -> Option<&'static str> {
    record
        .problem_account
        .filter(|_| record.config.enabled)
        .map(IssueTracker::name)
}

/// What the owner should know: why Zuse turned a row off, what keeps one that
/// is on from working, or that its Intern wrote it.
pub(super) fn attention(record: &a::Automation) -> Option<String> {
    if record.needs_approval {
        return Some("Its Intern wrote this. Read it before turning it on.".into());
    }
    if record.config.enabled {
        return record.problem.clone();
    }
    record.paused_reason.clone()
}

// ── Library filter ───────────────────────────────────────────────────────

pub(super) fn filter_automations<'a>(
    records: &'a [a::Automation],
    query: &str,
) -> Vec<&'a a::Automation> {
    let search = query.trim().to_lowercase();
    let mut matched: Vec<&a::Automation> = records
        .iter()
        .filter(|record| {
            search.is_empty() || {
                let c = &record.config;
                let mut haystack = vec![c.name.clone(), c.description.clone(), c.prompt.clone()];
                haystack.extend(c.triggers.iter().map(describe_trigger));
                haystack.join(" ").to_lowercase().contains(&search)
            }
        })
        .collect();
    // The engine lists definitions by random ID, and a just-created rule is
    // prepended locally; a stable name order keeps rows from jumping.
    matched.sort_by(|x, y| {
        x.config
            .name
            .to_lowercase()
            .cmp(&y.config.name.to_lowercase())
            .then_with(|| x.id.cmp(&y.id))
    });
    matched
}

#[cfg(test)]
mod status_tests {
    use super::*;

    #[test]
    fn a_row_says_why_zuse_turned_it_off() {
        let mut record: a::Automation = serde_json::from_value(serde_json::json!({
            "id":"a","revision":1,"createdAt":0,"updatedAt":0,"nextRunAt":null,
            "config":{"projectId":"p","name":"Nightly","enabled":false,"action":"new_session",
                "prompt":"Look","triggers":[{"_tag":"manual"}],
                "agent":{"harness":"codex","model":null,"reasoning":null,"modelOptions":{},"sandbox":"workspace-write"}}
        }))
        .unwrap();
        assert_eq!((status(&record), attention(&record)), ("Off".into(), None));
        record.paused_reason = Some("Turned off after 3 failed runs. No folder".into());
        assert_eq!(status(&record), "Paused");
        assert!(attention(&record).unwrap().contains("No folder"));
        record.config.enabled = true;
        assert_eq!((status(&record), attention(&record)), ("On".into(), None));
        record.needs_approval = true;
        assert_eq!(status(&record), "Review");
    }

    #[test]
    fn an_issue_trigger_reads_in_words_and_asks_for_its_account() {
        let mut rules = new_issue_trigger("assigned");
        rules.events.push("status".into());
        assert_eq!(
            issue_error(&rules),
            Some("Enter the statuses that start a run.")
        );
        assert_eq!(
            describe_trigger(&a::AutomationTrigger::Jira(rules.clone())),
            "Jira issue assigned to me or moved to a status"
        );
        rules.statuses = vec!["To Do".into()];
        rules.projects = vec!["WEB".into()];
        assert_eq!(issue_error(&rules), None);
        assert_eq!(
            describe_trigger(&a::AutomationTrigger::Jira(rules)),
            "Jira issue assigned to me or moved to To Do in WEB"
        );
        let mut record: a::Automation = serde_json::from_value(serde_json::json!({
            "id":"a","revision":1,"createdAt":0,"updatedAt":0,"nextRunAt":null,
            "config":{"projectId":"p","name":"Issues","enabled":true,"action":"new_session",
                "prompt":"Fix it","triggers":[{"_tag":"manual"}],
                "agent":{"harness":"codex","model":null,"reasoning":null,"modelOptions":{},"sandbox":"workspace-write"}}
        }))
        .unwrap();
        record.problem = Some("Jira isn't connected.".into());
        record.problem_account = Some(IssueTracker::Jira);
        assert_eq!(status(&record), "Needs attention");
        assert_eq!(connect_target(&record), Some("Jira"));
        record.config.enabled = false;
        assert_eq!((attention(&record), connect_target(&record)), (None, None));
    }
}
