//! Servers from before message records. The only code that knows them; it
//! goes when they do.
use super::*;
use SessionCommandPayload as Payload;
use zuse_protocol::{RunRequest, SandboxLevel};

/// What such a server takes for `message`. A turn asks for its run directly:
/// its queue never started one on an idle computer at once. A steer is its own
/// command, which can't carry files: with them it waits for the turn.
fn request(message: &Submission) -> Request {
    if message.intent == Intent::JoinTurn {
        if !message.files.is_empty() {
            return waiting(message);
        }
        return Request {
            command_id: message.id.clone(),
            session_id: message.conversation.chat_id.clone(),
            // Its turn runs, so its computer is awake; a steer that asks for
            // a wake is refused.
            wake: wire::WakePolicy::PreserveSleep,
            action: wire::Action::Submit {
                message_id: message.id.clone(),
                payload: Payload::Steer {
                    prompt: message.text.clone(),
                    message_id: Some(message.id.clone()),
                },
                attachments: vec![],
                based_on: None,
            },
        };
    }
    let mut request = message_request(message);
    let selection = message.settings.as_ref().and_then(Settings::selection);
    if let (Intent::Run, Some(selection)) = (message.intent, selection) {
        let (mut attachments, mut computer) = (vec![], vec![]);
        for file in &message.files {
            match file {
                FileRef::Held(asset) => attachments.push(asset.clone()),
                FileRef::Path(path) => computer.push(path.clone()),
            }
        }
        request.action = wire::Action::Submit {
            message_id: message.id.clone(),
            attachments,
            based_on: None,
            payload: Payload::Run {
                message_id: message.id.clone(),
                request: RunRequest {
                    prompt: message.text.clone(),
                    harness: Some(selection.harness),
                    model: Some(selection.model),
                    reasoning: selection.reasoning,
                    model_options: selection.model_options,
                    cwd: ".".into(),
                    sandbox: selection.sandbox,
                    plan: selection.plan == Some(true),
                    auto_approve: selection.sandbox == SandboxLevel::DangerFullAccess,
                    resume: None,
                    attachments: computer,
                    worktree: None,
                    mcp: None,
                },
            },
        };
    }
    request
}
fn waiting(message: &Submission) -> Request {
    message_request(&Submission {
        intent: Intent::Queue,
        ..message.clone()
    })
}
/// A steer the turn did not take waits for it instead.
fn queued(message: &Submission) -> Request {
    let mut request = waiting(message);
    // The refused steer used the message's own id for its command.
    request.command_id = format!("{}:queued", message.id);
    request
}

pub(super) async fn submit(
    route: &Relayed,
    api: &Arc<CloudApi>,
    place: &CloudPlace,
    message: &Submission,
) -> Result<Value, Failure> {
    let request = request(message);
    let steers = matches!(
        &request.action,
        wire::Action::Submit {
            payload: Payload::Steer { .. },
            ..
        }
    );
    match route.post(api, place, &request).await {
        Err(Failure::ReviewFirst) => {
            review(route, api, place, &message.conversation.chat_id).await?;
            route.post(api, place, &request).await
        }
        Err(Failure::Route(RouteError::Refused(reason))) if steers => {
            tracing::info!(message = %message.id, %reason, "the running turn didn't take a message; it waits for the turn");
            let mut reply = route.post(api, place, &queued(message)).await?;
            reply["queuedItemId"] = json!(message.id);
            Ok(reply)
        }
        other => other,
    }
}

/// The newest command that carried message `id`.
pub(super) fn row<'a>(history: &'a Value, id: &str) -> Option<&'a Value> {
    history["commandAdmissions"]
        .as_array()
        .into_iter()
        .flatten()
        .rfind(|row| row["messageId"] == id)
}
/// Such a server can't run a message again, so it gets a copy. The copy's id
/// follows from the message's: every window that asks, and every attempt
/// whose answer was lost, asks for the same copy.
pub(super) fn again(act: &Act, history: &Value) -> Result<Again, RouteError> {
    let row = row(history, &act.message_id).ok_or_else(|| {
        RouteError::Refused("This message is no longer available to send again.".into())
    })?;
    copy(act, row).map(|message| Again::New(Box::new(message)))
}
fn copy_id(id: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(format!("{id}\0again").as_bytes()))
}
fn copy(act: &Act, row: &Value) -> Result<Submission, RouteError> {
    let files: Vec<zuse_protocol::cloud_assets::Asset> = match &row["attachments"] {
        Value::Null => Vec::new(),
        files => serde_json::from_value(files.clone()).map_err(|_| {
            RouteError::Refused("This message's files can't be read. Attach them again.".into())
        })?,
    };
    let selection: Option<wire::RunSelection> =
        serde_json::from_value(row["runSelection"].clone()).unwrap_or_default();
    Ok(Submission {
        id: copy_id(&act.message_id),
        conversation: act.conversation.clone(),
        text: row["text"].as_str().unwrap_or_default().to_owned(),
        files: files.into_iter().map(FileRef::Held).collect(),
        settings: selection.map(|selection| Settings {
            harness: Some(selection.harness),
            model: Some(selection.model),
            reasoning: selection.reasoning,
            model_options: selection.model_options,
            sandbox: selection.sandbox,
            plan: selection.plan.unwrap_or(false),
            payer: selection.payer,
        }),
        intent: Intent::Run,
        place: Default::default(),
    })
}

