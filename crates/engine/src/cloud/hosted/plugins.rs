//! Account plugins for one browser session: the desktop's requests to the same
//! API, limited to the account and workspace the session has selected. Plugins
//! that run on a computer belong to the desktop app there.
use super::*;
use crate::plugins::{BoundAccount, known_tenants, targets_local};
use zuse_plugins::{PluginClient, PluginError};
use zuse_protocol::plugins::{PluginRequest, PluginResponse, PluginReturnTo};

fn failed(error: PluginError) -> RpcError {
    RpcError::Failed(error.to_string())
}

impl Controller {
    pub(super) async fn plugins(
        &self,
        method: &str,
        params: Value,
        scope: &Scope,
    ) -> Result<RpcReply, RpcError> {
        let Some(account) = scope.0.clone() else {
            return Err(failed(PluginError::SignedOut));
        };
        let named = ["expectedAccountId", "expectedOrganizationId"]
            .iter()
            .any(|key| params.get(key).is_some());
        if named && !names_scope(&params, scope) {
            return Err(RpcError::Failed(
                "Your account changed. Reopen this view.".into(),
            ));
        }
        let mut request: PluginRequest = serde_json::from_value(params)
            .map_err(|_| RpcError::BadParams("Choose a supported plugin action.".into()))?;
        if targets_local(&request) {
            return Err(RpcError::BadParams(
                "Local servers run on a computer. Manage this one in Zuse on that computer.".into(),
            ));
        }
        let personal = format!("personal:{account}");
        let workspace = match &scope.1 {
            Some(id) => format!("organization:{id}"),
            None => personal.clone(),
        };
        let reachable = |tenant: &str| tenant == personal || tenant == workspace;
        match request.tenant_id() {
            Some(tenant) if !reachable(tenant) => {
                return Err(failed(PluginError::InvalidWorkspace));
            }
            None if method == methods::SELECT_PLUGIN_WORKSPACE => {
                return Err(failed(PluginError::InvalidWorkspace));
            }
            _ => {}
        }
        if method == methods::SELECT_PLUGIN_WORKSPACE
            && !matches!(request, PluginRequest::List { .. })
        {
            return Err(failed(PluginError::InvalidWorkspace));
        }
        match &mut request {
            PluginRequest::List { tenant_id } => {
                tenant_id.get_or_insert(workspace.clone());
            }
            PluginRequest::Connect { return_to, .. }
            | PluginRequest::AddServer { return_to, .. } => {
                // A desktop return opens a listener on this shared server.
                if matches!(return_to, Some(PluginReturnTo::Desktop { .. })) {
                    return Err(RpcError::BadParams(
                        "Plugin sign-in returns to this browser.".into(),
                    ));
                }
                *return_to = Some(PluginReturnTo::Web);
            }
            _ => {}
        }
        let client = self
            .plugins
            .get_or_try_init(|| async {
                PluginClient::new(
                    self.api.origin.as_str(),
                    Arc::new(BoundAccount {
                        account: self.account.clone(),
                        subject: account,
                    }),
                )
                .await
            })
            .await
            .map_err(failed)?;
        let cancel = self.account.session_cancellation();
        let mut response = client.request(&request, &cancel).await.map_err(failed)?;
        if let PluginResponse::Snapshot {
            tenants, tenant_id, ..
        } = &mut response
        {
            *tenants = known_tenants(client, &cancel, tenants, tenant_id)
                .await
                .map_err(failed)?;
            tenants.retain(|tenant| reachable(&tenant.id));
        }
        RpcReply::value(&response)
    }
}
