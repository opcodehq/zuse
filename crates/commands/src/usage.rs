//! `zuse usage`: tokens, cost and plan limits, as the running engine knows them.
use crate::remote::plain;
use anyhow::Context;
use chrono::{DateTime, Days, Local, NaiveDate, TimeZone, Utc};
use serde::Serialize;
use serde_json::json;
use unicode_width::UnicodeWidthStr;
use zuse_engine::chat_commands::harness_name;
use zuse_i18n::{Localizer, messages::cli as m};
use zuse_protocol::{
    AgentAccount, AgentAccountsSnapshot,
    usage::{CostStatus, Group, OVERVIEW, Overview, Request, Summary},
    usage_format::{money, tokens},
};
use zuse_rpc::{RpcClient, connect_ws, methods};

/// Days counted without `--since`, today included: what the app shows first.
const DEFAULT_DAYS: u64 = 7;

#[derive(clap::Args, Debug)]
pub struct UsageArgs {
    #[arg(long, value_name = "YYYY-MM-DD")]
    since: Option<NaiveDate>,
    #[arg(long, value_name = "YYYY-MM-DD")]
    until: Option<NaiveDate>,
    #[arg(id = "usage_json", long = "json")]
    json: bool,
}

pub(crate) async fn run(args: UsageArgs, port: u16, l10n: &Localizer) -> anyhow::Result<()> {
    let days = Period::of(args.since, args.until, Local::now().date_naive())
        .with_context(|| m::usage_backwards(l10n))?;
    let client = connect_ws(&format!("ws://127.0.0.1:{port}"))
        .await
        .map_err(|_| anyhow::anyhow!(plain(m::usage_no_engine(l10n, port.to_string()))))?;
    let report = read(&client, days, &Local).await?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", table(&report, l10n, &Local));
    }
    Ok(())
}

/// Calendar days on this computer, both included.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Period {
    since: NaiveDate,
    until: NaiveDate,
}
impl Period {
    fn of(since: Option<NaiveDate>, until: Option<NaiveDate>, today: NaiveDate) -> Option<Self> {
        let until = until.unwrap_or(today);
        let since = match since {
            Some(since) => since,
            None => until.checked_sub_days(Days::new(DEFAULT_DAYS - 1))?,
        };
        (since <= until).then_some(Self { since, until })
    }
}

/// The first moment of `day`. Some zones skip midnight when clocks change.
fn start<Z: TimeZone>(day: NaiveDate, zone: &Z) -> Option<DateTime<Utc>> {
    (0..4).find_map(|hour| {
        let time = zone.from_local_datetime(&day.and_hms_opt(hour, 0, 0)?);
        Some(time.earliest()?.to_utc())
    })
}

async fn read<Z: TimeZone>(client: &RpcClient, days: Period, zone: &Z) -> anyhow::Result<Report> {
    let after = days.until.succ_opt().and_then(|day| start(day, zone));
    let request = Request {
        since: start(days.since, zone),
        // The engine counts records at `until` too.
        until: after.map(|end| end - chrono::Duration::milliseconds(1)),
        timezone: iana_time_zone::get_timezone().ok(),
        ..Request::default()
    };
    let usage: Overview = client
        .call_as(OVERVIEW, serde_json::to_value(request)?)
        .await?;
    // What the engine last read from each provider; asking them again is up to
    // the app. Usage is worth printing without it.
    let limits = client
        .call_as::<AgentAccountsSnapshot>(
            methods::LIST_AGENT_ACCOUNTS,
            json!({"forceUsage": false}),
        )
        .await;
    if let Err(error) = &limits {
        eprintln!("{error}");
    }
    Ok(Report::of(days, usage, limits.ok()))
}

