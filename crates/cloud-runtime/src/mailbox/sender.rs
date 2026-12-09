use super::*;

pub(super) fn execution_identity(
    envelope: &CommandEnvelope,
    organization: Option<&str>,
) -> Result<String> {
    // A Slack-originated message runs as the personal workspace owner. The
    // API sets this marker itself; it is never accepted from a client.
    if envelope.actor.as_ref() == Some(&serde_json::json!({"kind":"slack"})) {
        ensure!(
            organization.is_none() && envelope.kind == "messages.send",
            "command-author-scope-mismatch"
        );
        return Ok(envelope.fingerprint.clone());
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
/// (display profile); personal workspaces and Slack commands have none.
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
