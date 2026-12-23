//! Preserve normalized history in the application's own profile after CLI exports are pruned.
use crate::{Data, Record, ServiceTierWindow, SessionLink};
use chrono::DateTime;
use rusqlite::{Connection, params};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

pub struct Ledger {
    db: Connection,
}
impl Ledger {
    pub fn open(path: &Path) -> Result<Self, rusqlite::Error> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS usage_records (id TEXT PRIMARY KEY NOT NULL, record_json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS usage_session_links (chat_id TEXT NOT NULL, source_id TEXT NOT NULL, session_id TEXT NOT NULL, PRIMARY KEY(chat_id,source_id,session_id));
             CREATE TABLE IF NOT EXISTS usage_service_tier_windows (chat_id TEXT NOT NULL, session_id TEXT NOT NULL, start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL, fast INTEGER NOT NULL, PRIMARY KEY(chat_id,session_id,start_ms));",
        )?;
        Ok(Self { db })
    }
    pub fn merge(&mut self, mut scanned: Data) -> Result<Data, rusqlite::Error> {
        let mut records: BTreeMap<String, Record> = BTreeMap::new();
        {
            let mut statement = self
                .db
                .prepare("SELECT id,record_json FROM usage_records ORDER BY id")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let json: String = row.get(1)?;
                let record = serde_json::from_str::<Record>(&json).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        1,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?;
                records.insert(row.get(0)?, record);
            }
        }
        // Reconcile obsolete Codex record IDs for rollouts that are still
        // readable on disk (e.g. repeated cumulative totals imported before
        // deduplication), while preserving saved history for pruned rollouts.
        let mut scanned_codex_ids_by_provenance: HashMap<String, HashSet<String>> = HashMap::new();
        for record in &scanned.records {
            if record.source_id == "codex" && !record.provenance.is_empty() {
                scanned_codex_ids_by_provenance
                    .entry(record.provenance.clone())
                    .or_default()
                    .insert(record.id.clone());
            }
        }
        let obsolete_codex_ids: Vec<String> = records
            .iter()
            .filter_map(|(id, existing)| {
                if existing.source_id != "codex" {
                    return None;
                }
                let live_ids = scanned_codex_ids_by_provenance.get(&existing.provenance)?;
                (!live_ids.contains(id)).then(|| id.clone())
            })
            .collect();

        let transaction = self.db.transaction()?;
        for obsolete_id in &obsolete_codex_ids {
            transaction.execute(
                "DELETE FROM usage_records WHERE id = ?1",
                params![obsolete_id],
            )?;
            records.remove(obsolete_id);
        }
        for mut record in scanned.records {
            if let Some(previous) = records.get(&record.id) {
                if previous.tokens.total() > record.tokens.total() {
                    continue;
                }
                if record.cost_usd.is_none() {
                    record.cost_usd = previous.cost_usd;
                }
                // A finished log is read again on every scan.
                if *previous == record {
                    continue;
                }
            }
            let json = serde_json::to_string(&record)
                .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
            transaction.execute("INSERT INTO usage_records(id,record_json) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET record_json=excluded.record_json",params![record.id,json])?;
            records.insert(record.id.clone(), record);
        }
        {
            let mut insert = transaction.prepare_cached("INSERT OR IGNORE INTO usage_session_links(chat_id,source_id,session_id) VALUES(?1,?2,?3)")?;
            for link in &scanned.session_links {
                insert.execute(params![link.chat_id, link.source_id, link.session_id])?;
            }
        }
        {
            let mut insert = transaction.prepare_cached(
                "INSERT INTO usage_service_tier_windows(chat_id,session_id,start_ms,end_ms,fast) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(chat_id,session_id,start_ms) DO UPDATE SET end_ms=excluded.end_ms, fast=excluded.fast",
            )?;
            for window in &scanned.service_tier_windows {
                insert.execute(params![
                    window.chat_id,
                    window.session_id,
                    window.start.timestamp_millis(),
                    window.end.timestamp_millis(),
                    i64::from(window.fast),
                ])?;
            }
        }
        scanned.session_links = {
            let mut select = transaction
                .prepare("SELECT chat_id,source_id,session_id FROM usage_session_links")?;
            select
                .query_map([], |row| {
                    Ok(SessionLink {
                        chat_id: row.get(0)?,
                        source_id: row.get(1)?,
                        session_id: row.get(2)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        scanned.service_tier_windows = {
            let mut select = transaction.prepare(
                "SELECT chat_id,session_id,start_ms,end_ms,fast FROM usage_service_tier_windows",
            )?;
            select
                .query_map([], |row| {
                    let start_ms: i64 = row.get(2)?;
                    let end_ms: i64 = row.get(3)?;
                    let fast: i64 = row.get(4)?;
                    Ok(DateTime::from_timestamp_millis(start_ms)
                        .zip(DateTime::from_timestamp_millis(end_ms))
                        .map(|(start, end)| ServiceTierWindow {
                            chat_id: row.get(0).unwrap_or_default(),
                            session_id: row.get(1).unwrap_or_default(),
                            start,
                            end,
                            fast: fast != 0,
                        }))
                })?
                .filter_map(|r| r.transpose())
                .collect::<Result<Vec<_>, _>>()?
        };
        transaction.commit()?;
        scanned.records = records.into_values().collect();
        scanned.apply_service_tier_windows();
        scanned.deduplicate();
        for status in &mut scanned.sources {
            status.record_count = scanned
                .records
                .iter()
                .filter(|r| r.source_id == status.id)
                .count();
        }
        Ok(scanned)
    }
}
