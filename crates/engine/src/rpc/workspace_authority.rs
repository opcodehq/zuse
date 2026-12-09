//! Independent eligibility stream survives role demotion so clients can retire private caches.
use super::*;
use crate::account::AccountError;
use serde_json::json;
fn authority_state(result: Result<String, AccountError>, expected: &str) -> &'static str {
    match result {
        Ok(current) if current == expected => "available",
        Ok(_) | Err(AccountError::Denied | AccountError::Changed | AccountError::SignedOut) => {
            "revoked"
        }
        Err(_) => "unknown",
    }
}
impl EngineRpc {
    pub(super) fn workspace_content_access(&self) -> Result<RpcReply, RpcError> {
        let binding = self
            .account
            .clone()
            .zip(self.workspace_account_profile.clone())
            .zip(self.workspace_membership.clone());
        let managed = self.workspace_account_profile.is_some();
        let stream = futures::stream::unfold(
            (binding, managed, true),
            |(binding, managed, first)| async move {
                if !first {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                let state = match &binding {
                    Some(((account, (user, org)), membership)) => {
                        if account.status().user.as_ref().map(|user| user.id.as_str()) != Some(user)
                        {
                            "revoked"
                        } else {
                            authority_state(
                                account.current_workspace_membership(org).await,
                                membership,
                            )
                        }
                    }
                    None if managed => "revoked",
                    None => "available",
                };
                Some((json!({"state":state}), (binding, managed, false)))
            },
        );
        Ok(RpcReply::Stream(stream.boxed()))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_access_revokes_same_member_role_but_keeps_unknown_distinct() {
        assert_eq!(authority_state(Ok("same".into()), "same"), "available");
        assert_eq!(
            authority_state(Err(AccountError::Denied), "same"),
            "revoked"
        );
        assert_eq!(
            authority_state(Ok("new-incarnation".into()), "same"),
            "revoked"
        );
        assert_eq!(
            authority_state(Err(AccountError::Unavailable), "same"),
            "unknown"
        );
        assert_eq!(
            authority_state(Err(AccountError::InvalidResponse), "same"),
            "unknown"
        );
    }
}
