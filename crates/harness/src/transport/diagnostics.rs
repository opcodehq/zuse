//! Bounded, observational cache diagnostics. Never retain prompt text or secrets.
use super::{Attempt, Protocol, Route};
use crate::Message;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::Write,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Timing {
    pub tool_total_ms: Option<f64>,
    pub tool_calls: Option<u64>,
    pub storage_total_ms: Option<f64>,
    pub admission_ms: Option<f64>,
    pub preparation_ms: Option<f64>,
    pub headers_ms: Option<f64>,
    pub first_content_ms: Option<f64>,
    pub first_text_ms: Option<f64>,
    pub stream_ms: Option<f64>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrefixChange {
    #[default]
    FirstRequest,
    Account,
    Model,
    Configuration,
    History,
    Append,
    Unchanged,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CacheRead {
    #[default]
    Unknown,
    Observed,
    Zero,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheDiagnostic {
    pub read: CacheRead,
    pub prefix_change: PrefixChange,
}
struct Entry {
    connection: String,
    model: String,
    config: String,
    len: usize,
    hash: [u8; 32],
}
pub(super) struct Probe {
    key: (String, String),
    entry: Entry,
    change: PrefixChange,
}
#[derive(Default)]
pub(super) struct Monitor(Mutex<HashMap<(String, String), Entry>>);
struct HashWriter(Sha256);
impl Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Monitor {
    pub fn begin(
        &self,
        root: &str,
        agent: &str,
        connection: &str,
        model: &str,
        config: &str,
        messages: &[Message],
    ) -> Probe {
        let key = (root.into(), agent.into());
        let previous = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .map(|p| {
                (
                    p.connection.clone(),
                    p.model.clone(),
                    p.config.clone(),
                    p.len,
                    p.hash,
                )
            });
        let mut hash = HashWriter(Sha256::new());
        let mut prefix = None;
        for (i, message) in messages.iter().enumerate() {
            serde_json::to_writer(&mut hash, message).expect("message hashes serialize");
            hash.0.update([0]);
            if previous.as_ref().is_some_and(|p| p.3 == i + 1) {
                prefix = Some(<[u8; 32]>::from(hash.0.clone().finalize()));
            }
        }
        let hash = hash.0.finalize().into();
        let change = match &previous {
            None => PrefixChange::FirstRequest,
            Some(p) if p.0 != connection => PrefixChange::Account,
            Some(p) if p.1 != model => PrefixChange::Model,
            Some(p) if p.2 != config => PrefixChange::Configuration,
            Some(p) if p.3 > messages.len() || (p.3 > 0 && prefix != Some(p.4)) => {
                PrefixChange::History
            }
            Some(p) if p.3 < messages.len() => PrefixChange::Append,
            _ => PrefixChange::Unchanged,
        };
        Probe {
            key,
            entry: Entry {
                connection: connection.into(),
                model: model.into(),
                config: config.into(),
                len: messages.len(),
                hash,
            },
            change,
        }
    }
    pub fn finish(&self, probe: Probe, attempt: &mut Attempt) {
        attempt.cache = CacheDiagnostic {
            prefix_change: probe.change,
            read: match attempt.usage.as_ref().and_then(|u| u.cached_tokens) {
                Some(0) => CacheRead::Zero,
                Some(_) => CacheRead::Observed,
                None => CacheRead::Unknown,
            },
        };
        if attempt.dispatched && attempt.error_code.is_none() {
            let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if entries.len() >= 4096
                && !entries.contains_key(&probe.key)
                && let Some(key) = entries.keys().next().cloned()
            {
                entries.remove(&key);
            }
            entries.insert(probe.key, probe.entry);
        }
    }
}

const MINUTE: Duration = Duration::from_secs(60);

/// How long a provider keeps a conversation after it last read it. Claude's
/// says five minutes for the kind of entry we ask for, and OpenAI's thirty
/// since GPT-5.6. The makers of open models promise nothing: the same model
/// kept one for six minutes and had dropped another (2026-12-30).
pub(super) fn keeps(route: &Route, model: &str) -> Option<Duration> {
    let model = model.rsplit('/').next().unwrap_or(model);
    if model.starts_with("claude-") {
        return Some(5 * MINUTE);
    }
    let kept = ["gpt-5.6", "gpt-6"].iter().any(|it| model.starts_with(it));
    (kept && route.protocol == Protocol::Responses).then_some(30 * MINUTE)
}
/// The time counts from when the request went out, not from the end of a long
/// answer.
pub(super) fn cached_until(
    attempt: &Attempt,
    keeps: Option<Duration>,
    asked: SystemTime,
) -> Option<i64> {
    let usage = attempt.usage.as_ref()?;
    let kept = usage.cached_tokens.unwrap_or(0) + usage.cache_write_tokens.unwrap_or(0) > 0;
    if !kept || attempt.error_code.is_some() {
        return None;
    }
    let until = asked.duration_since(UNIX_EPOCH).ok()? + keeps?;
    until.as_millis().try_into().ok()
}
