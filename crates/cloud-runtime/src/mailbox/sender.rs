use super::*;

pub(super) fn execution_identity(
    envelope: &CommandEnvelope,
    organization: Option<&str>,
) -> Result<String> {
    // Only the API may attach Slack ingress and the authorized member identity.
    let slack = envelope
        .actor
        .as_ref()
        .is_some_and(|actor| actor["kind"] == "slack");
    if slack {
        ensure!(
            envelope.kind == "messages.send",
            "command-author-scope-mismatch"
        );
        let mut command = envelope.clone();
        command.actor = envelope
            .actor
            .as_ref()
            .and_then(|actor| actor.get("member"))
            .cloned();
        ensure!(
            command
                .actor
                .as_ref()
                .is_none_or(|actor| actor.get("kind").is_none()),
            "command-author-invalid"
        );
        return execution_identity(&command, organization);
    }
    match (organization, &envelope.actor) {
        (None, None) => Ok(envelope.fingerprint.clone()),
        (Some(organization), Some(value)) => {
            let actor: CommandActor = serde_json::from_value(value.clone())
                .map_err(|_| anyhow::anyhow!("command-author-invalid"))?;
            ensure!(
                actor.organization_id == organization
                    && zuse_protocol::workspace_account::WorkspaceRole::parse(&actor.role)
                        .is_some_and(|role| role.can_run())
                    && [&actor.subject, &actor.membership_id, &actor.organization_id]
                        .iter()
                        .all(|s| !s.is_empty()
                            && s.len() <= 512
                            && !s.chars().any(char::is_control)),
                "command-author-invalid"
            );
            Ok(format!(
                "{}:actor-v1:{}",
                envelope.fingerprint,
                B64.encode(serde_json::to_vec(&actor)?)
            ))
        }
        _ => bail!("command-author-scope-mismatch"),
    }
}
/// The workspace member behind a command, for the "Sent by" record on its
/// message. Built only from the server-attached actor (identity) and author
/// (display profile); personal workspaces have none.
pub(super) fn member_source(
    envelope: &CommandEnvelope,
    organization: Option<&str>,
) -> Option<zuse_protocol::slack::MessageSource> {
    let organization = organization?;
    let actor: CommandActor = serde_json::from_value(envelope.actor.clone()?).ok()?;
    if actor.organization_id != organization {
        return None;
    }
    let author = envelope.author.as_ref();
    let text = |key: &str, limit: usize| {
        author
            .and_then(|author| author[key].as_str())
            .map(str::trim)
            .filter(|value| {
                !value.is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
            })
            .map(str::to_owned)
    };
    let email = text("email", 320);
    let name = text("name", 200).unwrap_or_else(|| "Workspace member".into());
    Some(zuse_protocol::slack::MessageSource::Member {
        subject: actor.subject,
        membership_id: actor.membership_id,
        name,
        email,
        image_url: text("imageUrl", 2048).filter(|url| url.starts_with("https://")),
    })
}
