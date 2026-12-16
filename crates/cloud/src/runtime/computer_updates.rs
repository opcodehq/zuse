//! One update check from a computer (`POST …/runtime/updates`): its
//! launcher report, CLI bundle offers and runtime offer in one answer.
//!
//! ```text
//! runtime ── POST …/runtime/updates ──▶ authorize once ─▶ one connection:
//!            UpdatePoll                   harness offers (unlocked read)
//!                                         launcher report + runtime offer
//!                                         (row lock, bounded wait)
//!         ◀── ComputerUpdates, or 503 computer_updates_busy past the budget
//! ```
//! The check used to authorize three times (each a workspace read plus,
//! for a team computer, the membership checks), take a pool connection per
//! statement, cost four round trips per agent, and queue without bound
//! behind any transaction holding the computer's row. A computer gave up
//! after 2 s and the server's half-done work was dropped with it, so a busy
//! computer never got an answer at all. Now the server bounds its own time
//! ([`wire::CHECK_SERVER_BUDGET_MS`]) and the computer waits for that plus
//! the network ([`wire::CHECK_CLIENT_TIMEOUT_MS`]).
use super::*;
use std::time::{Duration, Instant};
use zuse_protocol::cloud_runtime_updates as wire;

/// Where one check spent its time, logged once per check (a computer checks
/// every 10 minutes, or on a wake).
#[derive(Default)]
struct Timings {
    authorize: u128,
    connection: u128,
    harness: u128,
    runtime: u128,
}

impl RuntimeControl {
    /// `POST /v1/cloud/workspaces/{id}/runtime/updates`.
    #[tracing::instrument(name="cloud_runtime_request", skip_all, fields(workspace=%id, operation="computer_updates"))]
    pub async fn computer_updates(
        &self,
        id: &str,
        credential: &str,
        poll: wire::UpdatePoll,
        now: i64,
    ) -> Result<wire::ComputerUpdates, ApiError> {
        let started = Instant::now();
        let mut timings = Timings::default();
        let budget = Duration::from_millis(wire::CHECK_SERVER_BUDGET_MS);
        let result = tokio::time::timeout(
            budget,
            self.computer_updates_within(id, credential, &poll, now, &mut timings),
        )
        .await
        .unwrap_or_else(|_| Err(ApiError::unavailable(runtime_updates::CHECK_BUSY)));
        let outcome = match &result {
            Ok(_) => "answered",
            Err(error) => error.code,
        };
        tracing::info!(
            workspace = %id,
            outcome,
            total_ms = started.elapsed().as_millis() as u64,
            authorize_ms = timings.authorize as u64,
            connection_ms = timings.connection as u64,
            harness_ms = timings.harness as u64,
            runtime_ms = timings.runtime as u64,
            "Computer update check"
        );
        result
    }

    async fn computer_updates_within(
        &self,
        id: &str,
        credential: &str,
        poll: &wire::UpdatePoll,
        now: i64,
        timings: &mut Timings,
    ) -> Result<wire::ComputerUpdates, ApiError> {
        let step = Instant::now();
        self.runtime_scope_access(id, credential, now).await?;
        timings.authorize = step.elapsed().as_millis();
        let step = Instant::now();
        let mut conn = self.pool.acquire().await?;
        timings.connection = step.elapsed().as_millis();
        let step = Instant::now();
        let harness = match &poll.harness {
            Some(harness) => {
                let row = self
                    .harness_checked_row(&mut conn, id, credential, harness, now)
                    .await?;
                self.harness_offer_on(&mut conn, &row, harness, now).await?
            }
            None => Default::default(),
        };
        timings.harness = step.elapsed().as_millis();
        let step = Instant::now();
        let runtime = self
            .runtime_offer_on(&mut conn, id, credential, poll.launcher_verified, now)
            .await?;
        timings.runtime = step.elapsed().as_millis();
        Ok(wire::ComputerUpdates { runtime, harness })
    }
}
