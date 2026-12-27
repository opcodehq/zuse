use super::*;
use crate::routes::bridge_proof::{Proof, consume, host_proof};

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::routes) enum Action {
    Offer {
        task: uuid::Uuid,
        #[serde(default)]
        dynamic: bool,
        command: String,
        cwd: String,
        user: String,
    },
    Claim {
        task: uuid::Uuid,
    },
    /// Answer `true` once approved work is waiting for `task` (then claim
    /// it), `false` after `waitMs` (at most [`protocol::CONNECTOR_WAIT_MS`]),
    /// or `null` when `task` has to be offered again. The offer stands while
    /// its connector waits. It never claims, so a connector can drop it at any
    /// time.
    Wait {
        task: uuid::Uuid,
        #[serde(rename = "waitMs")]
        wait_ms: u32,
    },
    Check {
        task: uuid::Uuid,
        request: uuid::Uuid,
        #[serde(default)]
        output: Option<String>,
    },
    Finish {
        task: uuid::Uuid,
        request: uuid::Uuid,
        output: String,
        status: String,
    },
}

pub(in crate::routes) async fn host(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(action): Json<Action>,
) -> Result<Json<Value>, ApiError> {
    // The computer's own person, in any scope; their computers serve every
    // chat they send from.
    let owner = person(&state, &headers).await?.actor.account_id;
    let control = runtime(&state)?;
    let pool = control.shared_pool();
    let proof = host_proof(&headers, "/v1/cloud/bridge/host-task")?;
    let quiet = control.bridge_quiet();
    // Without pushed changes, memory would not hear of them.
    let pushed = control.bridge_pushed();
    if let Action::Wait { wait_ms, .. } = &action
        && *wait_ms > protocol::CONNECTOR_WAIT_MS
    {
        return Err(ApiError::bad_request("invalid_claim_wait"));
    }
    let asked = tokio::time::Instant::now();
    // Subscribed before memory is asked, so no change after it is missed.
    let mut heard = control.subscribe();
    if pushed {
        match (quiet.answer(&owner, &proof, &action)?, &action) {
            (Some(_), Action::Wait { task, wait_ms }) => {
                let wait = std::time::Duration::from_millis(u64::from(*wait_ms));
                if !stands(&pool, quiet, &owner, &proof.thumbprint, *task, wait).await? {
                    return Ok(Json(Value::Null));
                }
                if tokio::time::timeout(wait, heard.recv()).await.is_err() {
                    return Ok(Json(json!(false)));
                }
                // Something changed; whether for this computer, the database knows.
            }
            (Some(quiet::Idle::Renew { device }), _) => {
                if renew(&pool, &owner, &device, action.task()).await? {
                    quiet.offered(&owner, &proof.thumbprint, &device, &action);
                    return Ok(Json(Value::Null));
                }
            }
            (Some(_), _) => return Ok(Json(Value::Null)),
            (None, _) => consume_unseen(&pool, quiet, &proof).await?,
        }
    } else {
        consume_unseen(&pool, quiet, &proof).await?;
    }
    let key = proof.thumbprint;
    let count = quiet.count();
    let device: String = sqlx::query_scalar(
        "SELECT enrollment_id FROM api_bridge_computers WHERE owner_id=$1 AND key_thumbprint=$2",
    )
    .bind(&owner)
    .bind(&key)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| ApiError::forbidden("computer_not_enrolled"))?;
    let Action::Wait { task, wait_ms } = action else {
        let finished = match &action {
            Action::Finish { request, .. } => Some(*request),
            _ => None,
        };
        let claim = match action {
            Action::Claim { task } => Some(task),
            _ => None,
        };
        let offered = matches!(action, Action::Offer { .. }).then(|| action.clone());
        let out = host_action(&pool, &owner, &device, action).await?;
        if let Some(offer) = offered {
            quiet.offered(&owner, &key, &device, &offer);
        }
        let claimed = claim.and_then(|task| {
            let request = out["id"]
                .as_str()
                .and_then(|id| uuid::Uuid::parse_str(id).ok());
            if request.is_none() {
                quiet.empty(&owner, &key, &device, task, count);
            }
            request
        });
        if let Some(request) = finished.or(claimed) {
            changed(&control, request).await;
        }
        return Ok(Json(out));
    };
    let wait = std::time::Duration::from_millis(u64::from(wait_ms)).saturating_sub(asked.elapsed());
    if !stands(&pool, quiet, &owner, &key, task, wait).await? {
        return Ok(Json(Value::Null));
    }
    let ready = wait_claimable(&pool, &owner, &device, task, wait, &*control).await?;
    if !ready {
        quiet.empty(&owner, &key, &device, task, count);
    }
    Ok(Json(json!(ready)))
}