/// What `--json` prints. Scripts rely on it and it is documented in
/// `serve/agent-cli.mdx`: add fields, and never rename or remove one without
/// raising `version`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    version: u8,
    since: NaiveDate,
    until: NaiveDate,
    generated_at: DateTime<Utc>,
    sessions: usize,
    total: Amounts,
    agents: Vec<Row>,
    models: Vec<Row>,
    days: Vec<Row>,
    /// `None` when the engine could not say.
    limits: Option<Vec<Limits>>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    /// The agent's id, the model's id, or the day.
    id: String,
    name: String,
    #[serde(flatten)]
    amounts: Amounts,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Amounts {
    total_tokens: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_creation_tokens: u64,
    reasoning_tokens: u64,
    cost_usd: Option<f64>,
    cost_status: CostStatus,
}
/// The account an agent is using. Leaves out whose it is.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Limits {
    agent: String,
    name: String,
    plan: Option<String>,
    checked_at: Option<DateTime<Utc>>,
    error: Option<String>,
    windows: Vec<Window>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    label: String,
    used_percent: u8,
    resets_at: Option<DateTime<Utc>>,
}

impl Report {
    fn of(days: Period, usage: Overview, accounts: Option<AgentAccountsSnapshot>) -> Self {
        let largest_first = |groups: Vec<Group>| {
            let mut rows: Vec<_> = groups.into_iter().map(Row::from).collect();
            rows.sort_by_key(|row| std::cmp::Reverse(row.amounts.total_tokens));
            rows
        };
        Self {
            version: 1,
            since: days.since,
            until: days.until,
            generated_at: usage.generated_at,
            sessions: usage.session_count,
            total: usage.summary.into(),
            agents: largest_first(usage.by_source),
            models: largest_first(usage.by_model),
            days: usage.groups.into_iter().map(Row::from).collect(),
            limits: accounts.map(|snapshot| {
                let used = snapshot
                    .accounts
                    .into_iter()
                    .filter(|account| account.active);
                used.map(Limits::from).collect()
            }),
        }
    }
}
impl From<Group> for Row {
    fn from(group: Group) -> Self {
        Self {
            id: group.key,
            name: group.label,
            amounts: group.summary.into(),
        }
    }
}
impl From<Summary> for Amounts {
    fn from(summary: Summary) -> Self {
        Self {
            total_tokens: summary.tokens.total(),
            input_tokens: summary.tokens.input_tokens,
            output_tokens: summary.tokens.output_tokens,
            cache_read_tokens: summary.tokens.cache_read_tokens,
            cache_creation_tokens: summary.tokens.cache_creation_tokens,
            reasoning_tokens: summary.tokens.reasoning_tokens,
            cost_usd: summary.cost_usd,
            cost_status: summary.cost_status,
        }
    }
}
impl From<AgentAccount> for Limits {
    fn from(account: AgentAccount) -> Self {
        let agent = harness_name(account.harness);
        let windows = account.usage_windows.into_iter().map(|window| Window {
            label: window.label,
            used_percent: (window.used_fraction.clamp(0., 1.) * 100.).round() as u8,
            resets_at: window.resets_at,
        });
        Self {
            // Agents with a login for each model provider list one of each.
            name: match &account.provider {
                Some(provider) => format!("{agent} ({provider})"),
                None => agent.into(),
            },
            agent: account.harness.into(),
            plan: account.plan_label,
            checked_at: account
                .usage_fetched_at
                .and_then(DateTime::from_timestamp_millis),
            error: account.usage_error,
            windows: windows.collect(),
        }
    }
}

