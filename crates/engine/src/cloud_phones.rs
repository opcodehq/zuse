//! Zuse cloud phones for this engine: the signed-in account's on a desktop, or the
//! runtime credential's on a cloud computer. An execution host with its own
//! `REVYL_API_KEY` uses that for Revyl phones instead (see `zuse_simulator::Simulators`).
use crate::cloud::identity::CloudIdentity;
use std::sync::Arc;
pub use zuse_simulator::phones::{Grant, Grants};

struct AccountGrants {
    identity: CloudIdentity,
    origin: String,
}
#[async_trait::async_trait]
impl Grants for AccountGrants {
    async fn grant(&self) -> anyhow::Result<Grant> {
        anyhow::ensure!(
            self.identity.workos_enabled() && self.identity.user_id().is_some(),
            "Sign in to Zuse cloud to use cloud phones"
        );
        let token = self.identity.access_token().await?;
        let mut base = reqwest::Url::parse(&self.origin)?;
        base.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Invalid Zuse cloud origin"))?
            .pop_if_empty()
            .extend(["v1", "cloud", "phones"]);
        Ok(Grant {
            base,
            token,
            organization: self.identity.state().org_id().map(str::to_owned),
        })
    }
}

impl crate::EngineCore {
    /// Cloud phones for the account now signed in. Ignored on cloud computers, whose
    /// phones always use the runtime credential.
    pub(crate) fn use_account_phones(&self, identity: CloudIdentity) {
        if self
            .runtime_phones
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        let grants = AccountGrants {
            identity,
            origin: crate::api_origins::from_env().cloud,
        };
        self.simulators
            .set_cloud_phones(Some(Arc::new(zuse_simulator::phones::CloudPhones::new(
                Arc::new(grants),
            ))));
    }
    /// Cloud phones billed to the cloud computer's owner, through its runtime credential.
    pub fn use_runtime_phones(&self, grants: Arc<dyn Grants>) {
        self.runtime_phones
            .store(true, std::sync::atomic::Ordering::Release);
        self.simulators
            .set_cloud_phones(Some(Arc::new(zuse_simulator::phones::CloudPhones::new(
                grants,
            ))));
    }
}
