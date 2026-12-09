//! One locked metadata snapshot replaces repeated scans before each lease poll.
use super::*;

struct Pending {
    command_id: String,
    state: String,
    ever_leased: bool,
    destruction_fence: Option<i64>,
    runtime_generation: Option<i64>,
    storage_incarnation_id: Option<String>,
    lease_deadline: Option<i64>,
}

pub(super) async fn run(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    destruction: i64,
    generation: i64,
    storage: &str,
    now: i64,
) -> Result<bool, ApiError> {
    // The caller holds the exclusive workspace row, as every command mutator
    // does. Classify in the original order, updating this snapshot after each
    // write so a terminal command cannot be reconsidered by a later stage.
    let records = sqlx::query(&format!("SELECT command_id,state,ever_leased,(envelope->>'destructionFence')::bigint AS destruction_fence,runtime_generation,storage_incarnation_id,lease_deadline FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND state NOT IN {TERMINAL} AND ((envelope->>'destructionFence')::bigint<$2 OR (ever_leased AND storage_incarnation_id<>$3) OR state IN ('leased','lease-expired-awaiting-fence'))"))
        .bind(id).bind(destruction).bind(storage).fetch_all(&mut **tx).await?;
    let mut rows: Vec<Pending> = records
        .into_iter()
        .map(|row| Pending {
            command_id: row.get("command_id"),
            state: row.get("state"),
            ever_leased: row.get("ever_leased"),
            destruction_fence: row.get("destruction_fence"),
            runtime_generation: row.get("runtime_generation"),
            storage_incarnation_id: row.get("storage_incarnation_id"),
            lease_deadline: row.get("lease_deadline"),
        })
        .collect();
    for row in &mut rows {
        if row
            .destruction_fence
            .is_some_and(|fence| fence < destruction)
        {
            let (state, assignment) = if row.ever_leased {
                (
                    "outcome-unknown",
                    "state='outcome-unknown',category='workspace-destruction-fence-advanced-after-lease',lease_token=NULL,lease_deadline=NULL",
                )
            } else {
                (
                    "cancelled",
                    "state='cancelled',category='workspace-destruction-fence-advanced',lease_token=NULL,lease_deadline=NULL",
                )
            };
            change(tx, id, &row.command_id, assignment, now).await?;
            row.state = state.into();
        }
    }
    for row in &mut rows {
        if row.ever_leased
            && !terminal(&row.state)
            && row
                .storage_incarnation_id
                .as_deref()
                .is_some_and(|disk| disk != storage)
        {
            change(tx,id,&row.command_id,"state='outcome-unknown',category='runtime-storage-replaced',lease_token=NULL,lease_deadline=NULL",now).await?;
            row.state = "outcome-unknown".into();
        }
    }
    for row in &mut rows {
        if row.state == "leased" && row.lease_deadline.is_some_and(|until| until <= now) {
            change(
                tx,
                id,
                &row.command_id,
                "state='lease-expired-awaiting-fence',category='runtime-lease-expired'",
                now,
            )
            .await?;
            row.state = "lease-expired-awaiting-fence".into();
        }
    }
    for row in &mut rows {
        if row.state == "lease-expired-awaiting-fence"
            && row
                .runtime_generation
                .is_some_and(|prior| prior < generation)
            && row.storage_incarnation_id.as_deref() == Some(storage)
        {
            change(tx,id,&row.command_id,"state='waiting-for-runtime',category='runtime-generation-fenced',lease_token=NULL,lease_deadline=NULL",now).await?;
            row.state = "waiting-for-runtime".into();
        }
    }
    Ok(rows
        .iter()
        .any(|row| row.state == "lease-expired-awaiting-fence"))
}

fn terminal(state: &str) -> bool {
    matches!(
        state,
        "applied" | "rejected" | "expired" | "cancelled" | "outcome-unknown"
    )
}