fn table<Z: TimeZone<Offset: std::fmt::Display>>(
    report: &Report,
    l10n: &Localizer,
    zone: &Z,
) -> String {
    let mut out = String::new();
    let mut section = |text: String| {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(text.trim_end());
        out.push('\n');
    };
    let (since, until) = (report.since.to_string(), report.until.to_string());
    if report.agents.is_empty() {
        section(plain(m::usage_empty(l10n, since, until)));
    } else {
        section(plain(m::usage_heading(l10n, since, until)));
        let head = |name| {
            [
                name,
                m::usage_tokens(l10n),
                m::usage_input(l10n),
                m::usage_output(l10n),
                m::usage_cached(l10n),
                m::usage_cost(l10n),
            ]
        };
        let line = |name: &str, amounts: &Amounts| {
            [
                name.to_owned(),
                tokens(amounts.total_tokens),
                tokens(amounts.input_tokens),
                tokens(amounts.output_tokens),
                tokens(amounts.cache_read_tokens),
                money(amounts.cost_usd),
            ]
        };
        for (name, rows, total) in [
            (m::usage_agent(l10n), &report.agents, true),
            (m::usage_model(l10n), &report.models, false),
        ] {
            let mut lines = vec![head(name)];
            lines.extend(rows.iter().map(|row| line(&row.name, &row.amounts)));
            if total {
                lines.push(line(&m::usage_total(l10n), &report.total));
            }
            section(columns(&lines, 1));
        }
        section(match report.total.cost_status {
            CostStatus::Known => m::usage_estimated(l10n),
            CostStatus::Partial | CostStatus::Unknown => m::usage_unpriced(l10n),
        });
    }

    let time = |time: Option<DateTime<Utc>>| match time {
        Some(time) => time
            .with_timezone(zone)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => "-".into(),
    };
    let mut lines = vec![[
        m::usage_limits(l10n),
        m::usage_window(l10n),
        m::usage_left(l10n),
        m::usage_resets(l10n),
        m::usage_checked(l10n),
    ]];
    let mut errors = String::new();
    for limits in report.limits.iter().flatten() {
        let name = match &limits.plan {
            Some(plan) => format!("{} {plan}", limits.name),
            None => limits.name.clone(),
        };
        lines.extend(limits.windows.iter().map(|window| {
            [
                name.clone(),
                window.label.clone(),
                format!("{}%", 100 - window.used_percent.min(100)),
                time(window.resets_at),
                time(limits.checked_at),
            ]
        }));
        if let Some(error) = &limits.error {
            errors.push_str(&format!("{name}: {error}\n"));
        }
    }
    if lines.len() > 1 {
        section(columns(&lines, 2));
    } else {
        section(m::usage_no_limits(l10n));
    }
    if !errors.is_empty() {
        section(errors);
    }
    out
}

