//! Split workspace machine time by the sender of the active turn (a team
//! Intern's owner on its computer).
use crate::error::ApiError;
use serde_json::Value;
use sqlx::{PgConnection, Postgres, Transaction};
use std::collections::BTreeMap;

pub(super) async fn installed(conn: &mut PgConnection) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM pg_attribute
         WHERE attrelid=to_regclass('zuse_rust_task_command_execution')
           AND attname='usage_started_at' AND NOT attisdropped)",
    )
    .fetch_one(conn)
    .await?)
}

pub(crate) async fn start(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
    command: &str,
    now: i64,
) -> Result<(), ApiError> {
    if !row["account_id"]
        .as_str()
        .is_some_and(|id| id.starts_with("organization:"))
        || !installed(tx).await?
    {
        return Ok(());
    }
    sqlx::query(
        "UPDATE zuse_rust_task_command_execution e
         SET usage_started_at=$3, usage_membership_id=COALESCE(
             CASE WHEN $5 THEN $4 END,
             (SELECT q.actor->>'membershipId' FROM zuse_rust_task_command_queue q
              WHERE q.workspace_id=e.workspace_id AND q.session_id=e.session_id
                AND q.claimed_command_id=e.command_id),
             (SELECT a.acceptance->>'senderMembershipId' FROM zuse_rust_task_command_actions a
              WHERE a.workspace_id=e.workspace_id AND a.command_id=e.command_id),
             $4)
         WHERE e.workspace_id=$1 AND e.command_id=$2 AND e.message_id IS NOT NULL
           AND e.usage_started_at IS NULL",
    )
    .bind(row["workspace_id"].as_str())
    .bind(command)
    .bind(now)
    .bind(row["request_config"]["sharingPolicy"]["creatorMembershipId"].as_str())
    // A team Intern's turns run as, and spend for, its owner.
    .bind(crate::access::WorkspaceChat::from_row(row).is_ok_and(|chat| chat.team_intern()))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

struct Turn {
    membership: String,
    start: i64,
    end: i64,
}

pub(crate) async fn allocate(
    tx: &mut Transaction<'_, Postgres>,
    resource: &Value,
    start: i64,
    end: i64,
    billed_ms: i64,
    micros: i64,
) -> Result<BTreeMap<String, i64>, ApiError> {
    if resource["kind"] != "workspace" {
        return Ok(BTreeMap::new());
    }
    let creator = super::member_limits::creator(tx, resource).await?;
    let turns = if installed(tx).await? {
        let rows: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT usage_membership_id AS membership, usage_started_at AS start,
                 CASE WHEN state IN ('starting','running','waiting-input') THEN $3 ELSE updated_at END AS end
             FROM zuse_rust_task_command_execution
             WHERE workspace_id=$1 AND usage_membership_id IS NOT NULL AND usage_started_at<$3
               AND (updated_at>$2 OR state IN ('starting','running','waiting-input'))
             ORDER BY usage_started_at, command_id",
        )
        .bind(resource["id"].as_str()).bind(start).bind(end).fetch_all(&mut **tx).await?;
        rows.into_iter()
            .map(|(membership, start, end)| Turn {
                membership,
                start,
                end,
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(split(
        creator.as_deref(),
        &turns,
        start,
        end,
        billed_ms,
        micros,
    ))
}

fn split(
    creator: Option<&str>,
    turns: &[Turn],
    start: i64,
    end: i64,
    billed_ms: i64,
    micros: i64,
) -> BTreeMap<String, i64> {
    if start >= end || turns.is_empty() {
        return creator
            .map(|id| (id.to_owned(), micros))
            .into_iter()
            .collect();
    }
    let mut edges = BTreeMap::<i64, (Vec<usize>, Vec<usize>)>::new();
    edges.entry(start).or_default();
    edges.entry(end).or_default();
    for (index, turn) in turns.iter().enumerate() {
        let from = turn.start.max(start);
        let to = turn.end.min(end);
        if from < to {
            edges.entry(from).or_default().0.push(index);
            edges.entry(to).or_default().1.push(index);
        }
    }
    let mut active = std::collections::BTreeSet::new();
    let mut before = start;
    let mut active_ms = 0;
    let mut weights = BTreeMap::new();
    for (at, (starts, ends)) in edges {
        if let Some(&index) = active.last() {
            let turn: &Turn = &turns[index];
            *weights.entry(turn.membership.as_str()).or_default() += at - before;
            active_ms += at - before;
        }
        before = at;
        for index in ends {
            active.remove(&index);
        }
        active.extend(starts);
    }
    let total = billed_ms.max(active_ms);
    if let Some(creator) = creator {
        *weights.entry(creator).or_default() += total - active_ms;
    }
    prorate(
        weights.into_iter().map(|(id, ms)| (id.to_owned(), ms)),
        total,
        micros,
    )
}

pub(super) fn prorate(
    weights: impl IntoIterator<Item = (String, i64)>,
    total: i64,
    amount: i64,
) -> BTreeMap<String, i64> {
    let mut result = BTreeMap::new();
    let (mut seen, mut allocated) = (0, 0);
    if total <= 0 {
        return result;
    }
    for (member, weight) in weights {
        seen += weight;
        let through = (i128::from(amount) * i128::from(seen) / i128::from(total)) as i64;
        if through > allocated {
            result.insert(member, through - allocated);
        }
        allocated = through;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_sender_owns_the_overlap_and_idle_time_stays_with_creator() {
        let turns = [
            Turn {
                membership: "a".into(),
                start: 2,
                end: 8,
            },
            Turn {
                membership: "b".into(),
                start: 4,
                end: 6,
            },
        ];
        let shares = split(Some("creator"), &turns, 0, 10, 10, 101);
        assert_eq!(
            shares,
            BTreeMap::from([("a".into(), 40), ("b".into(), 20), ("creator".into(), 41)])
        );
    }
}
