//! Offering agent CLI harness bundles to computers and recording what they
//! adopted (`infra/cloud/HARNESS_BUNDLES.md`).
//!
//! ```text
//! runtime ── POST …/runtime/harness-updates ─────────────▶ record each agent's
//!            HarnessPoll { architecture, agents }          current binding, then
//!                                                          offer one bundle per agent
//! runtime ── POST …/runtime/harness-updates/attestation ─▶ adopted: binding + offer
//!                                                          failed: count a failure
//! ```
//! The registry is operator-written (`crate::harness_bundles`); this module
//! only reads it and keeps per-computer offers, bindings and failures. The
//! workspace row is read for authorization only and never locked for
//! update, so a harness poll never waits on or blocks command admission.
use super::*;
use crate::harness_bundles::{self as registry, Bundle, Channel, Current};
use std::collections::BTreeSet;
use zuse_protocol::cloud_harness_updates as wire;

/// Which harness bundles this deployment offers.
#[derive(Clone, Default)]
pub struct HarnessBundleConfig {
    pub channel: Channel,
}
impl HarnessBundleConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Self {
            channel: Channel::from_env()?,
        })
    }
}

fn short_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 64
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
}
fn binding_valid(binding: &wire::HarnessBinding) -> bool {
    binding.sha256.as_deref().is_none_or(wire::sha256_valid)
        && !binding.version.is_empty()
        && binding.version.len() <= 64
        && wire::name_valid(&binding.state_format)
}
fn poll_valid(poll: &wire::HarnessPoll) -> bool {
    let mut seen = BTreeSet::new();
    matches!(poll.architecture.as_str(), "x86_64" | "aarch64")
        && poll.agents.len() <= wire::AGENTS.len()
        && poll.agents.iter().all(|a| {
            wire::AGENTS.contains(&a.agent.as_str())
                && seen.insert(a.agent.clone())
                && !a.adapters.is_empty()
                && a.adapters.len() <= 8
                && a.adapters.iter().all(|n| wire::name_valid(n))
                && a.current.as_ref().is_none_or(binding_valid)
        })
}

/// Only the most recent failed offer matters. Retirement or successful
/// adoption clears the user-facing warning without erasing failure history.
pub(super) async fn exhausted(
    conn: &mut sqlx::PgConnection,
    id: &str,
    agent: Option<&str>,
) -> Result<Option<(String, String)>, ApiError> {
    Ok(sqlx::query_as(
        "SELECT u.update_id,COALESCE(f.error_code,'harness_update_retries_exhausted')
         FROM zuse_rust_harness_updates u
         JOIN zuse_rust_harness_update_failures f ON f.workspace_id=u.workspace_id AND f.sha256=u.target_sha256
         JOIN zuse_rust_harness_bundles b ON b.sha256=u.target_sha256
         WHERE u.workspace_id=$1 AND u.state='failed' AND f.failures >= $2 AND b.state<>'retired'
           AND ($3::text IS NULL OR u.agent=$3) ORDER BY u.updated_at DESC LIMIT 1",
    )
    .bind(id)
    .bind(registry::MAX_FAILURES)
    .bind(agent)
    .fetch_optional(conn)
    .await?)
}

/// The computer's row, read without a lock, for a runtime credential that
/// still serves a computer meant to be running.
async fn runtime_row_on(
    conn: &mut sqlx::PgConnection,
    id: &str,
    credential: &str,
    now: i64,
) -> Result<Value, ApiError> {
    let row: Option<Value> =
        sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1")
            .bind(id)
            .fetch_optional(conn)
            .await?;
    let row = row.ok_or_else(rejected)?;
    mailbox::runtime_auth(&row, credential, now)?;
    if blocked(&row) || row["desired_state"] != "ready" {
        return Err(ApiError::unauthorized("workspace_runtime_fenced"));
    }
    Ok(row)
}

/// One target per polled agent, from the registry rows of every polled
/// agent read at once: its channel candidates, and the registry row of the
/// bundle it runs now.
fn pick_targets(
    poll: &wire::HarnessPoll,
    bundles: &[Bundle],
    states: &[&str],
    failed: &BTreeSet<String>,
) -> Vec<Bundle> {
    poll.agents
        .iter()
        .filter_map(|agent| {
            let current_sha = agent.current.as_ref().and_then(|c| c.sha256.as_ref());
            let mine = bundles.iter().filter(|b| b.signed.agent == agent.agent);
            let current_row = mine.clone().find(|b| Some(&b.signed.sha256) == current_sha);
            let candidates = mine
                .filter(|b| states.contains(&b.state.as_str()))
                .cloned()
                .collect();
            let current = agent.current.as_ref().map(|binding| Current {
                binding,
                registered: current_row,
            });
            registry::pick_target(current, &agent.adapters, candidates, failed)
        })
        .collect()
}