/// Whether `task` is offered for at least `wait` more, writing it again when
/// its last write would get too old. `false`: the connector offers it again.
async fn stands(
    pool: &sqlx::PgPool,
    quiet: &quiet::Quiet,
    owner: &str,
    thumbprint: &str,
    task: uuid::Uuid,
    wait: std::time::Duration,
) -> Result<bool, ApiError> {
    let Some((device, age)) = quiet.written(owner, thumbprint, task) else {
        return Ok(false);
    };
    if age + wait < quiet::STANDS {
        return Ok(true);
    }
    let renewed = renew(pool, owner, &device, task).await?;
    if renewed {
        quiet.renewed(owner, thumbprint, task);
    }
    Ok(renewed)
}

/// Keep an offer the database already has. `false` when it does not.
async fn renew(
    pool: &sqlx::PgPool,
    owner: &str,
    device: &str,
    task: uuid::Uuid,
) -> Result<bool, ApiError> {
    let renewed = sqlx::query(
        "UPDATE api_bridge_tasks SET expires_at=now()+make_interval(secs=>$4)
         WHERE task_id=$1 AND owner_id=$2 AND enrollment_id=$3",
    )
    .bind(task.to_string())
    .bind(owner)
    .bind(device)
    .bind(f64::from(quiet::OFFER_SECS))
    .execute(pool)
    .await?;
    Ok(renewed.rows_affected() == 1)
}

/// Use up a proof in the database, unless memory already took it.
async fn consume_unseen(
    pool: &sqlx::PgPool,
    quiet: &quiet::Quiet,
    proof: &Proof,
) -> Result<(), ApiError> {
    quiet.unused(proof)?;
    consume(pool, proof).await
}

/// Whether approved work is waiting for `task`, answered as soon as some
/// is or after `wait`.
pub(in crate::routes) async fn wait_claimable(
    pool: &sqlx::PgPool,
    owner: &str,
    device: &str,
    task: uuid::Uuid,
    wait: std::time::Duration,
    changes: &impl Changes,
) -> Result<bool, ApiError> {
    long_poll(
        wait,
        changes,
        || claimable(pool, owner, device, task),
        |ready| *ready,
    )
    .await
}

/// Approved, unclaimed requests for this enrollment that `task` (the
/// connector's current offer, or the same offer from an earlier session) may
/// take; `$1` owner, `$2` enrollment, `$3` task.
const CLAIMABLE: &str =
    "SELECT b.request_id FROM api_bridge_requests r JOIN api_bridge_runs b USING(request_id)
    JOIN api_bridge_tasks t ON t.task_id=b.task_id
    JOIN api_bridge_tasks cur ON cur.task_id=$3
    WHERE r.owner_id=$1 AND r.enrollment_id=$2 AND NOT b.claimed AND b.result IS NULL
      AND cur.owner_id=$1 AND cur.enrollment_id=$2 AND cur.expires_at>now()
      -- The same offer from an earlier connector session (a reconnect or
      -- restart gets a new task ID) still reaches its approved requests.
      AND (b.task_id=$3 OR (t.owner_id,t.enrollment_id,t.dynamic,t.command,t.cwd,t.os_user)
          =(cur.owner_id,cur.enrollment_id,cur.dynamic,cur.command,cur.cwd,cur.os_user))";

/// Whether a claim by `task` would take something now.
async fn claimable(
    pool: &sqlx::PgPool,
    owner: &str,
    device: &str,
    task: uuid::Uuid,
) -> Result<bool, ApiError> {
    Ok(
        sqlx::query_scalar(&format!("SELECT EXISTS({CLAIMABLE} AND {GRANTED})"))
            .bind(owner)
            .bind(device)
            .bind(task.to_string())
            .fetch_one(pool)
            .await?,
    )
}

