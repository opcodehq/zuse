//! Monthly budgets of a workspace and its members (`crate::billing::budgets`).
//! Everyone reads the workspace's and their own; owners, admins and billing
//! members see every member's and change them.
use super::*;
use zuse_protocol::budget::{BudgetStatus, BudgetsUpdate, LocalSpend};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/cloud/budgets",
            get(read)
                .post(update)
                .layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/v1/cloud/budgets/local-spend",
            post(local_spend).layer(DefaultBodyLimit::max(4096)),
        )
}

async fn status(state: &AppState, access: &Access) -> Result<Json<BudgetStatus>, ApiError> {
    let can_edit = access
        .workspace_role()
        .is_some_and(zuse_protocol::workspace_account::WorkspaceRole::can_bill);
    let mut status = state
        .store
        .budgets(
            &access.owner_id,
            access.membership.as_ref().map(|member| member.id.as_str()),
            can_edit,
        )
        .await?;
    let ids: Vec<_> = status
        .members
        .iter()
        .filter_map(|row| row.id.clone())
        .collect();
    if can_edit && !ids.is_empty() {
        // Budgets work without names; a directory outage only hides those.
        let names = workspace_members::member_names(state, access, &ids)
            .await
            .unwrap_or_default();
        for (row, name) in status.members.iter_mut().zip(names) {
            row.name = Some(name);
        }
    }
    Ok(Json(status))
}

async fn read(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<BudgetStatus>, ApiError> {
    let access = state.access(&headers, AccessKind::Membership).await?;
    status(&state, &access).await
}

async fn update(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<BudgetsUpdate>, JsonRejection>,
) -> Result<Json<BudgetStatus>, ApiError> {
    let access = state.access(&headers, AccessKind::Billing).await?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_budgets"))?;
    state
        .store
        .set_budgets(&access.owner_id, &access.actor.account_id, &body)
        .await?;
    status(&state, &access).await
}

async fn local_spend(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<LocalSpend>, JsonRejection>,
) -> Result<Json<BudgetStatus>, ApiError> {
    let access = state.access(&headers, AccessKind::Membership).await?;
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_budgets"))?;
    let member = access
        .membership
        .as_ref()
        .ok_or_else(|| ApiError::bad_request("workspace_scope_required"))?;
    state
        .store
        .report_local_spend(&access.owner_id, &member.id, &body)
        .await?;
    status(&state, &access).await
}