impl RuntimeControl {
    pub fn with_harness_bundles(mut self, config: HarnessBundleConfig) -> Self {
        self.harness_bundles = config;
        self
    }

    /// Authorize the runtime credential against an unlocked workspace read.
    async fn harness_runtime_row(
        &self,
        id: &str,
        credential: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.runtime_scope_access(id, credential, now).await?;
        runtime_row_on(&mut *self.pool.acquire().await?, id, credential, now).await
    }

    /// The computer's row for a harness poll, read unlocked on `conn`, once
    /// the poll is valid. The caller authorized the credential's scope.
    pub(super) async fn harness_checked_row(
        &self,
        conn: &mut sqlx::PgConnection,
        id: &str,
        credential: &str,
        poll: &wire::HarnessPoll,
        now: i64,
    ) -> Result<Value, ApiError> {
        if !poll_valid(poll) {
            return Err(ApiError::bad_request("invalid_harness_poll"));
        }
        runtime_row_on(conn, id, credential, now).await
    }

    /// `POST /v1/cloud/workspaces/{id}/runtime/harness-updates`.
    #[tracing::instrument(name="cloud_runtime_request", skip_all, fields(workspace=%id, operation="harness_update_poll"))]
    pub async fn harness_update_poll(
        &self,
        id: &str,
        credential: &str,
        poll: wire::HarnessPoll,
        now: i64,
    ) -> Result<wire::HarnessOffer, ApiError> {
        if !poll_valid(&poll) {
            return Err(ApiError::bad_request("invalid_harness_poll"));
        }
        let row = self.harness_runtime_row(id, credential, now).await?;
        let mut conn = self.pool.acquire().await?;
        self.harness_offer_on(&mut conn, &row, &poll, now).await
    }