/// One host action for an authenticated enrollment.
pub(in crate::routes) async fn host_action(
    pool: &sqlx::PgPool,
    owner: &str,
    device: &str,
    action: Action,
) -> Result<Value, ApiError> {
    Ok(match action {
        Action::Offer {
            task,
            dynamic,
            command,
            cwd,
            user,
        } => {
            if [(&command, 16384), (&cwd, 4096), (&user, 256)]
                .iter()
                .any(|(s, n)| s.is_empty() || s.len() > *n)
            {
                return Err(ApiError::bad_request("invalid_task"));
            }
            let changed = sqlx::query(
                "INSERT INTO api_bridge_tasks(task_id,owner_id,enrollment_id,command,cwd,os_user,dynamic,expires_at)
                 VALUES($1,$2,$3,$4,$5,$6,$7,now()+make_interval(secs=>$8))
                 ON CONFLICT(task_id) DO UPDATE SET expires_at=excluded.expires_at
                 WHERE (api_bridge_tasks.owner_id,api_bridge_tasks.enrollment_id,api_bridge_tasks.dynamic,
                        api_bridge_tasks.command,api_bridge_tasks.cwd,api_bridge_tasks.os_user)
                     =(excluded.owner_id,excluded.enrollment_id,excluded.dynamic,excluded.command,excluded.cwd,excluded.os_user)",
            )
            .bind(task.to_string())
            .bind(owner)
            .bind(device)
            .bind(command)
            .bind(cwd)
            .bind(user)
            .bind(dynamic)
            .bind(f64::from(quiet::OFFER_SECS))
            .execute(pool)
            .await?;
            if changed.rows_affected() != 1 {
                return Err(ApiError::conflict("task_id_in_use"));
            }
            sqlx::query(
                "DELETE FROM api_bridge_tasks t WHERE t.owner_id=$1 AND t.enrollment_id=$2
                   AND t.expires_at < now()-interval '1 day'
                   AND NOT EXISTS (SELECT FROM api_bridge_runs b WHERE b.task_id=t.task_id AND b.result IS NULL)",
            )
            .bind(owner)
            .bind(device)
            .execute(pool)
            .await?;
            Value::Null
        }
        // Answered by `host` (it waits); read once here.
        Action::Wait { task, .. } => json!(claimable(pool, owner, device, task).await?),
        Action::Claim { task } => {
            let claimed: Option<Value> = sqlx::query_scalar(&format!(
                "WITH next AS ({CLAIMABLE} AND {GRANTED}
                    ORDER BY b.created_at,r.request_id LIMIT 1 FOR UPDATE OF b SKIP LOCKED)
                 UPDATE api_bridge_runs b SET claimed=true,claimed_at=now(),heartbeat_at=now(),task_id=$3
                 FROM next, api_bridge_requests r
                 WHERE b.request_id=next.request_id AND r.request_id=b.request_id AND NOT b.claimed
                 RETURNING jsonb_build_object('id',r.request_id,'command',r.command,'cwd',r.cwd,'timeoutMs',r.timeout_ms)"
            ))
            .bind(owner)
            .bind(device)
            .bind(task.to_string())
            .fetch_optional(pool)
            .await?;
            claimed.unwrap_or(Value::Null)
        }
        Action::Check {
            task,
            request,
            output,
        } => {
            if output.as_ref().is_some_and(|o| o.len() > MAX_OUTPUT_BYTES) {
                return Err(ApiError::bad_request("output_too_large"));
            }
            // A run past its own deadline (plus the unknown window) is no
            // longer authorized; the host stops it.
            let allowed: bool = sqlx::query_scalar(&format!(
                "WITH live AS (
                    UPDATE api_bridge_runs b SET heartbeat_at=now(), progress=coalesce($5,b.progress)
                    FROM api_bridge_requests r
                    WHERE b.request_id=$1::text::uuid AND r.request_id=b.request_id AND b.task_id=$2
                      AND r.owner_id=$3 AND r.enrollment_id=$4 AND b.claimed AND b.result IS NULL
                      AND b.claimed_at + make_interval(secs => r.timeout_ms / 1000.0 + {UNKNOWN_AFTER_SECS}) > now()
                      AND {GRANTED}
                    RETURNING b.task_id)
                 SELECT EXISTS(SELECT FROM live)"
            ))
            .bind(request.to_string())
            .bind(task.to_string())
            .bind(owner)
            .bind(device)
            .bind(output)
            .fetch_one(pool)
            .await?;
            if allowed {
                sqlx::query(
                    "UPDATE api_bridge_tasks SET expires_at=greatest(expires_at,now()+interval '20 seconds')
                     WHERE task_id=$1 AND owner_id=$2 AND enrollment_id=$3",
                )
                .bind(task.to_string())
                .bind(owner)
                .bind(device)
                .execute(pool)
                .await?;
            }
            json!(allowed)
        }
        Action::Finish {
            task,
            request,
            output,
            status,
        } => {
            if output.len() > MAX_OUTPUT_BYTES || status.is_empty() || status.len() > 128 {
                return Err(ApiError::bad_request("invalid_result"));
            }
            let result = json!({"output":output,"status":status});
            let changed = sqlx::query(
                "UPDATE api_bridge_runs b SET result=$1, heartbeat_at=now() FROM api_bridge_requests r
                 WHERE r.request_id=b.request_id AND r.owner_id=$2 AND r.enrollment_id=$3 AND b.task_id=$4
                   AND b.request_id=$5::text::uuid AND b.claimed AND (b.result IS NULL OR b.result=$1)",
            )
            .bind(&result)
            .bind(owner)
            .bind(device)
            .bind(task.to_string())
            .bind(request.to_string())
            .execute(pool)
            .await?;
            if changed.rows_affected() != 1 {
                // The owner stopped it first; the stop stays the outcome.
                let cancelled: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT FROM api_bridge_runs b JOIN api_bridge_requests r USING(request_id)
                     WHERE b.request_id=$1::text::uuid AND r.owner_id=$2 AND r.enrollment_id=$3
                       AND b.task_id=$4 AND b.result->>'status'='Cancelled')",
                )
                .bind(request.to_string())
                .bind(owner)
                .bind(device)
                .bind(task.to_string())
                .fetch_one(pool)
                .await?;
                if !cancelled {
                    return Err(ApiError::conflict("result_unavailable"));
                }
            }
            Value::Null
        }
    })
}
