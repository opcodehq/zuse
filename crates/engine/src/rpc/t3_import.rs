//! Import from T3 Code runs on the computer that has its data, detached from
//! the request that started it. Clients follow it through the status.
use super::*;
use crate::{desktop_import::Destination, t3_import as job};
use zuse_protocol::t3_import as wire;

impl EngineRpc {
    pub(super) async fn t3_import(&self, method: &str) -> Result<RpcReply, RpcError> {
        // A managed cloud computer never reads its own home for chats.
        let Some(profile) = self
            .desktop_import_profile
            .clone()
            .filter(|_| self.doc_host.native_provider_import_allowed())
        else {
            return RpcReply::value(&wire::Status::default());
        };
        let destination = Destination {
            workspace: self.workspace.clone(),
            doc_host: self.doc_host.clone(),
            device_id: self.doc_host.device_id().to_owned(),
            device_root: self.repos.data_dir().to_owned(),
            profile_root: profile,
        };
        if method == wire::START
            && let Some(source) = job::source()
            && job::begin(&destination.profile_root)
        {
            let (destination, repos) = (destination.clone(), self.repos.clone());
            tokio::spawn(async move {
                let profile = destination.profile_root.clone();
                let result =
                    tokio::task::spawn_blocking(move || job::import(&destination, &source))
                        .await
                        .unwrap_or_else(|e| Err(e.into()));
                let run = match result {
                    Ok((report, repositories)) => {
                        for path in repositories {
                            if let Err(error) = repos.add(&path).await {
                                tracing::warn!(%error, "imported project was not registered");
                            }
                        }
                        wire::Run::Done { report }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "T3 Code import failed");
                        wire::Run::Failed {
                            message: format!("{error:#}"),
                        }
                    }
                };
                job::set_run(&profile, run);
            });
        }
        let status = tokio::task::spawn_blocking(move || job::status(&destination))
            .await
            .map_err(|e| RpcError::Failed(e.to_string()))?
            .map_err(|e| RpcError::Failed(format!("{e:#}")))?;
        RpcReply::value(&status)
    }
}
