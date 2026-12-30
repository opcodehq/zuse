//! Tells the operator, in a Slack direct message, about every new operator
//! alert (`zuse_rust_operator_alerts`). Until then the alerts reached only the
//! log, so nobody read them.
//!
//! An alert is told once each time it opens. One message holds everything new,
//! so a bad minute is one message, not fifty. It is marked after Slack took
//! it: a crash in between tells it twice, never not at all.
use super::*;
use std::sync::atomic::{AtomicI64, Ordering};

/// Alerts named in one message; the rest are counted.
const NAMED: usize = 10;
/// The most that one message covers.
const BATCH: i64 = 200;
/// After Slack refused a message.
const RETRY_MS: i64 = 5 * 60_000;
const UNTOLD: &str = "resolved_at IS NULL AND (told_at IS NULL OR told_at<first_seen_at)";

/// Who is told: a person in a Slack workspace that has Zuse installed.
pub(super) struct Operator {
    team: String,
    user: String,
    retry_at: AtomicI64,
}
impl Operator {
    /// `ZUSE_OPERATOR_ALERTS_SLACK=<team id>/<user id>`; unset tells nobody.
    pub(super) fn from_env() -> anyhow::Result<Option<Self>> {
        Self::parse(std::env::var("ZUSE_OPERATOR_ALERTS_SLACK").ok().as_deref())
    }
    pub(super) fn parse(raw: Option<&str>) -> anyhow::Result<Option<Self>> {
        let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
            return Ok(None);
        };
        let id = |value: &str, first: &[char]| {
            value.starts_with(first)
                && value
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        };
        // A person, never a channel: alerts name customers' computers.
        raw.split_once('/')
            .filter(|(team, user)| id(team, &['T']) && id(user, &['U', 'W']))
            .map(|(team, user)| {
                Some(Self {
                    team: team.into(),
                    user: user.into(),
                    retry_at: AtomicI64::new(0),
                })
            })
            .ok_or_else(|| anyhow::anyhow!("invalid ZUSE_OPERATOR_ALERTS_SLACK"))
    }
}

/// What a kind of alert means, for someone who does not know its name.
fn meaning(kind: &str) -> &str {
    match kind {
        "message:not-delivered" => "A message has not reached its computer",
        "message:not-started" => "A message reached its computer, but nothing started",
        "message:running-too-long" => "A reply has been running for a long time",
        "message:wake-exhausted" => "A computer did not wake up for a message",
        "cost:machines-near-limit" => "Almost no room for new computers",
        "customer:no-chat" => "A customer has a plan but no chat",
        kind if kind.starts_with("cost:") => "A computer costs more than it should",
        kind if kind.starts_with("provider-machine:") => {
            "A computer is not in the state we recorded"
        }
        kind => kind,
    }
}

/// `alerts` are `(kind, summary)`, oldest first.
fn message(alerts: &[(&str, &str)]) -> String {
    let plain = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut lines = vec![match alerts.len() {
        1 => "The Zuse server needs a look:".to_owned(),
        many => format!("The Zuse server needs a look, {many} things:"),
    }];
    for (kind, summary) in alerts.iter().take(NAMED) {
        lines.push(format!("• *{}*: {}", plain(meaning(kind)), plain(summary)));
    }
    if alerts.len() > NAMED {
        lines.push(format!("… and {} more", alerts.len() - NAMED));
    }
    lines.join("\n")
}

