//! Scoped, remembered agent selection for new cloud drafts.
use serde_json::Value;
use std::collections::HashMap;
use zuse_protocol::HarnessId;

/// Preferences for a new draft only. An open chat's account is one of its
/// settings.
#[derive(Default)]
pub(super) struct ConnectionChoices {
    scope: Option<(String, Option<String>)>,
    agents: HashMap<HarnessId, String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zuse_protocol::{
        cloud_computers::AgentId,
        cloud_connections::{AgentConnection, ConnectionMethod, ConnectionState},
    };

    fn row(id: &str, agent: AgentId, scope: &str) -> Value {
        // Use the actual public authority contract, then add the route's scope tag.
        let mut row = serde_json::to_value(AgentConnection {
            owner: None,
            connection_id: id.into(),
            agent,
            method: ConnectionMethod::ApiKey,
            state: ConnectionState::Connected,
            account_label: None,
            expires_at: None,
            version: 1,
            error_code: None,
            credential_update: None,
            credential_update_key: None,
        })
        .unwrap();
        row["connectionScope"] = json!(scope);
        row
    }
    fn context(rows: Vec<Value>, organization: Option<&str>) -> Value {
        json!({"accountId":"actor","organizationId":organization,
            "ownerId":organization.map(|id|format!("organization:{id}")).unwrap_or_else(||"actor".into()),
            "agentConnections":rows})
    }
    #[test]
    fn revoked_or_missing_remembered_identity_never_switches_to_another_account() {
        let mut choices = ConnectionChoices::default();
        let mut ctx = context(
            vec![
                row("a", AgentId::Codex, "personal"),
                row("b", AgentId::Codex, "personal"),
            ],
            None,
        );
        assert_eq!(
            choices
                .resolve(&ctx, "actor", None, HarnessId::Codex)
                .as_deref(),
            Some("a")
        );
        ctx["agentConnections"][0]["state"] = json!("revoked");
        assert!(
            choices
                .resolve(&ctx, "actor", None, HarnessId::Codex)
                .is_none()
        );
        ctx["agentConnections"].as_array_mut().unwrap().remove(0);
        assert!(
            choices
                .resolve(&ctx, "actor", None, HarnessId::Codex)
                .is_none()
        );
    }
    #[test]
    fn several_connections_are_offered_with_distinct_names_and_the_pick_launches() {
        let mut choices = ConnectionChoices::default();
        let mut subscription = row("b-sub", AgentId::Claude, "personal");
        subscription["method"] = json!("setup-token");
        let mut work = row("c-work", AgentId::Claude, "personal");
        work["accountLabel"] = json!("work@example.com");
        let ctx = context(
            vec![
                row("z-key", AgentId::Claude, "organization"),
                row("a-key", AgentId::Claude, "personal"),
                subscription,
                work,
                row("d-key", AgentId::Claude, "personal"),
                row("codex", AgentId::Codex, "personal"),
            ],
            Some("org"),
        );
        let offered = ConnectionChoices::choices(&ctx, "actor", Some("org"), HarnessId::ClaudeCode);
        let pairs: Vec<_> = offered
            .iter()
            .map(|c| (c.id.as_str(), c.label.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("a-key", "API key"),
                ("b-sub", "Account 3"),
                ("c-work", "work@example.com"),
                ("d-key", "API key 2"),
                ("z-key", "Workspace · API key"),
            ]
        );
        assert_eq!(
            choices
                .resolve(&ctx, "actor", Some("org"), HarnessId::ClaudeCode)
                .as_deref(),
            Some("a-key")
        );
        assert!(choices.choose(&ctx, "actor", Some("org"), HarnessId::ClaudeCode, "z-key"));
        assert_eq!(
            choices
                .resolve(&ctx, "actor", Some("org"), HarnessId::ClaudeCode)
                .as_deref(),
            Some("z-key")
        );
        // Another agent's connection, or one not offered, is never chosen.
        assert!(!choices.choose(&ctx, "actor", Some("org"), HarnessId::ClaudeCode, "codex"));
        assert!(!choices.choose(&ctx, "actor", Some("org"), HarnessId::ClaudeCode, "gone"));
        assert_eq!(
            choices
                .resolve(&ctx, "actor", Some("org"), HarnessId::ClaudeCode)
                .as_deref(),
            Some("z-key")
        );
        // A different account never sees or keeps these choices.
        assert!(
            ConnectionChoices::choices(&ctx, "other", Some("org"), HarnessId::ClaudeCode)
                .is_empty()
        );
        assert!(!choices.choose(&ctx, "other", Some("org"), HarnessId::ClaudeCode, "a-key"));
    }
    #[test]
    fn stale_context_and_explicit_foreign_owner_cannot_supply_credentials() {
        let mut choices = ConnectionChoices::default();
        let mut ctx = context(vec![row("a", AgentId::Grok, "personal")], None);
        assert!(
            choices
                .resolve(&ctx, "other", None, HarnessId::Grok)
                .is_none()
        );
        assert!(
            choices
                .resolve(&ctx, "actor", Some("other"), HarnessId::Grok)
                .is_none()
        );
        ctx["agentConnections"][0]["ownerId"] = json!("other");
        assert!(
            choices
                .resolve(&ctx, "actor", None, HarnessId::Grok)
                .is_none()
        );
        ctx["agentConnections"][0]["ownerId"] = json!("actor");
        ctx["agentConnections"][0]["organizationId"] = json!("foreign");
        assert!(
            choices
                .resolve(&ctx, "actor", None, HarnessId::Grok)
                .is_none()
        );
    }
}
/// A connected account the picker offers for one agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::pickers) struct ConnectionChoice {
    pub id: String,
    pub label: String,
}

