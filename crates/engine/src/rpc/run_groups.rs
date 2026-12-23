//! Starting a run group and choosing from it. Archiving goes through the same
//! path as a thread the user archives, so a candidate can be restored.
use super::*;
use crate::run_groups::RunGroups;
use zuse_protocol::run_groups::{
    ReopenRunGroup, ResolveRunGroup, RunGroup, RunGroupArchiveFailure, RunGroupResolved,
    StartRunGroup,
};

fn failed(error: crate::EngineError) -> RpcError {
    RpcError::Failed(error.to_string())
}

impl EngineRpc {
    pub(super) fn run_groups(&self) -> Result<&RunGroups, RpcError> {
        self.run_groups
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Run groups are unavailable here.".into()))
    }

    pub(super) async fn start_run_group(
        &self,
        mut request: StartRunGroup,
    ) -> Result<RunGroup, RpcError> {
        let groups = self.run_groups()?.clone();
        for pick in &mut request.picks {
            crate::agent_accounts::claude_chat_config(
                &mut pick.config.harness,
                &mut pick.config.model_options,
                None,
                Some(self.agent_accounts.claude_default()),
            );
        }
        // Once admitted, a closed window does not stop half of the chats.
        tokio::spawn(async move { groups.launch(request).await })
            .await
            .map_err(|error| RpcError::Failed(format!("Start interrupted: {error}")))?
            .map_err(failed)
    }

    pub(super) async fn resolve_run_group(
        &self,
        request: ResolveRunGroup,
    ) -> Result<RunGroupResolved, RpcError> {
        let this = self.clone();
        tokio::spawn(async move { this.resolve_run_group_inner(request).await })
            .await
            .map_err(|error| RpcError::Failed(format!("Choosing interrupted: {error}")))?
    }

    async fn resolve_run_group_inner(
        &self,
        request: ResolveRunGroup,
    ) -> Result<RunGroupResolved, RpcError> {
        let groups = self.run_groups()?;
        let _choosing = groups.choosing().await;
        let (group, losers) = groups
            .choose(&request.group_id, request.winner.as_deref())
            .map_err(failed)?;
        let mut not_archived = Vec::new();
        for chat_id in losers {
            if let Err(error) = self.archive_chat(&chat_id, true).await {
                not_archived.push(RunGroupArchiveFailure {
                    chat_id,
                    error: error.to_string(),
                });
            }
        }
        groups.chosen(&group.id).map_err(failed)?;
        Ok(RunGroupResolved {
            group,
            not_archived,
        })
    }

    /// Undo a choice: restore what it archived and open the group again.
    pub(super) async fn reopen_run_group(
        &self,
        request: ReopenRunGroup,
    ) -> Result<RunGroup, RpcError> {
        let this = self.clone();
        tokio::spawn(async move {
            let groups = this.run_groups()?;
            // A choice still archiving finishes first.
            let _choosing = groups.choosing().await;
            let archived = groups
                .archived_by_choice(&request.group_id)
                .map_err(failed)?;
            for chat_id in archived {
                this.archive_chat(&chat_id, false).await?;
            }
            groups.reopen(&request.group_id).map_err(failed)
        })
        .await
        .map_err(|error| RpcError::Failed(format!("Undo interrupted: {error}")))?
    }

    /// Archiving the thread that stands for an open group keeps none of it.
    /// Any conversation of that thread archives the whole thread.
    pub(super) async fn close_run_group_of(&self, chat_id: &str) -> Result<(), RpcError> {
        let Some(groups) = &self.run_groups else {
            return Ok(());
        };
        let chat = self.workspace.chat(chat_id).map_err(failed)?;
        let Some(group) = groups.led_by(chat.as_ref().map_or(chat_id, |chat| chat.thread_id()))
        else {
            return Ok(());
        };
        self.resolve_run_group(ResolveRunGroup {
            group_id: group.id,
            winner: None,
        })
        .await
        .map(drop)
    }

    pub(super) fn forget_run_groups_of_space(&self, space_id: &str) {
        if let Some(groups) = &self.run_groups
            && let Err(error) = groups.forget_space(space_id)
        {
            tracing::warn!(%error, "run groups of a removed project not removed");
        }
    }

    pub(super) fn forget_run_candidate(&self, chat_id: &str) -> Result<(), RpcError> {
        match &self.run_groups {
            Some(groups) => groups.forget(chat_id).map_err(failed),
            None => Ok(()),
        }
    }

    /// Archive what a restart left open after a choice.
    pub(crate) fn finish_run_group_choices(&self) {
        let Some(groups) = &self.run_groups else {
            return;
        };
        for group_id in groups.unfinished_choices() {
            let winner = groups.group(&group_id).and_then(|group| group.winner);
            let this = self.clone();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    let request = ResolveRunGroup { group_id, winner };
                    if let Err(error) = this.resolve_run_group_inner(request).await {
                        tracing::warn!(%error, "run group choice not finished");
                    }
                });
            }
        }
    }
}
