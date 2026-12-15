use super::*;
use crate::access::{Access, ChatOperation, WorkspaceChat};
use sqlx::Row;
use zuse_protocol::usage::{
    CHECKPOINT_RECORD_LIMIT, CheckpointUsage, MachineMinutes, MeteredRecord, ScopedSummary,
    SummaryRequest,
};
use zuse_usage::aggregate::{AttributedRecord, scoped_summary};

fn title_context(owner: &str, workspace: &str, chat: &str) -> String {
    format!("agent-usage-title:{owner}:{workspace}:{chat}")
}

const PRESENT: &str = "SELECT to_regclass('zuse_cloud_agent_usage_records') IS NOT NULL";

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

    pub async fn agent_usage(
        &self,
        access: &Access,
        request: &SummaryRequest,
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
        let workspaces: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE account_id=$1 AND state<>'deleted' AND ($2::text IS NULL OR workspace_id=$2)")
            .bind(&access.owner_id).bind(&request.machine_id).fetch_all(&mut *tx).await?;
        let workspace_labels = workspaces
            .iter()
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
        let rows = sqlx::query("SELECT r.workspace_id,r.session_id,r.record,s.encrypted_title FROM zuse_cloud_agent_usage_records r JOIN zuse_cloud_agent_usage_sessions s USING(workspace_id,session_id) WHERE r.workspace_id=ANY($1) AND ($2::text IS NULL OR r.session_id=$2) AND ($3::bigint IS NULL OR r.ended_at >= $3) AND ($4::bigint IS NULL OR r.started_at < $4)")
            .bind(&ids).bind(&request.chat_id)
            .bind(request.since.map(|time| time.timestamp_millis()))
            .bind(request.until.map(|time| time.timestamp_millis()))
            .fetch_all(&mut *tx).await?;
        let mut records = Vec::with_capacity(rows.len());
        let mut chat_labels = std::collections::HashMap::new();
        for row in rows {
            let machine_id: String = row.try_get("workspace_id")?;
            let chat_id: String = row.try_get("session_id")?;
            let usage = serde_json::from_value::<MeteredRecord>(row.try_get("record")?)
                .map_err(|_| ApiError::unavailable("agent_usage_invalid"))?;
            let encrypted: Option<String> = row.try_get("encrypted_title")?;
            let chat_label = chat_labels
                .entry((machine_id.clone(), chat_id.clone()))
                .or_insert_with(|| {
                    encrypted
                        .and_then(|title| {
                            let bytes = self
                                .master
                                .open_api(
                                    &title_context(&access.owner_id, &machine_id, &chat_id),
                                    &title,
                                )
                                .ok()?;
                            std::str::from_utf8(&bytes).ok().map(str::to_owned)
                        })
                        .unwrap_or_else(|| "Untitled chat".into())
                })
                .clone();
            records.push(AttributedRecord {
                machine_label: workspace_labels[&machine_id].clone(),
                machine_id,
                chat_label,
                chat_id,
                usage,
            });
        }
        let covered: Vec<(String, bool)> = sqlx::query_as("SELECT workspace_id,bool_or(partial) FROM (
    SELECT workspace_id,session_id,partial FROM zuse_cloud_agent_usage_sessions
    UNION ALL
    SELECT h.workspace_id,h.session_id,true FROM zuse_rust_task_history_sessions h
    WHERE NOT EXISTS (
        SELECT 1 FROM zuse_cloud_agent_usage_sessions s
        WHERE s.workspace_id=h.workspace_id AND s.session_id=h.session_id
    )
) coverage WHERE workspace_id=ANY($1) AND ($2::text IS NULL OR session_id=$2) GROUP BY workspace_id")
            .bind(&ids).bind(&request.chat_id).fetch_all(&mut *tx).await?;
        let partial = covered.len() != ids.len() || covered.iter().any(|(_, partial)| *partial);
        let mut report = scoped_summary(&records, request, partial, now);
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