/// What the picker calls a connection: its account label, else the name
/// Settings lists it under ("API key", "Account 2" for the agent's second),
/// marked when the workspace owns it.
fn label(row: &Value, position: usize, workspace: bool) -> String {
    let base = row["accountLabel"]
        .as_str()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| match row["method"].as_str() {
            Some("api-key") => "API key".into(),
            _ => format!("Account {}", position + 1),
        });
    if workspace {
        format!("Workspace · {base}")
    } else {
        base
    }
}

pub(super) fn agent_name(harness: HarnessId) -> String {
    if harness == HarnessId::ClaudeCode {
        "claude".into()
    } else {
        harness.into()
    }
}

/// The connected rows of `context` that a new draft for `harness` may
/// use, in stable order (personal first, then by id). `None` when the
/// context belongs to another account or organization.
fn eligible<'a>(
    context: &'a Value,
    account: &str,
    organization: Option<&str>,
    harness: HarnessId,
) -> Option<Vec<(u8, &'a str, &'a Value)>> {
    let owner = organization
        .map(|id| format!("organization:{id}"))
        .unwrap_or_else(|| account.to_owned());
    if context["accountId"].as_str() != Some(account)
        || context["organizationId"].as_str() != organization
        || context["ownerId"].as_str() != Some(owner.as_str())
    {
        return None;
    }
    let agent = agent_name(harness);
    let rows = context["agentConnections"].as_array()?;
    let mut eligible: Vec<_> =
        rows.iter()
            .filter_map(|row| {
                if row["agent"] != agent.as_str() || row["state"] != "connected" {
                    return None;
                }
                let (rank, connection_owner, connection_organization) =
                    match row["connectionScope"].as_str() {
                        Some("organization") if organization.is_some() => {
                            (1, owner.as_str(), organization)
                        }
                        Some("personal") => (0, account, None),
                        // Older personal contexts did not label their already-scoped rows.
                        None if organization.is_none() => (0, account, None),
                        _ => return None,
                    };
                if row.get("ownerId").is_some_and(|value| {
                    !value.is_null() && value.as_str() != Some(connection_owner)
                }) || row.get("organizationId").is_some_and(|value| {
                    !value.is_null() && value.as_str() != connection_organization
                }) {
                    return None;
                }
                let id = row["connectionId"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.trim() == *id)?;
                Some((rank, id, row))
            })
            .collect();
    eligible.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    Some(eligible)
}

impl ConnectionChoices {
    /// Forget remembered picks made under another account or organization.
    fn enter_scope(&mut self, account: &str, organization: Option<&str>) {
        let scope = (account.to_owned(), organization.map(str::to_owned));
        if self.scope.as_ref() != Some(&scope) {
            self.scope = Some(scope);
            self.agents.clear();
        }
    }

    /// Every connection a new draft for `harness` may run on, with names
    /// that tell them apart.
    pub(super) fn choices(
        context: &Value,
        account: &str,
        organization: Option<&str>,
        harness: HarnessId,
    ) -> Vec<ConnectionChoice> {
        let rows = eligible(context, account, organization, harness).unwrap_or_default();
        let agent = agent_name(harness);
        let listed: Vec<_> = context["agentConnections"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["agent"] == agent.as_str() && row["state"] != "revoked")
            .collect();
        let labels: Vec<String> = rows
            .iter()
            .map(|(rank, id, row)| {
                let position = listed.iter().position(|row| row["connectionId"] == *id);
                label(row, position.unwrap_or_default(), *rank == 1)
            })
            .collect();
        rows.iter()
            .zip(&labels)
            .enumerate()
            .map(|(index, ((_, id, _), base))| {
                let earlier = labels[..index].iter().filter(|l| *l == base).count();
                let label = if earlier == 0 {
                    base.clone()
                } else {
                    format!("{base} {}", earlier + 1)
                };
                ConnectionChoice {
                    id: (*id).to_owned(),
                    label,
                }
            })
            .collect()
    }

    /// Remember `id` as the connection new drafts for `harness` run on.
    /// Refused unless it is one of the current choices.
    pub(super) fn choose(
        &mut self,
        context: &Value,
        account: &str,
        organization: Option<&str>,
        harness: HarnessId,
        id: &str,
    ) -> bool {
        let known = eligible(context, account, organization, harness)
            .is_some_and(|rows| rows.iter().any(|(_, row_id, _)| *row_id == id));
        if known {
            self.enter_scope(account, organization);
            self.agents.insert(harness, id.to_owned());
        }
        known
    }

    pub(super) fn resolve(
        &mut self,
        context: &Value,
        account: &str,
        organization: Option<&str>,
        harness: HarnessId,
    ) -> Option<String> {
        let eligible = eligible(context, account, organization, harness)?;
        self.enter_scope(account, organization);
        if let Some(remembered) = self.agents.get(&harness) {
            // Revocation/removal must not silently select another identity.
            return eligible
                .iter()
                .find(|(_, id, _)| *id == remembered.as_str())
                .map(|(_, id, _)| (*id).to_owned());
        }
        // The wire format has no configured-default field. Use scoped, stable
        // ordering rather than API response order, and retain it across refreshes.
        let (_, selected, _) = eligible.first()?;
        self.agents.insert(harness, (*selected).to_owned());
        Some((*selected).to_owned())
    }
}