/// The commands whose lost outcome keeps such a server from taking more.
fn lost(history: &Value) -> Vec<String> {
    history["commandAdmissions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["executionState"] == "outcome-unknown" && row["unknownReviewed"] != true)
        .filter_map(|row| row["commandId"].as_str().map(str::to_owned))
        .collect()
}
/// A chat is never blocked by a message that got lost: say it was seen. It
/// is never run again by this, and stays in the chat.
async fn review(
    route: &Relayed,
    api: &Arc<CloudApi>,
    place: &CloudPlace,
    session: &str,
) -> Result<(), Failure> {
    let history = api
        .message_history(&route.auth, place, session)
        .await
        .map_err(Failure::of)?;
    for command in lost(&history) {
        let reviewed = Request {
            command_id: format!("{command}:reviewed"),
            session_id: session.to_owned(),
            wake: wire::WakePolicy::PreserveSleep,
            action: wire::Action::ReviewUnknown {
                interrupted_command_id: command,
            },
        };
        match route.post(api, place, &reviewed).await {
            // Somebody else reviewed it first.
            Ok(_) | Err(Failure::ReviewFirst) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::{HarnessId, submit::Conversation};

    fn message(intent: Intent) -> Submission {
        Submission {
            id: "m1".into(),
            conversation: Conversation {
                chat_id: "c1".into(),
                cloud: None,
            },
            text: "hi".into(),
            files: vec![FileRef::Path("/data/uploads/1-a.png".into())],
            settings: Some(Settings {
                harness: Some(HarnessId::Codex),
                model: Some("m".into()),
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::DangerFullAccess,
                plan: false,
                payer: None,
            }),
            intent,
            place: Default::default(),
        }
    }
    #[test]
    fn a_turn_asks_for_its_run_and_wakes_the_computer() {
        let run = serde_json::to_value(request(&message(Intent::Run))).unwrap();
        assert_eq!(run["commandId"], "m1");
        assert_eq!(run["wake"], "explicit-resume");
        assert_eq!(run["action"]["payload"]["kind"], "run");
        assert_eq!(run["action"]["payload"]["messageId"], "m1");
        let request = &run["action"]["payload"]["request"];
        assert_eq!(request["autoApprove"], true);
        assert_eq!(request["attachments"], json!(["/data/uploads/1-a.png"]));
    }
    #[test]
    fn a_message_without_settings_uses_the_conversations_own() {
        let mut plain = message(Intent::Run);
        plain.settings = None;
        let sent = serde_json::to_value(request(&plain)).unwrap();
        assert_eq!(sent["action"]["type"], "queue");
        assert_eq!(sent["action"]["holdForTurnEnd"], false);
    }
    #[test]
    fn a_steer_is_its_own_command_unless_it_carries_files() {
        let mut steer = message(Intent::JoinTurn);
        let sent = serde_json::to_value(request(&steer)).unwrap();
        assert_eq!(sent["action"]["type"], "queue");
        assert_eq!(sent["action"]["holdForTurnEnd"], true);
        steer.files.clear();
        let sent = serde_json::to_value(request(&steer)).unwrap();
        assert_eq!(sent["action"]["payload"]["kind"], "steer");
        assert_eq!(sent["wake"], "preserve-sleep");
    }
    #[test]
    fn only_unreviewed_lost_messages_are_reviewed() {
        let history = json!({"commandAdmissions":[
            {"commandId":"a","executionState":"outcome-unknown"},
            {"commandId":"b","executionState":"outcome-unknown","unknownReviewed":true},
            {"commandId":"c","executionState":"failed"}]});
        assert_eq!(lost(&history), ["a"]);
        assert!(lost(&json!({})).is_empty());
    }
}