impl Slack {
    /// Tell what is new. A failure never holds back the replies people wait
    /// for; it is tried again later.
    pub(super) async fn tell_operator(&self) {
        let Some(operator) = &self.operator else {
            return;
        };
        if operator.retry_at.load(Ordering::Relaxed) > now() {
            return;
        }
        if let Err(error) = self.tell(operator).await {
            operator.retry_at.store(now() + RETRY_MS, Ordering::Relaxed);
            tracing::warn!(code = error.code, "Operator alerts not told; tried again");
        }
    }
    async fn tell(&self, operator: &Operator) -> Result<(), ApiError> {
        let untold: Vec<(String, String, String, i64)> = sqlx::query_as(&format!(
            "SELECT kind,subject,summary,first_seen_at FROM zuse_rust_operator_alerts WHERE {UNTOLD} ORDER BY first_seen_at,kind,subject LIMIT {BATCH}"
        ))
        .fetch_all(&self.pool)
        .await?;
        if untold.is_empty() {
            return Ok(());
        }
        let named: Vec<(&str, &str)> = untold
            .iter()
            .map(|(kind, _, summary, _)| (kind.as_str(), summary.as_str()))
            .collect();
        let install = self.install(&operator.team).await?;
        self.post_message(
            &install.token,
            json!({"channel":operator.user,"text":message(&named),"unfurl_links":false}),
            false,
        )
        .await?;
        let (mut kinds, mut subjects, mut opened) = (vec![], vec![], vec![]);
        for (kind, subject, _, first_seen_at) in untold {
            kinds.push(kind);
            subjects.push(subject);
            opened.push(first_seen_at);
        }
        sqlx::query("UPDATE zuse_rust_operator_alerts a SET told_at=t.opened FROM unnest($1::text[],$2::text[],$3::bigint[]) AS t(kind,subject,opened) WHERE a.kind=t.kind AND a.subject=t.subject")
            .bind(kinds).bind(subjects).bind(opened).execute(&self.pool).await?;
        Ok(())
    }
    /// When an alert is to be told; `None` while there is none.
    pub(super) async fn alerts_due(&self) -> Result<Option<i64>, ApiError> {
        let Some(operator) = &self.operator else {
            return Ok(None);
        };
        let untold: bool = sqlx::query_scalar(&format!(
            "SELECT EXISTS(SELECT 1 FROM zuse_rust_operator_alerts WHERE {UNTOLD})"
        ))
        .fetch_one(&self.pool)
        .await?;
        Ok(untold.then(|| operator.retry_at.load(Ordering::Relaxed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alerts_go_to_a_person_never_to_a_channel() {
        let parse = Operator::parse;
        assert!(parse(None).unwrap().is_none());
        assert!(parse(Some(" ")).unwrap().is_none());
        let person = parse(Some("T0AB12/U0CD34")).unwrap().unwrap();
        assert_eq!(
            (person.team.as_str(), person.user.as_str()),
            ("T0AB12", "U0CD34")
        );
        for refused in ["T0AB12", "T0AB12/C0CD34", "T0AB12/#alerts", "U0CD34/T0AB12"] {
            assert!(parse(Some(refused)).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_bad_minute_is_one_short_message() {
        assert_eq!(
            message(&[("message:not-delivered", "message AB is <late> & lost")]),
            "The Zuse server needs a look:\n• *A message has not reached its computer*: message AB is &lt;late&gt; &amp; lost"
        );
        let many = vec![("cost:standby", "one machine"); 12];
        let text = message(&many);
        assert_eq!(text.lines().count(), 1 + NAMED + 1);
        assert!(text.starts_with("The Zuse server needs a look, 12 things:"));
        assert!(text.ends_with("… and 2 more"));
    }

    /// PostgreSQL: an alert is told once when it opens, again after Slack
    /// refused it, and again only when it closed and opened anew.
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn an_alert_is_told_once_each_time_it_opens() {
        use crate::slack::tests::{finish, fixture, link, slack_posts};
        let (admin, pool, schema, mut slack, calls) = fixture().await;
        let table = include_str!("../../migrations/0053_provider_machine_reconciliation.sql");
        let table = &table[table
            .find("CREATE TABLE IF NOT EXISTS zuse_rust_operator_alerts")
            .unwrap()..];
        let notify = include_str!("../../migrations/0043_work_wakeups.sql");
        let notify = &notify[notify
            .find("CREATE OR REPLACE FUNCTION zuse_cloud_notify_work")
            .unwrap()..];
        for sql in [
            &table[..table.find(");").unwrap() + 2],
            &notify[..notify.find("END $body$;").unwrap() + 11],
            "INSERT INTO zuse_rust_operator_alerts(kind,subject,summary,first_seen_at,last_seen_at) VALUES('cost:standby','old','from before',1,1)",
            include_str!("../../migrations/0126_tell_operator_alerts.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        let open = async |subject: &str, at: i64| {
            sqlx::query("INSERT INTO zuse_rust_operator_alerts(kind,subject,summary,first_seen_at,last_seen_at) VALUES('message:not-delivered',$1,$1,$2,$2) ON CONFLICT(kind,subject) DO UPDATE SET first_seen_at=CASE WHEN zuse_rust_operator_alerts.resolved_at IS NULL THEN zuse_rust_operator_alerts.first_seen_at ELSE EXCLUDED.first_seen_at END,last_seen_at=EXCLUDED.last_seen_at,resolved_at=NULL")
                .bind(subject).bind(at).execute(&pool).await.unwrap();
        };
        open("first", 10).await;
        // Nobody to tell: nothing is due and nothing is sent.
        slack.work_once().await.unwrap();
        assert_eq!(slack.alerts_due().await.unwrap(), None);

        // Zuse is not installed there yet: tried again later, not lost.
        slack.operator = Operator::parse(Some("T_WORKSPACE/U_ADA"))
            .unwrap()
            .map(Arc::new);
        slack.work_once().await.unwrap();
        assert!(slack_posts(&calls).is_empty());
        assert!(slack.next_due().await.unwrap().is_some_and(|at| at > now()));

        link(&slack).await;
        slack.operator = Operator::parse(Some("T_WORKSPACE/U_ADA"))
            .unwrap()
            .map(Arc::new);
        open("second", 20).await;
        slack.work_once().await.unwrap();
        let posts = slack_posts(&calls);
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert!(posts[0].contains("first") && posts[0].contains("second"));
        assert!(!posts[0].contains("from before"));
        assert_eq!(slack.next_due().await.unwrap(), None);
        let to = calls.lock().unwrap().last().unwrap().1["channel"].clone();
        assert_eq!(to, "U_ADA");

        // It lasts: said once.
        open("first", 30).await;
        slack.work_once().await.unwrap();
        assert_eq!(slack_posts(&calls).len(), 1);
        // It closed and opened again: news.
        sqlx::query("UPDATE zuse_rust_operator_alerts SET resolved_at=40 WHERE subject='first'")
            .execute(&pool)
            .await
            .unwrap();
        slack.work_once().await.unwrap();
        assert_eq!(slack_posts(&calls).len(), 1);
        open("first", 50).await;
        assert!(slack.next_due().await.unwrap().is_some());
        slack.work_once().await.unwrap();
        assert_eq!(slack_posts(&calls).len(), 2);
        finish(admin, pool, schema).await;
    }
}