    /// The harness half of an update check, for a computer whose credential
    /// and row (`row`, read unlocked) were already checked. A fixed number of
    /// statements whatever the number of agents: each agent used to cost
    /// four round trips, plus two per offered bundle.
    pub(super) async fn harness_offer_on(
        &self,
        conn: &mut sqlx::PgConnection,
        row: &Value,
        poll: &wire::HarnessPoll,
        now: i64,
    ) -> Result<wire::HarnessOffer, ApiError> {
        if !super::capabilities::RuntimeCapabilities::recorded(row).has(wire::CAPABILITY) {
            return Ok(wire::HarnessOffer::default());
        }
        let id = required(row, "workspace_id")?;
        let states = self
            .harness_bundles
            .channel
            .states(row["account_id"].as_str());
        let bound: Vec<(&str, &wire::HarnessBinding)> = poll
            .agents
            .iter()
            .filter_map(|a| a.current.as_ref().map(|b| (a.agent.as_str(), b)))
            .collect();
        let column = |f: fn(&wire::HarnessBinding) -> Option<String>| -> Vec<Option<String>> {
            bound.iter().map(|(_, b)| f(b)).collect()
        };
        let bound_agents: Vec<&str> = bound.iter().map(|(a, _)| *a).collect();
        let bound_shas = column(|b| b.sha256.clone());
        let mut tx = sqlx::Connection::begin(&mut *conn).await?;
        let mut adoption_changed = false;
        if !bound.is_empty() {
            sqlx::query("INSERT INTO zuse_rust_harness_bindings(workspace_id,agent,sha256,version,state_format,reported_at) SELECT $1,b.agent,b.sha256,b.version,b.state_format,$6 FROM UNNEST($2::text[],$3::text[],$4::text[],$5::text[]) AS b(agent,sha256,version,state_format) ON CONFLICT(workspace_id,agent) DO UPDATE SET sha256=EXCLUDED.sha256,version=EXCLUDED.version,state_format=EXCLUDED.state_format,previous_sha256=CASE WHEN zuse_rust_harness_bindings.sha256 IS NOT DISTINCT FROM EXCLUDED.sha256 THEN zuse_rust_harness_bindings.previous_sha256 ELSE zuse_rust_harness_bindings.sha256 END,adopted_at=CASE WHEN zuse_rust_harness_bindings.sha256 IS NOT DISTINCT FROM EXCLUDED.sha256 THEN zuse_rust_harness_bindings.adopted_at END,reported_at=EXCLUDED.reported_at")
                .bind(id)
                .bind(&bound_agents)
                .bind(&bound_shas)
                .bind(column(|b| Some(b.version.clone())))
                .bind(column(|b| Some(b.state_format.clone())))
                .bind(now)
                .execute(&mut *tx)
                .await?;
            // A lost adoption response (including a timeout during sleep)
            // is repaired by the next binding report, not another download.
            adoption_changed = sqlx::query("UPDATE zuse_rust_harness_updates u SET state='adopted',error_code=NULL,attested_at=$4,updated_at=$4 FROM UNNEST($2::text[],$3::text[]) AS b(agent,sha256) WHERE u.workspace_id=$1 AND u.agent=b.agent AND u.target_sha256=b.sha256 AND u.state<>'adopted'")
                .bind(id)
                .bind(&bound_agents)
                .bind(&bound_shas)
                .bind(now)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                > 0;
        }
        let agents: Vec<&str> = poll.agents.iter().map(|a| a.agent.as_str()).collect();
        let rows: Vec<registry::BundleRow> = sqlx::query_as(&format!(
            "SELECT {} FROM zuse_rust_harness_bundles WHERE agent=ANY($1) AND architecture=$2 AND (state=ANY($3) OR sha256=ANY($4))",
            registry::BUNDLE_COLUMNS
        ))
        .bind(&agents)
        .bind(&poll.architecture)
        .bind(&states)
        .bind(&bound_shas)
        .fetch_all(&mut *tx)
        .await?;
        let bundles: Vec<Bundle> = rows.into_iter().map(Bundle::from_row).collect();
        let failed: BTreeSet<String> = sqlx::query_scalar("SELECT sha256 FROM zuse_rust_harness_update_failures WHERE workspace_id=$1 AND failures>=$2")
            .bind(id)
            .bind(registry::MAX_FAILURES)
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .collect();
        let targets = pick_targets(poll, &bundles, &states, &failed);
        let mut directives = Vec::new();
        if !targets.is_empty() {
            let links =
                self.runtime_releases.links.as_ref().ok_or_else(|| {
                    ApiError::unavailable("cloud_runtime_release_store_unavailable")
                })?;
            let fresh: Vec<String> = targets
                .iter()
                .map(|_| uuid::Uuid::new_v4().to_string())
                .collect();
            // The same in-flight offer keeps its id; anything else starts a new attempt.
            let offered: Vec<(String, String)> = sqlx::query_as("INSERT INTO zuse_rust_harness_updates AS u(workspace_id,agent,update_id,target_sha256,state,error_code,offered_at,created_at,updated_at) SELECT $1,t.agent,t.update_id,t.sha256,'offered',NULL,$5,$5,$5 FROM UNNEST($2::text[],$3::text[],$4::text[]) AS t(agent,update_id,sha256) ON CONFLICT(workspace_id,agent) DO UPDATE SET update_id=CASE WHEN u.target_sha256=EXCLUDED.target_sha256 AND u.state='offered' THEN u.update_id ELSE EXCLUDED.update_id END,offered_at=CASE WHEN u.target_sha256=EXCLUDED.target_sha256 AND u.state='offered' THEN u.offered_at ELSE EXCLUDED.offered_at END,target_sha256=EXCLUDED.target_sha256,state='offered',error_code=NULL,attested_at=NULL,updated_at=EXCLUDED.updated_at RETURNING u.agent,u.update_id")
                .bind(id)
                .bind(targets.iter().map(|t| t.signed.agent.as_str()).collect::<Vec<_>>())
                .bind(&fresh)
                .bind(targets.iter().map(|t| t.signed.sha256.as_str()).collect::<Vec<_>>())
                .bind(now)
                .fetch_all(&mut *tx)
                .await?;
            for target in targets {
                let update_id = offered
                    .iter()
                    .find(|(agent, _)| *agent == target.signed.agent)
                    .map(|(_, update_id)| update_id.clone())
                    .ok_or_else(|| ApiError::unavailable("harness_offer_unrecorded"))?;
                let (url, url_expires_at) = links.get_url(&target.artifact_key, now)?;
                directives.push(wire::HarnessDirective {
                    update_id,
                    artifact: wire::HarnessArtifact {
                        compressed_size_bytes: u64::try_from(target.compressed_size_bytes)
                            .map_err(|_| ApiError::unavailable("harness_bundle_invalid"))?,
                        bundle: target.signed,
                        signature: target.signature,
                        url,
                        url_expires_at,
                    },
                });
            }
        }
        Self::resume_waiting_queues_tx(&mut tx, row, now).await?;
        if adoption_changed {
            Self::hint_update_mailbox_tx(&mut tx, id).await?;
        }
        tx.commit().await?;
        if adoption_changed {
            let _ = self.mailbox_changes.send(Arc::from(id));
        }
        self.notify_task_drain();
        Ok(wire::HarnessOffer { directives })
    }

