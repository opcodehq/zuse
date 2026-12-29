//! Which models the signed-in person's team lets them use.
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::TextError;
use crate::account::Account;
use crate::workspace_models::WorkspaceModels;

/// How long a policy is used before it is read again. When the read fails,
/// the last one stands.
const FRESH: Duration = Duration::from_secs(5 * 60);

/// The team's model policy as the server keeps it. `None` outside a team.
#[derive(Clone, Default)]
pub(super) struct Rules(pub(super) Option<serde_json::Value>);

impl Rules {
    pub fn allow(&self, model: &str) -> bool {
        self.0
            .as_ref()
            .is_none_or(|policy| WorkspaceModels::policy_allows(policy, model, false))
    }
    /// Whether some models are off limits.
    pub fn restrict(&self) -> bool {
        self.0
            .as_ref()
            .and_then(|policy| policy["allowedModels"].as_array())
            .is_some_and(|models| !models.is_empty())
    }
}

#[async_trait::async_trait]
pub(super) trait ModelRules: Send + Sync {
    async fn current(&self) -> Result<Rules, TextError>;
}

pub(super) struct AccountRules {
    account: Account,
    /// The team it belongs to, when it was read, and the policy.
    last: Mutex<Option<(String, Instant, Rules)>>,
}

impl AccountRules {
    pub fn new(account: Account) -> Self {
        Self {
            account,
            last: Mutex::new(None),
        }
    }
}

#[async_trait::async_trait]
impl ModelRules for AccountRules {
    async fn current(&self) -> Result<Rules, TextError> {
        let Some(team) = self.account.selected_workspace() else {
            return Ok(Rules::default());
        };
        let last = self
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|(owner, ..)| *owner == team);
        if let Some((_, read, rules)) = &last
            && read.elapsed() < FRESH
        {
            return Ok(rules.clone());
        }
        let policy = match WorkspaceModels::new(self.account.clone()) {
            Some(source) => source.policy().await.ok(),
            None => None,
        };
        match policy {
            Some(policy) => {
                let rules = Rules(Some(policy));
                *self.last.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some((team, Instant::now(), rules.clone()));
                Ok(rules)
            }
            None => last.map(|(.., rules)| rules).ok_or(TextError::RulesUnknown),
        }
    }
}