/// Aligned columns: the first `left` to the left, numbers to the right.
fn columns<const N: usize>(lines: &[[String; N]], left: usize) -> String {
    // Names come from other programs' logs, so none may steer the terminal.
    let lines: Vec<[String; N]> = lines
        .iter()
        .map(|line| {
            line.each_ref()
                .map(|cell| cell.replace(char::is_control, ""))
        })
        .collect();
    let widths: [usize; N] = std::array::from_fn(|column| {
        let cells = lines.iter().map(|line| line[column].width());
        cells.max().unwrap_or_default()
    });
    let mut out = String::new();
    for line in &lines {
        let mut text = String::new();
        for (column, cell) in line.iter().enumerate() {
            let space = " ".repeat(widths[column] - cell.width());
            if column > 0 {
                text.push_str("  ");
            }
            if column < left {
                text.extend([cell.as_str(), &space]);
            } else {
                text.extend([&space, cell.as_str()]);
            }
        }
        out.push_str(text.trim_end());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::sync::{Arc, Mutex};
    use zuse_i18n::Locale;
    use zuse_rpc::{RpcError, RpcReply, RpcService};

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }
    fn days() -> Period {
        Period {
            since: day("2026-12-22"),
            until: day("2026-12-28"),
        }
    }

    /// Answers like an engine, and keeps what it was asked.
    struct Engine {
        asked: Mutex<Vec<(String, Value)>>,
        usage: Value,
        accounts: Option<Value>,
    }
    #[async_trait::async_trait]
    impl RpcService for Engine {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            self.asked.lock().unwrap().push((method.into(), params));
            match (method, &self.accounts) {
                (OVERVIEW, _) => RpcReply::value(&self.usage),
                (methods::LIST_AGENT_ACCOUNTS, Some(accounts)) => RpcReply::value(accounts),
                _ => Err(RpcError::Failed("The accounts file is locked.".into())),
            }
        }
    }
    fn amounts(input: u64, cost: Option<f64>) -> Value {
        json!({"inputTokens":input,"outputTokens":input / 10,"cacheReadTokens":input * 9,
            "cacheCreationTokens":500,"reasoningTokens":0,"costUsd":cost,
            "costStatus": if cost.is_some() { "known" } else { "unknown" },
            "recordCount":4,"possibleDuplicateCount":0})
    }
    fn group(key: &str, label: &str, input: u64, cost: Option<f64>) -> Value {
        let mut group = amounts(input, cost);
        group["key"] = key.into();
        group["label"] = label.into();
        group["sourceIds"] = json!([]);
        group
    }
    fn engine() -> Engine {
        let mut summary = amounts(1_250_000, Some(18.2));
        summary["costStatus"] = "partial".into();
        Engine {
            asked: Mutex::default(),
            usage: json!({
                "bucket":"daily","generatedAt":"2026-12-28T09:30:00Z","summary":summary,
                "sessionCount":7,"previousSummary":null,"previousSessionCount":null,
                "groups":[group("2026-12-27", "2026-12-27", 250_000, None),
                          group("2026-12-28", "2026-12-28", 1_000_000, Some(18.2))],
                "bySource":[group("codex", "Codex", 250_000, None),
                            group("claude", "Claude Code", 1_000_000, Some(18.2))],
                "byModel":[group("acme-coder-2", "acme-coder-2\u{1b}[2J", 250_000, None),
                           group("claude-opus-5-6", "claude-opus-5-6", 1_000_000, Some(18.2))],
                "byProject":[],"previousBySource":[],"previousByModel":[],"previousByProject":[],
                "sources":[],
            }),
            accounts: Some(json!({"accounts":[
                {"id":"a","harness":"claude-code","email":"someone@example.com","planLabel":"Max",
                 "active":true,"usageFetchedAt":1_798_449_000_000_i64,"usageWindows":[
                    {"label":"Session","usedFraction":0.384,"resetsAt":"2026-12-28T13:00:00Z"},
                    {"label":"Week","usedFraction":0.91,"resetsAt":null}]},
                {"id":"b","harness":"claude-code","email":null,"planLabel":"Pro","active":false},
                {"id":"c","harness":"grok","email":null,"planLabel":null,"active":true,
                 "usageError":"Sign in again"}],"warnings":[]})),
        }
    }
    async fn report(engine: Engine) -> Report {
        read(&zuse_rpc::memory_client(Arc::new(engine)), days(), &Utc)
            .await
            .unwrap()
    }

    #[test]
    fn a_week_up_to_the_last_day_is_counted_unless_told_otherwise() {
        let today = day("2026-12-28");
        let of = |since: Option<&str>, until: Option<&str>| {
            Period::of(since.map(day), until.map(day), today)
        };
        assert_eq!(of(None, None), Some(days()));
        assert_eq!(of(Some("2026-12-22"), None), Some(days()));
        assert_eq!(of(None, Some("2026-12-28")), Some(days()));
        assert_eq!(
            of(None, Some("2026-01-03")).unwrap().since,
            day("2025-12-28")
        );
        assert_eq!(of(Some("2026-12-29"), None), None);
        assert!(of(Some("2026-12-28"), Some("2026-12-28")).is_some());
    }

    #[tokio::test]
    async fn whole_days_of_this_computer_are_asked_for() {
        let engine = Arc::new(engine());
        let client = zuse_rpc::memory_client(engine.clone());
        let zone = chrono::FixedOffset::east_opt(5 * 3600 + 1800).unwrap();
        read(&client, days(), &zone).await.unwrap();
        let asked = engine.asked.lock().unwrap();
        assert_eq!(asked[0].1["since"], "2026-12-21T18:30:00Z");
        assert_eq!(asked[0].1["until"], "2026-12-28T18:29:59.999Z");
        assert_eq!(asked[1].1, json!({"forceUsage": false}));
    }

    #[tokio::test]
    async fn the_table_lines_up_and_says_what_is_missing() {
        let table = table(&report(engine()).await, &Localizer::new(Locale::En), &Utc);
        assert_eq!(
            table,
            "\
Usage on this computer from 2026-12-22 to 2026-12-28

Agent        Tokens  Input  Output  Cached     Cost
Claude Code   10.1M     1M    100K      9M   $18.20
Codex          2.5M   250K     25K    2.3M      N/A
Total         12.6M   1.3M    125K   11.3M   $18.20

Model            Tokens  Input  Output  Cached     Cost
claude-opus-5-6   10.1M     1M    100K      9M   $18.20
acme-coder-2[2J    2.5M   250K     25K    2.3M      N/A

Costs are estimated. Some models are unpriced, so the real cost is higher.

Plan limits      Limit    Left            Resets           Checked
Claude Code Max  Session   62%  2026-12-28 13:00  2026-12-28 09:10
Claude Code Max  Week       9%                 -  2026-12-28 09:10

Grok: Sign in again
"
        );
    }

    #[tokio::test]
    async fn the_json_shape_is_what_the_docs_promise() {
        let report = serde_json::to_value(report(engine()).await).unwrap();
        let codex = json!({"id":"codex","name":"Codex","totalTokens":2_525_500,
            "inputTokens":250_000,"outputTokens":25_000,"cacheReadTokens":2_250_000,
            "cacheCreationTokens":500,"reasoningTokens":0,"costUsd":null,"costStatus":"unknown"});
        assert_eq!(report["agents"][1], codex);
        assert_eq!(report["days"][0]["id"], "2026-12-27");
        assert_eq!(report["total"]["costStatus"], "partial");
        assert_eq!(
            report["limits"],
            json!([
                {"agent":"claude-code","name":"Claude Code","plan":"Max",
                 "checkedAt":"2026-12-28T09:10:00Z","error":null,"windows":[
                    {"label":"Session","usedPercent":38,"resetsAt":"2026-12-28T13:00:00Z"},
                    {"label":"Week","usedPercent":91,"resetsAt":null}]},
                {"agent":"grok","name":"Grok","plan":null,"checkedAt":null,
                 "error":"Sign in again","windows":[]}
            ])
        );
        let mut keys: Vec<_> = report.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        let documented = "agents days generatedAt limits models sessions since total until version";
        assert_eq!(keys.join(" "), documented);
        assert_eq!(report["version"], 1);
        assert!(!report.to_string().contains("someone@example.com"));
    }

    #[tokio::test]
    async fn usage_is_shown_when_the_limits_cannot_be_read() {
        let mut engine = engine();
        engine.accounts = None;
        let report = report(engine).await;
        assert!(report.limits.is_none());
        let table = table(&report, &Localizer::new(Locale::En), &Utc);
        assert!(table.contains("$18.20") && table.contains("No plan limits are known"));
    }

    #[tokio::test]
    async fn without_an_engine_it_says_so() {
        let port = {
            let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            free.local_addr().unwrap().port()
        };
        let args = UsageArgs {
            since: None,
            until: None,
            json: true,
        };
        let error = run(args, port, &Localizer::new(Locale::En)).await;
        let error = error.unwrap_err().to_string();
        assert!(error.starts_with("Zuse isn't running on this computer"));
        assert!(error.contains(&port.to_string()));
    }

    #[test]
    fn columns_line_up_in_wide_scripts() {
        let lines = [
            ["モデル".into(), "費用".into()],
            ["a".into(), "$1.00".into()],
        ];
        assert_eq!(columns(&lines, 1), "モデル   費用\na       $1.00\n");
    }
}