    /// `POST /v1/cloud/workspaces/{id}/runtime/harness-updates/attestation`.
    #[tracing::instrument(name="cloud_runtime_request", skip_all, fields(workspace=%id, operation="harness_update_attestation"))]
    pub async fn harness_update_attest(
        &self,
        id: &str,
        credential: &str,
        attestation: wire::HarnessAttestation,
        now: i64,
    ) -> Result<Value, ApiError> {
        if !wire::AGENTS.contains(&attestation.agent.as_str())
            || !wire::sha256_valid(&attestation.sha256)
            || !wire::version_valid(&attestation.version)
            || attestation
                .previous_sha256
                .as_deref()
                .is_some_and(|s| !wire::sha256_valid(s))
            || attestation
                .error_code
                .as_deref()
                .is_some_and(|c| !short_code(c))
            || attestation.update_id.as_deref().is_some_and(|u| {
                u.is_empty()
                    || u.len() > 128
                    || !u
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            })
        {
            return Err(ApiError::bad_request("invalid_harness_attestation"));
        }
        let row = self.harness_runtime_row(id, credential, now).await?;
        let mut tx = self.pool.begin().await?;
        let prior: Option<(String, String, String)> = sqlx::query_as("SELECT update_id,target_sha256,CASE WHEN state='failed' AND error_code='harness_update_timed_out' THEN 'offered' ELSE state END FROM zuse_rust_harness_updates WHERE workspace_id=$1 AND agent=$2 FOR UPDATE")
            .bind(id)
            .bind(&attestation.agent)
            .fetch_optional(&mut *tx)
            .await?;
        // Only the attempt in flight counts; a duplicate or stale report changes nothing.
        let current_attempt = prior.as_ref().filter(|(update_id, sha, state)| {
            state == "offered"
                && *sha == attestation.sha256
                && attestation
                    .update_id
                    .as_deref()
                    .is_none_or(|u| u == update_id)
        });
        match attestation.outcome {
            wire::HarnessOutcome::Adopted => {
                let state_format: String = sqlx::query_scalar(
                    "SELECT state_format FROM zuse_rust_harness_bundles WHERE sha256=$1 AND agent=$2",
                )
                .bind(&attestation.sha256)
                .bind(&attestation.agent)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| ApiError::conflict("harness_bundle_unknown"))?;
                if !super::update_attempts::may_pin(
                    &mut tx,
                    id,
                    &attestation.agent,
                    attestation.update_id.as_deref(),
                    &attestation.sha256,
                )
                .await?
                {
                    super::update_attempts::outcome(
                        &mut tx,
                        id,
                        &attestation.agent,
                        attestation.update_id.as_deref(),
                        "adopted",
                    )
                    .await?;
                    tx.commit().await?;
                    return Ok(json!({"recorded":true}));
                }
                super::update_attempts::outcome(
                    &mut tx,
                    id,
                    &attestation.agent,
                    attestation.update_id.as_deref(),
                    "adopted",
                )
                .await?;
                sqlx::query("INSERT INTO zuse_rust_harness_bindings(workspace_id,agent,sha256,version,state_format,previous_sha256,adopted_at,reported_at) VALUES($1,$2,$3,$4,$5,$6,$7,$7) ON CONFLICT(workspace_id,agent) DO UPDATE SET previous_sha256=CASE WHEN zuse_rust_harness_bindings.sha256 IS NOT DISTINCT FROM EXCLUDED.sha256 THEN zuse_rust_harness_bindings.previous_sha256 ELSE COALESCE(EXCLUDED.previous_sha256,zuse_rust_harness_bindings.sha256) END,adopted_at=CASE WHEN zuse_rust_harness_bindings.sha256 IS NOT DISTINCT FROM EXCLUDED.sha256 THEN COALESCE(zuse_rust_harness_bindings.adopted_at,EXCLUDED.adopted_at) ELSE EXCLUDED.adopted_at END,sha256=EXCLUDED.sha256,version=EXCLUDED.version,state_format=EXCLUDED.state_format,reported_at=EXCLUDED.reported_at")
                    .bind(id)
                    .bind(&attestation.agent)
                    .bind(&attestation.sha256)
                    .bind(&attestation.version)
                    .bind(&state_format)
                    .bind(&attestation.previous_sha256)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
                if current_attempt.is_some() {
                    sqlx::query("UPDATE zuse_rust_harness_updates SET state='adopted',error_code=NULL,attested_at=$3,updated_at=$3 WHERE workspace_id=$1 AND agent=$2")
                        .bind(id)
                        .bind(&attestation.agent)
                        .bind(now)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            wire::HarnessOutcome::Failed => {
                let code = attestation
                    .error_code
                    .clone()
                    .unwrap_or_else(|| "harness_update_failed".into());
                let attempt = attestation
                    .update_id
                    .as_deref()
                    .or_else(|| current_attempt.map(|a| a.0.as_str()));
                if super::update_attempts::failure(
                    &mut tx,
                    id,
                    &attestation.agent,
                    attempt,
                    &code,
                    now,
                )
                .await?
                .is_some()
                    && prior
                        .as_ref()
                        .is_some_and(|a| Some(a.0.as_str()) == attempt)
                {
                    sqlx::query("UPDATE zuse_rust_harness_updates SET state='failed',error_code=$3,attested_at=$4,updated_at=$4 WHERE workspace_id=$1 AND agent=$2")
                        .bind(id).bind(&attestation.agent).bind(&code).bind(now).execute(&mut *tx).await?;
                }
            }
        }
        Self::resume_waiting_queues_tx(&mut tx, &row, now).await?;
        Self::hint_update_mailbox_tx(&mut tx, id).await?;
        tx.commit().await?;
        let _ = self.mailbox_changes.send(Arc::from(id));
        self.notify_task_drain();
        Ok(json!({"recorded": true}))
    }
}

#[cfg(test)]
mod batched_poll_tests {
    use super::*;
    use crate::harness_bundles::signed_test_file;
    use ed25519_dalek::SigningKey;

