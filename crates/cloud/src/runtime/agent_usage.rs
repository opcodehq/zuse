use super::*;
use crate::access::{Access, ChatOperation, WorkspaceChat};
use sqlx::Row;
use zuse_protocol::usage::{
    CHECKPOINT_RECORD_LIMIT, CheckpointUsage, CostStatus, FundingSource, MachineMinutes,
    ScopedSummary, Summary, SummaryRequest, TokenCounts,
};
use zuse_usage::aggregate::{AttributedUsage, usage_summary};

fn title_context(owner: &str, workspace: &str, chat: &str) -> String {
    format!("agent-usage-title:{owner}:{workspace}:{chat}")
}

const PRESENT: &str = "SELECT to_regclass('zuse_cloud_agent_usage_records') IS NOT NULL";

/// The usage of computers `$1`, added up by the database: a chat keeps a
/// record per model request, thousands of them, and its cost is asked for
/// after every turn (EGRESS-16). One row per chat, model, funding and day,
/// the most detail any report shows.
const TOTALS: &str = "SELECT workspace_id,session_id,record->>'model' AS model,record->>'funding' AS funding,
       MIN(started_at) AS started_at,MAX(ended_at) AS ended_at,
       bool_or(COALESCE((record->>'partial')::boolean,false)) AS partial,
       COUNT(*) AS records,COUNT(cost) AS priced,SUM(cost) AS cost,
       COALESCE(SUM((record#>>'{tokens,inputTokens}')::bigint),0)::bigint AS input,
       COALESCE(SUM((record#>>'{tokens,outputTokens}')::bigint),0)::bigint AS output,
       COALESCE(SUM((record#>>'{tokens,cacheReadTokens}')::bigint),0)::bigint AS cache_read,
       COALESCE(SUM((record#>>'{tokens,cacheCreationTokens}')::bigint),0)::bigint AS cache_creation,
       COALESCE(SUM((record#>>'{tokens,reasoningTokens}')::bigint),0)::bigint AS reasoning
     FROM (SELECT *,CASE WHEN (record->>'costUsd')::float8>=0 THEN (record->>'costUsd')::float8 END AS cost
       FROM zuse_cloud_agent_usage_records
       WHERE workspace_id=ANY($1) AND ($2::text IS NULL OR session_id=$2)
         AND ($3::bigint IS NULL OR ended_at>=$3) AND ($4::bigint IS NULL OR started_at<$4)) r
     GROUP BY 1,2,3,4,ended_at/86400000";

fn invalid() -> ApiError {
    ApiError::unavailable("agent_usage_invalid")
}

/// One row of [`TOTALS`], not labelled yet.
fn total(row: &sqlx::postgres::PgRow) -> Result<AttributedUsage, ApiError> {
    let time = |column: &str| -> Result<_, ApiError> {
        chrono::DateTime::from_timestamp_millis(row.try_get(column)?).ok_or_else(invalid)
    };
    let count = |column: &str| -> Result<u64, ApiError> {
        u64::try_from(row.try_get::<i64, _>(column)?).map_err(|_| invalid())
    };
    let records = count("records")? as usize;
    Ok(AttributedUsage {
        machine_id: row.try_get("workspace_id")?,
        machine_label: String::new(),
        chat_id: row.try_get("session_id")?,
        chat_label: String::new(),
        model: row.try_get::<Option<_>, _>("model")?.ok_or_else(invalid)?,
        funding: row
            .try_get::<Option<String>, _>("funding")?
            .map(|funding| serde_json::from_value::<FundingSource>(funding.into()))
            .transpose()
            .map_err(|_| invalid())?,
        started_at: time("started_at")?,
        ended_at: time("ended_at")?,
        partial: row.try_get("partial")?,
        summary: Summary {
            tokens: TokenCounts {
                input_tokens: count("input")?,
                output_tokens: count("output")?,
                cache_read_tokens: count("cache_read")?,
                cache_creation_tokens: count("cache_creation")?,
                reasoning_tokens: count("reasoning")?,
            },
            cost_usd: row.try_get("cost")?,
            cost_status: CostStatus::of(count("priced")? as usize, records),
            record_count: records,
            possible_duplicate_count: 0,
        },
    })
}

impl RuntimeControl {
    pub(super) async fn save_agent_usage(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &str,
        workspace: &str,
        chat: &zuse_protocol::Chat,
        usage: &CheckpointUsage,
        now: i64,
    ) -> Result<(), ApiError> {
        if !crate::db::schema::present_in(tx, PRESENT).await? {
            return Ok(());
        }
        if usage.records.len() > CHECKPOINT_RECORD_LIMIT {
            return Ok(());
        }
        let title = chat
            .title
            .as_deref()
            .map(|title| {
                self.master
                    .seal_api(&title_context(owner, workspace, &chat.id), title)
            })
            .transpose()
            .map_err(|_| ApiError::unavailable("agent_usage_invalid"))?;
        sqlx::query("INSERT INTO zuse_cloud_agent_usage_sessions(workspace_id,session_id,partial,encrypted_title,updated_at) VALUES($1,$2,$3,$4,$5) ON CONFLICT(workspace_id,session_id) DO UPDATE SET partial=EXCLUDED.partial,encrypted_title=EXCLUDED.encrypted_title,updated_at=EXCLUDED.updated_at")
            .bind(workspace).bind(&chat.id).bind(usage.partial).bind(title).bind(now).execute(&mut **tx).await?;
        let mut records = std::collections::BTreeMap::new();
        for record in &usage.records {
            if record.id.len() <= 128
                && record.model.len() <= 256
                && record.started_at <= record.ended_at
            {
                records.insert(&record.id, record);
            }
        }
        let records = Value::Array(
            records
                .into_values()
                .map(|record| {
                    json!({
                        "id": record.id, "started": record.started_at.timestamp_millis(),
                        "ended": record.ended_at.timestamp_millis(), "usage": record,
                    })
                })
                .collect(),
        );
        sqlx::query("INSERT INTO zuse_cloud_agent_usage_records(workspace_id,session_id,record_id,started_at,ended_at,record) SELECT $1,$2,value->>'id',(value->>'started')::bigint,(value->>'ended')::bigint,value->'usage' FROM jsonb_array_elements($3) ON CONFLICT(workspace_id,session_id,record_id) DO UPDATE SET started_at=EXCLUDED.started_at,ended_at=EXCLUDED.ended_at,record=zuse_cloud_agent_usage_records.record || jsonb_strip_nulls(EXCLUDED.record)")
            .bind(workspace).bind(&chat.id).bind(records).execute(&mut **tx).await?;
        Ok(())
    }

    /// `computers` are the rows of all the owner's computers, as
    /// `AccountComputers::rows` holds them.
    pub async fn agent_usage(
        &self,
        access: &Access,
        request: &SummaryRequest,
        computers: &[Value],
    ) -> Result<ScopedSummary, ApiError> {
        if request
            .since
            .zip(request.until)
            .is_some_and(|(from, to)| from > to)
            || ((request.chat_id.is_some() || request.thread_id.is_some())
                && request.machine_id.is_none())
            || (request.chat_id.is_some() && request.thread_id.is_some())
        {
            return Err(ApiError::bad_request("invalid_agent_usage_scope"));
        }
        if !crate::db::schema::present(&self.pool, PRESENT).await? {
            return Err(ApiError::unavailable("agent_usage_unavailable"));
        }
        let now = chrono::Utc::now();
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let workspace_labels = computers
            .iter()
            .filter(|row| {
                row["state"] != "deleted"
                    && request
                        .machine_id
                        .as_deref()
                        .is_none_or(|id| row["workspace_id"] == id)
            })
            .filter_map(|row| {
                WorkspaceChat::from_row(row)
                    .ok()?
                    .authorize(access, ChatOperation::Read)
                    .ok()?;
                if request
                    .thread_id
                    .as_deref()
                    .is_some_and(|thread| row["chat_id"].as_str() != Some(thread))
                {
                    return None;
                }
                let id = row["workspace_id"].as_str()?;
                let label = crate::store::Workspace { row: row.clone() }.public();
                Some((
                    id.to_owned(),
                    label["title"]
                        .as_str()
                        .unwrap_or("Cloud computer")
                        .to_owned(),
                ))
            })
            .collect::<std::collections::HashMap<_, _>>();
        if request.machine_id.is_some() && workspace_labels.is_empty() {
            return Err(ApiError::not_found("cloud_workspace_not_found"));
        }
        let ids: Vec<_> = workspace_labels.keys().cloned().collect();
        let rows = sqlx::query(TOTALS)
            .bind(&ids)
            .bind(&request.chat_id)
            .bind(request.since.map(|time| time.timestamp_millis()))
            .bind(request.until.map(|time| time.timestamp_millis()))
            .fetch_all(&mut *tx)
            .await?;
        // Every chat with usage or a saved history, and its title.
        let chats: Vec<(String, String, bool, Option<String>)> = sqlx::query_as("SELECT workspace_id,session_id,partial,encrypted_title FROM zuse_cloud_agent_usage_sessions
    WHERE workspace_id=ANY($1) AND ($2::text IS NULL OR session_id=$2)
    UNION ALL
    SELECT h.workspace_id,h.session_id,true,NULL FROM zuse_rust_task_history_sessions h
    WHERE h.workspace_id=ANY($1) AND ($2::text IS NULL OR h.session_id=$2) AND NOT EXISTS (
        SELECT 1 FROM zuse_cloud_agent_usage_sessions s
        WHERE s.workspace_id=h.workspace_id AND s.session_id=h.session_id
    )")
            .bind(&ids).bind(&request.chat_id).fetch_all(&mut *tx).await?;
        let covered = chats
            .iter()
            .map(|(machine, ..)| machine)
            .collect::<std::collections::HashSet<_>>()
            .len();
        let partial = covered != ids.len() || chats.iter().any(|(_, _, partial, _)| *partial);
        let chat_labels = chats
            .iter()
            .filter_map(|(machine, chat, _, title)| {
                let title = self
                    .master
                    .open_api(
                        &title_context(&access.owner_id, machine, chat),
                        title.as_deref()?,
                    )
                    .ok()?;
                let title = std::str::from_utf8(&title).ok()?.to_owned();
                Some(((machine.as_str(), chat.as_str()), title))
            })
            .collect::<std::collections::HashMap<_, _>>();
        let mut usage = rows.iter().map(total).collect::<Result<Vec<_>, _>>()?;
        for row in &mut usage {
            row.machine_label = workspace_labels[&row.machine_id].clone();
            row.chat_label = chat_labels
                .get(&(row.machine_id.as_str(), row.chat_id.as_str()))
                .cloned()
                .unwrap_or_else(|| "Untitled chat".into());
        }
        let mut report = usage_summary(&usage, request, partial, now);
        if request.chat_id.is_none() {
            let reported = report
                .by_machine
                .iter()
                .map(|group| group.key.as_str())
                .collect::<std::collections::HashSet<_>>();
            let quiet_machines = workspace_labels
                .into_iter()
                .filter(|(id, _)| !reported.contains(id.as_str()))
                .map(|(key, label)| zuse_protocol::usage::Group {
                    key,
                    label,
                    started_at: None,
                    ended_at: None,
                    source_ids: Vec::new(),
                    summary: Default::default(),
                })
                .collect::<Vec<_>>();
            report.by_machine.extend(quiet_machines);
            report.by_machine.sort_by(|a, b| {
                b.summary
                    .cost_usd
                    .unwrap_or(-1.)
                    .total_cmp(&a.summary.cost_usd.unwrap_or(-1.))
                    .then_with(|| a.label.cmp(&b.label))
            });
        }
        if let Some(machine) = request
            .machine_id
            .as_ref()
            .filter(|_| request.chat_id.is_none())
        {
            // Rates are applied during settlement. Compute never shares the model estimate.
            let compute: Option<(Value, i64)> = sqlx::query_as("SELECT to_jsonb(p),COALESCE((SELECT SUM(l.amount_micros)::bigint FROM api_cloud_billing_usage u JOIN api_cloud_billing_ledger l ON l.entry_id='ledger:machine-time:'||u.entry_id WHERE u.period_id=p.period_id AND u.resource_kind='workspace' AND u.resource_id=$3 AND l.kind='machine-time' AND u.status IN ('confirmed','corrected')),0) FROM api_cloud_billing_periods p WHERE p.account_id=$1 AND p.period_start<=$2 AND p.period_end>$2 AND p.price_catalog_version IN ($4,$5) ORDER BY p.period_start DESC LIMIT 1")
                .bind(&access.owner_id).bind(now.timestamp_millis()).bind(machine).bind(crate::billing::plans::CATALOG_VERSION).bind(crate::billing::plans::LEGACY_CATALOG_VERSION).fetch_optional(&mut *tx).await?;
            if let Some((period, micros)) = compute {
                // Billing settles whole days; until a day settles, its time is estimated.
                let unsettled = crate::billing::unsettled::unsettled(
                    &mut tx,
                    &period,
                    Some(machine),
                    now.timestamp_millis(),
                )
                .await?
                .unwrap_or_default();
                report.compute = Some(MachineMinutes {
                    minutes: crate::billing::plans::period_rate(&period)
                        .credit_machine_minutes(micros),
                    period_start: period["period_start"].as_i64().unwrap_or_default(),
                    period_end: period["period_end"].as_i64().unwrap_or_default(),
                    estimated_minutes: unsettled.minutes(),
                    settled_through: unsettled.settled_through,
                });
            }
        }
        tx.commit().await?;
        Ok(report)
    }
}
