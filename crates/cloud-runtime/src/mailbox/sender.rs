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
        // A Slack request arrives as a message, or (on computers that take
        // server-admitted commands) as a run or a steer of the running turn.
        ensure!(
            matches!(
                envelope.kind.as_str(),
                "messages.send" | "zuse.session.run" | "zuse.session.steer"
            ),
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

/// The label a session command's message shows: the Slack label it carries
/// when the server attached the Slack ingress marker, otherwise the member
/// who sent it. A label in the payload alone is never trusted.
pub(super) fn session_source(
    envelope: &CommandEnvelope,
    command: &CloudSessionCommand,
    organization: Option<&str>,
) -> Option<zuse_protocol::slack::MessageSource> {
    let slack = envelope
        .actor
        .as_ref()
        .is_some_and(|actor| actor["kind"] == "slack");
    match &command.source {
        Some(source @ zuse_protocol::slack::MessageSource::Slack { .. }) if slack => {
            Some(source.clone())
        }
        _ => member_source(envelope, organization),
    }
}