    fn bundle(agent: &str, sha: char, version: &str, state: &str) -> Bundle {
        let file = signed_test_file(
            &SigningKey::from_bytes(&[1; 32]),
            agent,
            &sha.to_string().repeat(64),
            version,
        );
        Bundle {
            signed: file.bundle,
            signature: file.signature,
            artifact_key: String::new(),
            compressed_size_bytes: 1,
            state: state.into(),
            created_at: 1,
        }
    }
    fn agent(name: &str, sha: Option<char>, version: &str) -> wire::AgentHarness {
        wire::AgentHarness {
            agent: name.into(),
            adapters: vec![wire::adapter_for(name).unwrap().into()],
            current: Some(wire::HarnessBinding {
                sha256: sha.map(|c| c.to_string().repeat(64)),
                version: version.into(),
                state_format: match sha {
                    Some(_) => format!("{name}-sessions-v1"),
                    None => "image-tested-v1".into(),
                },
            }),
        }
    }

    /// The registry rows of every polled agent come back from one query;
    /// each agent must still get only its own target, judged against its
    /// own current bundle, exactly as when each agent was read alone.
    #[test]
    fn one_registry_read_still_picks_each_agents_own_target() {
        let poll = wire::HarnessPoll {
            architecture: "x86_64".into(),
            agents: vec![
                agent("codex", Some('a'), "0.165.0"),
                agent("claude", None, "2.1.300"),
                agent("grok", None, "1.0.0"),
            ],
        };
        let rows = vec![
            bundle("codex", 'a', "0.165.0", "stable"),
            bundle("codex", 'b', "0.166.0", "stable"),
            bundle("codex", 'c', "0.167.0", "staging"),
            bundle("claude", 'd', "2.1.312", "stable"),
        ];
        let failed = BTreeSet::new();
        let picked: Vec<(String, String)> = pick_targets(&poll, &rows, &["stable"], &failed)
            .into_iter()
            .map(|b| (b.signed.agent, b.signed.version))
            .collect();
        assert_eq!(
            picked,
            vec![
                ("codex".into(), "0.166.0".into()),
                ("claude".into(), "2.1.312".into()),
            ],
            "a staging bundle is not offered on stable, and grok has no bundle"
        );
        // A bundle that failed twice here is skipped for its agent only.
        let failed: BTreeSet<String> = ["b".repeat(64)].into();
        let picked: Vec<String> = pick_targets(&poll, &rows, &["stable"], &failed)
            .into_iter()
            .map(|b| b.signed.agent)
            .collect();
        assert_eq!(picked, vec!["claude".to_owned()]);
    }
}
