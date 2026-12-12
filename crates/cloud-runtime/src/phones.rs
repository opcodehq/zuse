//! Cloud phones on a cloud computer bill its owner through the renewable runtime
//! credential, never a WorkOS session.
use crate::Authority;
use tokio::sync::watch;
use zuse_engine::cloud_phones::{Grant, Grants};
use zuse_protocol::cloud::CloudRuntimeBootstrap;

pub struct RuntimePhoneGrants {
    authority: Authority,
    credentials: watch::Receiver<CloudRuntimeBootstrap>,
    workspace: String,
    owner: String,
    generation: i64,
}
impl RuntimePhoneGrants {
    pub fn new(authority: Authority, credentials: watch::Receiver<CloudRuntimeBootstrap>) -> Self {
        let current = credentials.borrow().clone();
        Self {
            authority,
            credentials,
            workspace: current.workspace_id,
            owner: current.zuse_account_id,
            generation: current.runtime_generation,
        }
    }
}
#[async_trait::async_trait]
impl Grants for RuntimePhoneGrants {
    async fn grant(&self) -> anyhow::Result<Grant> {
        anyhow::ensure!(
            self.credentials.has_changed().is_ok(),
            "Runtime supervisor closed"
        );
        let bootstrap = self.credentials.borrow().clone();
        anyhow::ensure!(
            bootstrap.workspace_id == self.workspace
                && bootstrap.zuse_account_id == self.owner
                && bootstrap.runtime_generation == self.generation
                && bootstrap.runtime_credential_expires_at > crate::now_ms(),
            "Runtime identity changed or expired"
        );
        let mut base = reqwest::Url::parse(&self.authority.origin())?;
        base.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("runtime_api_origin_invalid"))?
            .pop_if_empty()
            .extend([
                "v1",
                "cloud",
                "workspaces",
                &bootstrap.workspace_id,
                "runtime",
                "phones",
            ]);
        Ok(Grant {
            base,
            token: bootstrap.runtime_credential,
            organization: None,
        })
    }
}
