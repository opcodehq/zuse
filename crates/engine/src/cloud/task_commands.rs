//! Explicit API-owned commands. Legacy guest RPC is never a fallback for a v2 task.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use zuse_protocol::{
    chat_queue::QueueDeliveryGate, cloud_assets::Asset, cloud_task_commands as wire, methods,
    session_commands::SessionCommandPayload,
};
pub(super) mod assets;

type ModeKey = (String, Option<String>, String);
#[derive(Default)]
pub(super) struct Manager {
    uploads: assets::Manager,
    modes: std::sync::Mutex<std::collections::HashMap<ModeKey, (Mode, i64)>>,
}
/// What a computer's server metadata says about its commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode {
    v2: bool,
    queue_selection_version: u32,
    /// Whether it keeps a record of every message (0: it doesn't).
    record_version: u32,
    /// Most files one message may carry on this server.
    attachment_limit: usize,
}
impl Mode {
    fn from_metadata(metadata: &Value) -> Self {
        Self {
            v2: metadata["commandDeliveryMode"] == wire::MODE
                && metadata["commandAdmissionVersion"] == wire::VERSION,
            queue_selection_version: metadata["queueRunSelectionVersion"].as_u64().unwrap_or(0)
                as u32,
            record_version: metadata["messageRecordVersion"].as_u64().unwrap_or(0) as u32,
            attachment_limit: zuse_protocol::cloud_assets::advertised_limit(
                &metadata[zuse_protocol::cloud_assets::MESSAGE_LIMIT_FIELD],
            ),
        }
    }
}
impl Manager {
    pub(super) fn hosted() -> Self {
        Self {
            uploads: assets::Manager::hosted(),
            modes: Default::default(),
        }
    }

    fn cached(&self, key: &ModeKey) -> Option<Mode> {
        self.modes
            .lock()
            .ok()?
            .get(key)
            .filter(|(_, at)| *at > chrono::Utc::now().timestamp_millis() - 10_000)
            .map(|(mode, _)| *mode)
    }
    fn remember(&self, key: ModeKey, mode: Mode) {
        if let Ok(mut rows) = self.modes.lock() {
            let now = chrono::Utc::now().timestamp_millis();
            rows.retain(|k, (_, at)| k.0 == key.0 && k.1 == key.1 && *at > now - 10_000);
            if rows.len() < 512 || rows.contains_key(&key) {
                rows.insert(key, (mode, now));
            }
        }
    }
}
/// How many files a cloud action carries; zero for actions without any.
fn action_files(action: &wire::Action) -> usize {
    match action {
        wire::Action::Submit {
            attachments,
            payload,
            ..
        } => {
            attachments.len()
                + match payload {
                    SessionCommandPayload::Run { request, .. } => request.attachments.len(),
                    _ => 0,
                }
        }
        wire::Action::Queue { input, .. } | wire::Action::Edit { input, .. } => {
            input.attachments.len() + input.computer_files.len()
        }
        _ => 0,
    }
}

/// What a message that failed for a known refusal reason (its execution's
/// `errorCode`) means for the user. `None` for failures with no such reason.
pub fn refusal_message(code: &str) -> Option<&'static str> {
    super::task_rejection(code)
}

/// What the queue header says while the server holds a conversation's
/// queued messages (its `queueError`). `None` for anything else.
pub fn queue_hold_message(code: &str) -> Option<&'static str> {
    Some(match code {
        "workspace_plan_required" => "Waiting: this workspace needs a paid plan",
        wire::QUEUE_REVIEW_REQUIRED => "Waiting: retry or discard the earlier message",
        wire::QUEUE_COMPUTER_ASLEEP => "Waiting: sends when the computer wakes",
        _ => return None,
    })
}

pub const ASSET_PREFIX: &str = "cloud-asset://";
pub fn asset_ref(asset: &Asset) -> Result<String> {
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(asset)?);
    ensure!(encoded.len() <= 4096, "Invalid cloud attachment metadata.");
    Ok(format!(
        "{ASSET_PREFIX}{encoded}/{}",
        asset.original_name.replace(['/', '\\'], "_")
    ))
}
pub fn parse_asset_ref(path: &str) -> Result<Asset> {
    let encoded = path
        .strip_prefix(ASSET_PREFIX)
        .and_then(|v| v.split('/').next())
        .filter(|v| !v.is_empty() && v.len() <= 4096)
        .ok_or_else(|| {
            anyhow::anyhow!("Upload this attachment to the selected cloud computer first.")
        })?;
    let asset: Asset = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(encoded)?)?;
    ensure!(
        !asset.asset_id.is_empty()
            && asset.size_bytes <= zuse_protocol::cloud_assets::MAX_BYTES
            && asset.original_name.len() <= 512
            && zuse_protocol::cloud_assets::supported_mime(&asset.mime_type),
        "Invalid cloud attachment metadata."
    );
    Ok(asset)
}
fn paths(value: &Value) -> Result<Vec<Asset>> {
    let rows = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Cloud attachments are unavailable."))?;
    ensure!(
        rows.len() <= zuse_protocol::cloud_assets::MAX_ASSETS,
        "{}",
        zuse_protocol::cloud_assets::too_many_message(zuse_protocol::cloud_assets::MAX_ASSETS)
    );
    rows.iter()
        .map(|v| {
            parse_asset_ref(
                v.as_str()
                    .ok_or_else(|| anyhow::anyhow!("Invalid cloud attachment."))?,
            )
        })
        .collect()
}
fn string(p: &Value, key: &str) -> Result<String> {
    Ok(p[key]
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 512)
        .ok_or_else(|| anyhow::anyhow!("Cloud command is missing {key}."))?
        .to_owned())
}
fn revision(p: &Value) -> Result<i64> {
    p["revision"]
        .as_i64()
        .filter(|r| *r > 0)
        .ok_or_else(|| anyhow::anyhow!("This queued message changed. Refresh the queue."))
}
/// Queue verbs that act on a row as it is now, whatever its text: Send next,
/// Steer, Send now, Move and Remove. The app can hold no revision for a row
/// (one queued a moment ago, or listed by a read that missed it), or an old
/// one (the row was edited, or claimed and put back). These read the row's
/// current revision from the server instead of failing; edits keep their
/// revision, since a changed row is a real conflict for them.
fn follows_current_revision(name: &str, p: &Value) -> bool {
    match name {
        methods::SEND_QUEUED_MESSAGE_NOW
        | methods::STEER_QUEUED_MESSAGE_NOW
        | methods::MOVE_QUEUED_MESSAGE => true,
        methods::REMOVE_QUEUED_MESSAGE => p["leaseId"].as_str().is_none(),
        _ => false,
    }
}
/// Row `p["id"]`'s revision in a server queue page, when it still lists it.
fn current_revision(page: &Value, p: &Value) -> Option<i64> {
    page["items"]
        .as_array()?
        .iter()
        .find(|row| row["id"] == p["id"])?["revision"]
        .as_i64()
        .filter(|r| *r > 0)
}
/// The command id of the one retry at a refreshed revision: derived from
/// the first, so a replay of the same action stays idempotent.
fn refreshed_command_id(command_id: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("{command_id}\0current-revision").as_bytes())
    )
}
/// Whether the server refused a queue verb because its revision was stale.
fn stale_revision(result: &Result<Value>) -> bool {
    result
        .as_ref()
        .err()
        .and_then(|error| error.downcast_ref::<super::CloudHttpFailure>())
        .and_then(|super::CloudHttpFailure(_, code)| code.as_deref())
        == Some("cloud_task_queue_changed")
}
/// The admission query a `CloudTaskCommand` carries: a caller that shows
/// server-queued messages asks for a run that has to wait for its computer to
/// be queued instead of refused ([`QUEUE_WHILE_WAITING`]). Servers without it
/// ignore the flag and refuse as before.
///
/// [`QUEUE_WHILE_WAITING`]: zuse_protocol::cloud_runtime_updates::QUEUE_WHILE_WAITING
pub(super) fn submit_query(params: &Value) -> Vec<(String, String)> {
    use zuse_protocol::cloud_runtime_updates::QUEUE_WHILE_WAITING;
    if params[QUEUE_WHILE_WAITING] == true {
        vec![(QUEUE_WHILE_WAITING.into(), "true".into())]
    } else {
        Vec::new()
    }
}
/// Whether `path` has the shape of a file uploaded to a cloud computer
/// (`<data>/uploads/<id>-<name>`). The computer itself checks it is one of its
/// own uploads before a run reads it.
fn computer_upload_path(path: &str) -> bool {
    let path = std::path::Path::new(path);
    path.is_absolute()
        && path.as_os_str().len() <= 1024
        && path.components().all(|part| {
            matches!(
                part,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        })
        && path
            .parent()
            .and_then(|parent| parent.file_name())
            .is_some_and(|name| name == "uploads")
}
/// Splits a queued message's files: `cloud-asset://` refs are files a server
/// still holds, and absolute paths are files already uploaded straight to the
/// computer (a queued row lists both kinds under `attachments`).
fn queued_files(p: &Value) -> Result<(Vec<Asset>, Vec<String>)> {
    let mut computer: Vec<String> =
        serde_json::from_value(p.get("computerFiles").cloned().unwrap_or(json!([])))?;
    let mut assets = Vec::new();
    for path in p
        .get("attachments")
        .unwrap_or(&json!([]))
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Cloud attachments are unavailable."))?
    {
        let path = path
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid cloud attachment."))?;
        if path.starts_with(ASSET_PREFIX) {
            assets.push(Value::String(path.to_owned()));
        } else if path.starts_with('/') {
            if !computer.iter().any(|known| known == path) {
                computer.push(path.to_owned());
            }
        } else {
            parse_asset_ref(path)?;
        }
    }
    let assets = paths(&Value::Array(assets))?;
    ensure!(
        assets.len() + computer.len() <= zuse_protocol::cloud_assets::MAX_ASSETS,
        "{}",
        zuse_protocol::cloud_assets::too_many_message(zuse_protocol::cloud_assets::MAX_ASSETS)
    );
    Ok((assets, computer))
}
fn input(p: &Value) -> Result<wire::Input> {
    let (attachments, computer_files) = queued_files(p)?;
    Ok(wire::Input {
        run_selection: serde_json::from_value(
            p.get("runSelection").cloned().unwrap_or(Value::Null),
        )?,
        text: p["text"].as_str().unwrap_or_default().to_owned(),
        attachments,
        computer_files,
        file_refs: serde_json::from_value(p.get("fileRefs").cloned().unwrap_or(json!([])))?,
        skill_refs: serde_json::from_value(p.get("skillRefs").cloned().unwrap_or(json!([])))?,
        annotations: serde_json::from_value(p.get("annotations").cloned().unwrap_or(json!([])))?,
        as_goal: p["asGoal"] == true,
        source: None,
    })
}
pub(super) fn normalize(name: &str, p: &Value) -> Result<wire::Request> {
    let session_id = string(p, "chatId")?;
    let command_id = p["cloudCommandId"]
        .as_str()
        .or_else(|| p["commandId"].as_str())
        .filter(|v| !v.is_empty() && v.len() <= 128)
        .map(str::to_owned)
        .ok_or_else(|| {
            anyhow::anyhow!("Cloud action identity is missing. Retry the original action.")
        })?;
    let action = match name {
        methods::CREATE_THREAD_SESSION => wire::Action::CreateSession {
            title: p["title"].as_str().map(str::to_owned),
        },
        methods::QUEUE_COMMAND => {
            let mut payload: SessionCommandPayload = serde_json::from_value(p["command"].clone())?;
            let attachments = if let SessionCommandPayload::Run { request, .. } = &mut payload {
                // Files already uploaded straight to the computer stay on the
                // run by their path there; `cloud-asset://` refs are files a
                // server still holds. Any other path (this device's) fails.
                let (computer, held): (Vec<String>, Vec<String>) =
                    std::mem::take(&mut request.attachments)
                        .into_iter()
                        .partition(|path| computer_upload_path(path));
                let assets = paths(&serde_json::to_value(&held)?)?;
                ensure!(
                    assets.len() + computer.len() <= zuse_protocol::cloud_assets::MAX_ASSETS,
                    "{}",
                    zuse_protocol::cloud_assets::too_many_message(
                        zuse_protocol::cloud_assets::MAX_ASSETS
                    )
                );
                // Local cwd, worktree and MCP configuration are never guest authority.
                ensure!(
                    request.worktree.is_none() && request.mcp.is_none() && request.resume.is_none(),
                    "This cloud action requires a task-relative run."
                );
                request.prompt = zuse_protocol::message_attachments::parse(&request.prompt).text;
                // A chat whose folder the computer owns (an Intern's own chat
                // runs in its Intern's folder, set by the computer for every
                // turn) shows that absolute path. Send it as the chat's own
                // folder: refusing it here failed every send in a cloud
                // Intern's chat before it left this device (2026-12-18).
                if std::path::Path::new(&request.cwd).is_absolute() || request.cwd.starts_with('~')
                {
                    tracing::info!(cwd = %request.cwd, "Cloud run sent in the chat's own folder");
                    request.cwd = ".".into();
                }
                ensure!(
                    request.cwd.len() <= 4096
                        && !request.cwd.contains('\\')
                        && !std::path::Path::new(&request.cwd).is_absolute()
                        && std::path::Path::new(&request.cwd)
                            .components()
                            .all(|part| matches!(
                                part,
                                std::path::Component::Normal(_) | std::path::Component::CurDir
                            )),
                    "Choose a task-relative working directory for this cloud command."
                );
                if request.cwd.is_empty() {
                    request.cwd = ".".into();
                }
                request.attachments = computer;
                assets
            } else {
                if let SessionCommandPayload::Steer { prompt, .. } = &payload {
                    ensure!(
                        zuse_protocol::message_attachments::parse(prompt)
                            .attachments
                            .is_empty(),
                        "Use Send now to deliver cloud attachments."
                    );
                }
                Vec::new()
            };
            let message_id = match &payload {
                SessionCommandPayload::Run { message_id, .. } => message_id.clone(),
                SessionCommandPayload::Steer {
                    message_id: Some(id),
                    ..
                } => id.clone(),
                _ => format!("message:{command_id}"),
            };
            wire::Action::Submit {
                message_id,
                payload,
                attachments,
                based_on: serde_json::from_value(p.get("basedOn").cloned().unwrap_or(Value::Null))?,
            }
        }
        methods::QUEUE_MESSAGE => wire::Action::Queue {
            queue_id: p["queueId"]
                .as_str()
                .or_else(|| p["messageId"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("message:{command_id}")),
            message_id: p["messageId"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("message:{command_id}")),
            input: input(p)?,
            hold_for_turn_end: p["holdForTurnEnd"] == true,
            join_turn: false,
        },
        methods::UPDATE_QUEUED_MESSAGE => wire::Action::Edit {
            queue_id: string(p, "id")?,
            revision: revision(p)?,
            input: input(p)?,
            lease_id: None,
        },
        methods::REMOVE_QUEUED_MESSAGE => wire::Action::Delete {
            queue_id: string(p, "id")?,
            revision: revision(p)?,
            lease_id: p["leaseId"].as_str().map(str::to_owned),
        },
        methods::MOVE_QUEUED_MESSAGE => wire::Action::Move {
            queue_id: string(p, "id")?,
            revision: revision(p)?,
            to_index: p["toIndex"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| anyhow::anyhow!("Invalid queue position."))?,
        },
        methods::SEND_QUEUED_MESSAGE_NOW => wire::Action::SendNow {
            queue_id: string(p, "id")?,
            revision: revision(p)?,
        },
        methods::STEER_QUEUED_MESSAGE_NOW => wire::Action::SteerNow {
            explicit: p["explicit"].as_bool().unwrap_or(true),
            queue_id: string(p, "id")?,
            revision: revision(p)?,
            based_on: serde_json::from_value(p.get("basedOn").cloned().unwrap_or(Value::Null))?,
        },
        methods::BEGIN_QUEUED_MESSAGE_EDIT => wire::Action::BeginEdit {
            queue_id: string(p, "id")?,
            revision: revision(p)?,
            editor_device_id: string(p, "editorDeviceId")?,
            editor_instance_id: string(p, "editorInstanceId")?,
        },
        methods::RENEW_QUEUED_MESSAGE_EDIT => wire::Action::RenewEdit {
            queue_id: string(p, "id")?,
            lease_id: string(p, "leaseId")?,
        },
        methods::FINISH_QUEUED_MESSAGE_EDIT => match p["action"].as_str() {
            Some("cancel" | "releaseUnchanged") => wire::Action::CancelEdit {
                queue_id: string(p, "id")?,
                lease_id: string(p, "leaseId")?,
            },
            Some("discard") => wire::Action::Delete {
                queue_id: string(p, "id")?,
                revision: revision(p)?,
                lease_id: Some(string(p, "leaseId")?),
            },
            Some("commit") => wire::Action::Edit {
                queue_id: string(p, "id")?,
                revision: revision(p)?,
                input: input(p)?,
                lease_id: Some(string(p, "leaseId")?),
            },
            _ => anyhow::bail!("Invalid cloud queue edit action."),
        },
        _ => anyhow::bail!("Unsupported cloud command action."),
    };
    // Only an explicit foreground Run may request wake. Queue maintenance,
    // session creation and steering remain nonwaking even if a caller adds it.
    let wake = if matches!(
        &action,
        wire::Action::Submit {
            payload: SessionCommandPayload::Run { .. },
            ..
        }
    ) {
        serde_json::from_value::<Option<wire::WakePolicy>>(
            p.get("wake").cloned().unwrap_or(Value::Null),
        )?
        .unwrap_or_default()
    } else {
        wire::WakePolicy::PreserveSleep
    };
    Ok(wire::Request {
        command_id,
        session_id,
        action,
        wake,
    })
}
/// The editing gate a server row shows. The server keeps leases as keyed
/// hashes, so the gate names no lease and no base version; an expired lease
/// awaits review, as on a local host.
fn server_gate(editing: &Value, now: i64) -> Option<QueueDeliveryGate> {
    let expires_at_ms = editing["expiresAt"].as_i64()?;
    let owner_device_id = editing["deviceId"].as_str().unwrap_or_default().to_owned();
    Some(if expires_at_ms > now {
        QueueDeliveryGate::Editing {
            lease_id: String::new(),
            owner_device_id,
            owner_instance_id: editing["instanceId"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            acquired_at_ms: 0,
            expires_at_ms,
            base_text_hash: String::new(),
        }
    } else {
        QueueDeliveryGate::ReviewRequired {
            previous_lease_id: String::new(),
            owner_device_id,
            since_ms: expires_at_ms,
            base_text_hash: String::new(),
        }
    })
}
/// A server queue page in the row shape `WatchQueue` streams for a local
/// host, keeping the server's own fields (revision, messageId, input).
fn queue_page(mut page: Value, now: i64) -> Result<Value> {
    if let Some(rows) = page["items"].as_array_mut() {
        for row in rows {
            let assets: Vec<Asset> =
                serde_json::from_value(row.get("attachments").cloned().unwrap_or(json!([])))?;
            let mut files = assets.iter().map(asset_ref).collect::<Result<Vec<_>>>()?;
            // Files uploaded straight to the computer are listed by their path there.
            let computer: Vec<String> =
                serde_json::from_value(row.get("computerFiles").cloned().unwrap_or(json!([])))?;
            files.extend(computer);
            row["attachments"] = json!(files);
            row["issuedBy"] = json!("");
            row["issuedAt"] = row.get("createdAt").cloned().unwrap_or(json!(0));
            if let Some(gate) = server_gate(&row["editing"], now) {
                row["deliveryGate"] = serde_json::to_value(gate)?;
            }
        }
    }
    Ok(page)
}
fn queue_row<'a>(page: Option<&'a Value>, p: &Value) -> Option<&'a Value> {
    page?["items"]
        .as_array()?
        .iter()
        .find(|row| row["id"] == p["id"] && row["revision"] == p["revision"])
}
/// A new thread's chat row, from the server's registration of its session.
fn registered_chat(p: &Value, reply: &Value) -> Result<Value> {
    ensure!(
        reply["sessionId"] == p["chatId"]
            && reply["threadId"].as_str().is_some_and(|id| !id.is_empty()),
        "Cloud session response does not match its requested identity."
    );
    let at = reply["createdAt"]
        .as_i64()
        .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
        .ok_or_else(|| anyhow::anyhow!("Cloud session timestamp is unavailable."))?;
    let mut chat = p
        .get("templateChat")
        .filter(|c| c.is_object())
        .cloned()
        .unwrap_or(json!({}));
    chat["id"] = reply["sessionId"].clone();
    chat["threadId"] = reply["threadId"].clone();
    chat["createdAt"] = json!(at);
    chat["archived"] = json!(false);
    chat["cwd"] = json!(".");
    chat["title"] = p["title"].clone();
    chat["harnessSessionId"] = Value::Null;
    chat["harnessSessionCwd"] = Value::Null;
    chat["lastMessageAt"] = Value::Null;
    chat["lastMessagePreview"] = Value::Null;
    Ok(chat)
}
/// The local reply for an admitted cloud action. `queue` is the page read
/// before an edit began or committed.
fn local_reply(name: &str, p: &Value, reply: Value, queue: Option<&Value>) -> Result<Value> {
    use zuse_protocol::chat_queue::{BeginEditOutcome, FinishEditOutcome, RenewEditOutcome, Sent};
    let finished = |action: &Value| match action.as_str() {
        Some("discard") => FinishEditOutcome::Discarded,
        Some("cancel") => FinishEditOutcome::Cancelled,
        Some("releaseUnchanged") => FinishEditOutcome::Released,
        _ => FinishEditOutcome::Committed,
    };
    Ok(match name {
        methods::CREATE_THREAD_SESSION => registered_chat(p, &reply)?,
        methods::BEGIN_QUEUED_MESSAGE_EDIT => {
            let lease_id = reply["leaseId"].as_str().filter(|id| !id.is_empty());
            let expires_at_ms = reply["expiresAt"].as_i64().filter(|at| *at > 0);
            let (Some(lease_id), Some(expires_at_ms)) = (lease_id, expires_at_ms) else {
                anyhow::bail!("The cloud edit lease was not confirmed.");
            };
            ensure!(
                reply["revision"] == p["revision"],
                "The cloud edit lease was not confirmed."
            );
            let row = queue_row(queue, p).ok_or_else(|| {
                anyhow::anyhow!("The queued text changed before editing. Refresh the queue.")
            })?;
            let text = row["text"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("Queued text is unavailable."))?;
            serde_json::to_value(BeginEditOutcome::Acquired {
                lease_id: lease_id.into(),
                text: text.into(),
                attachments: serde_json::from_value(row["attachments"].clone())?,
                // The server checks the revision; the client echoes this back.
                base_text_hash: format!("{:x}", Sha256::digest(text.as_bytes())),
                expires_at_ms,
            })?
        }
        methods::RENEW_QUEUED_MESSAGE_EDIT => {
            let expires_at_ms = reply["expiresAt"]
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("The cloud edit lease was not renewed."))?;
            serde_json::to_value(RenewEditOutcome::Renewed { expires_at_ms })?
        }
        methods::FINISH_QUEUED_MESSAGE_EDIT => serde_json::to_value(finished(&p["action"]))?,
        methods::SEND_QUEUED_MESSAGE_NOW | methods::STEER_QUEUED_MESSAGE_NOW => {
            serde_json::to_value(Sent {
                sent: true,
                command_id: reply["commandId"].as_str().map(str::to_owned),
                durably_admitted: reply["durablyAdmitted"].as_bool(),
            })?
        }
        _ => reply,
    })
}
/// The local outcome when the page read before an edit no longer has the row
/// at the caller's revision: a gone row is missing, a commit onto a changed
/// row conflicts.
fn stale_reply(name: &str, p: &Value, queue: Option<&Value>) -> Option<Value> {
    use zuse_protocol::chat_queue::{BeginEditOutcome, Changed, FinishEditOutcome};
    if queue_row(queue, p).is_some() {
        return None;
    }
    let current = queue?["items"]
        .as_array()?
        .iter()
        .find(|row| row["id"] == p["id"]);
    let reply = match (name, current) {
        (methods::BEGIN_QUEUED_MESSAGE_EDIT, None) => {
            serde_json::to_value(BeginEditOutcome::Missing)
        }
        (methods::UPDATE_QUEUED_MESSAGE, None) => serde_json::to_value(Changed { changed: false }),
        (methods::FINISH_QUEUED_MESSAGE_EDIT, None) => {
            serde_json::to_value(FinishEditOutcome::Missing)
        }
        (methods::FINISH_QUEUED_MESSAGE_EDIT, Some(row)) => {
            serde_json::to_value(FinishEditOutcome::Conflict {
                current_text: row["text"].as_str().unwrap_or_default().to_owned(),
            })
        }
        _ => return None,
    };
    reply.ok()
}
/// The local outcome a server refusal of a queue verb stands for: a row the
/// server no longer queues is missing, a lease it does not honour is lost, a
/// commit at a stale revision conflicts. `None` keeps the error.
fn refused_reply(name: &str, p: &Value, code: &str, queue: Option<&Value>) -> Option<Value> {
    use zuse_protocol::chat_queue::{
        BeginEditOutcome, Changed, FinishEditOutcome, Removed, RenewEditOutcome, Sent,
    };
    let gone = matches!(
        code,
        "cloud_task_queue_not_found" | "cloud_task_queue_already_claimed"
    );
    let lost = matches!(
        code,
        "cloud_task_queue_edit_locked" | "cloud_task_queue_edit_expired"
    );
    let reply = match name {
        methods::BEGIN_QUEUED_MESSAGE_EDIT if gone => {
            serde_json::to_value(BeginEditOutcome::Missing)
        }
        methods::BEGIN_QUEUED_MESSAGE_EDIT if code == "cloud_task_queue_edit_locked" => {
            let gate = queue_row(queue, p).and_then(|row| server_gate(&row["editing"], 0));
            let (owner_device_id, expires_at_ms) = match gate {
                Some(QueueDeliveryGate::Editing {
                    owner_device_id,
                    expires_at_ms,
                    ..
                }) => (owner_device_id, expires_at_ms),
                _ => (String::new(), 0),
            };
            serde_json::to_value(BeginEditOutcome::Locked {
                owner_device_id,
                expires_at_ms,
            })
        }
        methods::RENEW_QUEUED_MESSAGE_EDIT if gone => {
            serde_json::to_value(RenewEditOutcome::Missing)
        }
        methods::RENEW_QUEUED_MESSAGE_EDIT if lost => serde_json::to_value(RenewEditOutcome::Lost),
        methods::FINISH_QUEUED_MESSAGE_EDIT if gone => {
            serde_json::to_value(FinishEditOutcome::Missing)
        }
        methods::FINISH_QUEUED_MESSAGE_EDIT if lost => {
            serde_json::to_value(FinishEditOutcome::Lost)
        }
        methods::FINISH_QUEUED_MESSAGE_EDIT if code == "cloud_task_queue_changed" => {
            let current_text = queue_row(queue, p)
                .and_then(|row| row["text"].as_str())
                .unwrap_or_default()
                .to_owned();
            serde_json::to_value(FinishEditOutcome::Conflict { current_text })
        }
        methods::UPDATE_QUEUED_MESSAGE | methods::MOVE_QUEUED_MESSAGE if gone => {
            serde_json::to_value(Changed { changed: false })
        }
        methods::REMOVE_QUEUED_MESSAGE if gone => serde_json::to_value(Removed { removed: false }),
        methods::SEND_QUEUED_MESSAGE_NOW | methods::STEER_QUEUED_MESSAGE_NOW if gone => {
            serde_json::to_value(Sent {
                sent: false,
                command_id: None,
                durably_admitted: None,
            })
        }
        _ => return None,
    };
    reply.ok()
}

/// Controller-only signal after admission. Its consumer owns a passive status
/// subscription; constructing a weak Manager entry here would drop the socket.
pub(super) fn passive_attachment(
    auth: &Auth,
    account: &str,
    organization: Option<&str>,
    workspace: &str,
    request: &wire::Request,
    receipt: &Value,
) -> Result<Option<Value>> {
    scoped(auth, account, organization)?;
    if request.wake != wire::WakePolicy::ExplicitResume
        || !matches!(
            &request.action,
            wire::Action::Submit {
                payload: SessionCommandPayload::Run { .. },
                ..
            }
        )
        || receipt["durablyAdmitted"] != true
        || receipt["commandId"] != request.command_id
    {
        return Ok(None);
    }
    Ok(Some(
        json!({"mode":"passive","accountId":account,"organizationId":organization,
        "workspaceId":workspace,"sessionId":request.session_id,"commandId":request.command_id}),
    ))
}

fn scoped(auth: &Auth, account: &str, organization: Option<&str>) -> Result<()> {
    ensure!(
        auth.user_id().as_deref() == Some(account) && auth.state().org_id() == organization,
        "The cloud account changed. Reopen this computer."
    );
    Ok(())
}
async fn queue(
    api: &CloudApi,
    auth: &Auth,
    account: &str,
    organization: Option<&str>,
    workspace: &str,
    session: &str,
) -> Result<Value> {
    scoped(auth, account, organization)?;
    let token = auth.access_token().await?;
    scoped(auth, account, organization)?;
    // When this read was sent: the app drops a message it saw saved only
    // when a read sent after the save no longer lists it.
    let sent_at = chrono::Utc::now().timestamp_millis();
    let result = api
        .request_scoped(
            &token,
            &[
                "v1",
                "cloud",
                "workspaces",
                workspace,
                "task-commands",
                "queue",
            ],
            None,
            organization,
            &[("sessionId".into(), session.into())],
        )
        .await?;
    scoped(auth, account, organization)?;
    let mut page = queue_page(result, sent_at)?;
    page["readAt"] = json!(sent_at);
    Ok(page)
}
/// Whether a queue read reaches the app. A read prompted by an event is sent
/// only when the queue changed; an interval read is always sent, with its
/// read time, so a message saved and claimed between two reads (which leaves
/// the rows unchanged) still leaves the app's queue.
fn deliver_queue_page(page: &Value, previous: &Value, periodic: bool) -> bool {
    let rows = |page: &Value| {
        let mut page = page.clone();
        if let Some(page) = page.as_object_mut() {
            page.remove("readAt");
        }
        page
    };
    periodic || rows(page) != rows(previous)
}
/// How often an open queue is read again without an account event.
const QUEUE_REVALIDATE: std::time::Duration = std::time::Duration::from_secs(15);
fn queue_hint(frame: &Value, workspace: &str) -> bool {
    let data = &frame["data"];
    matches!(
        data["type"].as_str(),
        Some("ready" | "reset" | "revalidate")
    ) || data["events"].as_array().is_some_and(|events| {
        // A turn starting or ending (a `conversation` or `workspace` hint)
        // can claim the queue's head without a queue hint of its own.
        events.iter().any(|e| {
            matches!(
                e["kind"].as_str(),
                Some("task-command-queue" | "conversation" | "workspace")
            ) && (e["workspaceId"] == workspace || e["resourceId"] == workspace)
        })
    })
}
/// Uploads marked for the computer, and reads of a file already there (an
/// absolute path rather than a server `cloud-asset://` ref), go to the
/// computer itself instead of server asset storage.
pub(super) fn computer_file_call(name: &str, p: &Value) -> bool {
    match name {
        methods::UPLOAD_CHUNK | methods::UPLOAD_COMMIT => p["computer"] == true,
        methods::READ_ATTACHMENT_CHUNK => {
            p["path"].as_str().is_some_and(|path| path.starts_with('/'))
        }
        _ => false,
    }
}
/// How a computer's server takes commands, read at most every ten seconds.
async fn mode(
    api: &CloudApi,
    auth: &Auth,
    token: &str,
    account: &str,
    organization: Option<&str>,
    workspace: &str,
) -> Result<Mode> {
    let key = (
        account.to_owned(),
        organization.map(str::to_owned),
        workspace.to_owned(),
    );
    if let Some(mode) = api.task_commands.cached(&key) {
        return Ok(mode);
    }
    let metadata = api
        .request_scoped(
            token,
            &["v1", "cloud", "workspaces", workspace],
            None,
            organization,
            &[],
        )
        .await?;
    scoped(auth, account, organization)?;
    let metadata = metadata.get("workspace").unwrap_or(&metadata);
    let mode = Mode::from_metadata(metadata);
    ensure!(
        mode.v2
            || metadata["commandDeliveryMode"].is_null()
            || metadata["commandDeliveryMode"] == "mailbox-v1",
        "Cloud command mode is unsupported. Reopen this computer."
    );
    api.task_commands.remember(key, mode);
    Ok(mode)
}
impl CloudApi {
    /// The message records `place`'s server keeps; 0 from before it kept any.
    pub(crate) async fn message_record_version(
        &self,
        auth: &Auth,
        place: &zuse_protocol::submit::CloudPlace,
    ) -> Result<u32> {
        let organization = place.organization_id.as_deref();
        let token = auth.access_token().await?;
        scoped(auth, &place.account_id, organization)?;
        let mode = mode(
            self,
            auth,
            &token,
            &place.account_id,
            organization,
            &place.workspace_id,
        )
        .await?;
        if !mode.v2 {
            return Err(super::TaskRejection(
                "This computer does not support server-admitted commands. Reopen its current configuration.",
            )
            .into());
        }
        Ok(mode.record_version)
    }
    pub(crate) async fn pick_settings(
        &self,
        auth: &Auth,
        place: &zuse_protocol::submit::CloudPlace,
        session: &str,
        pick: &zuse_protocol::messages::SettingsPick,
    ) -> Result<Value> {
        let organization = place.organization_id.as_deref();
        let token = auth.access_token().await?;
        scoped(auth, &place.account_id, organization)?;
        self.request_scoped(
            &token,
            &zuse_protocol::messages::settings_path(&place.workspace_id, session),
            Some(serde_json::to_value(pick)?),
            organization,
            &[],
        )
        .await
    }
    /// A conversation as its server keeps it, with its recent messages.
    pub(crate) async fn message_history(
        &self,
        auth: &Auth,
        place: &zuse_protocol::submit::CloudPlace,
        session: &str,
    ) -> Result<Value> {
        let organization = place.organization_id.as_deref();
        let token = auth.access_token().await?;
        scoped(auth, &place.account_id, organization)?;
        self.request_scoped(
            &token,
            &[
                "v1",
                "cloud",
                "workspaces",
                &place.workspace_id,
                "sessions",
                session,
                "task-history",
            ],
            None,
            organization,
            &[],
        )
        .await
    }
}
/// One change to a waiting message, answered as a chat on this device does.
pub(crate) async fn act(
    api: Arc<CloudApi>,
    auth: Auth,
    place: &zuse_protocol::submit::CloudPlace,
    method: &str,
    params: Value,
) -> Result<Value, zuse_rpc::RpcError> {
    use futures::StreamExt;
    let reply = maybe_forward(
        api,
        auth,
        place.account_id.clone(),
        place.organization_id.clone(),
        place.workspace_id.clone(),
        method,
        params,
        0,
    )
    .await?;
    match reply {
        Some(zuse_rpc::RpcReply::Value(value)) => Ok(value),
        Some(zuse_rpc::RpcReply::Stream(mut stream)) => {
            Ok(stream.next().await.unwrap_or_default()["ok"].take())
        }
        _ => Err(zuse_rpc::RpcError::Failed(
            "This computer can't change waiting messages.".into(),
        )),
    }
}
/// Called before acquiring an execution environment. A sleeping guest stays asleep.
pub(super) async fn maybe_forward(
    api: Arc<CloudApi>,
    auth: Auth,
    account: String,
    organization: Option<String>,
    workspace: String,
    name: &str,
    p: Value,
    id: u64,
) -> Result<Option<zuse_rpc::RpcReply>, zuse_rpc::RpcError> {
    use futures::StreamExt;
    use zuse_rpc::{RpcError, RpcReply};
    // Files for a run, a queued message or a queued message's edit go straight
    // to the awake computer; the server never stores them, and they read back
    // from the computer. Server-held files of older clients still read back.
    if computer_file_call(name, &p) {
        return Ok(None);
    }
    if methods::spec(name).cloud == methods::CloudServer::Computer {
        return Ok(None);
    }
    let cleanup = (
        api.clone(),
        auth.clone(),
        account.clone(),
        organization.clone(),
        workspace.clone(),
    );
    // What a failure is logged with: never the message text or files.
    let chat = p["chatId"]
        .as_str()
        .or_else(|| p["request"]["chatId"].as_str())
        .map(str::to_owned);
    let mut command_id: Option<String> = p["request"]["commandId"]
        .as_str()
        .or_else(|| p["cloudCommandId"].as_str())
        .map(str::to_owned);
    let logged_workspace = workspace.clone();
    let run=async {
        scoped(&auth,&account,organization.as_deref())?;
        let token=auth.access_token().await?;scoped(&auth,&account,organization.as_deref())?;
        let Mode{v2,queue_selection_version,attachment_limit,..}=mode(&api,&auth,&token,&account,organization.as_deref(),&workspace).await?;
        if !v2 {
            ensure!(name!=methods::CLOUD_TASK_COMMAND&&p["commandDeliveryMode"]!=wire::MODE&&!p["path"].as_str().is_some_and(|v|v.starts_with(ASSET_PREFIX)),"This computer does not support server-admitted commands. Reopen its current configuration.");
            tracing::info!(
                legacy_path = "mailbox-v1",
                workspace = %workspace,
                method = name,
                "cloud legacy path telemetry"
            );
            return Ok::<_,anyhow::Error>(None);
        }
        if name==methods::WATCH_QUEUE {
            let session=string(&p,"chatId")?;
            // Subscribe first; invalidations committed during the initial read remain queued.
            let (feed,receiver)=api.account_events.subscribe(api.clone(),auth.clone())?;
            let first=queue(&api,&auth,&account,organization.as_deref(),&workspace,&session).await?;
            // Poll fast (QUEUE_REVALIDATE) only when the account-events WS is
            // down; when live, rely on push hints with a 120s safety-net tick.
            let live_rx = feed.live();
            let revalidate_interval = |live: &tokio::sync::watch::Receiver<bool>| {
                if *live.borrow() {
                    std::time::Duration::from_secs(120)
                } else {
                    QUEUE_REVALIDATE
                }
            };
            let next_read=tokio::time::Instant::now()+revalidate_interval(&live_rx);
            let stream=futures::stream::unfold((api,auth,account,organization,workspace,session,feed,live_rx,receiver,Some(first.clone()),first,next_read),move|(api,auth,account,organization,workspace,session,feed,live_rx,mut receiver,initial,mut previous,mut next_read)|async move{
                if let Some(page)=initial{return Some((json!({"id":id,"item":page}),(api,auth,account,organization,workspace,session,feed,live_rx,receiver,None,previous,next_read)));}
                loop{
                    // A missed or late account event must not leave the panel
                    // showing a stale queue: read it again at an interval too.
                    let next=match tokio::time::timeout_at(next_read,receiver.recv()).await{
                        Ok(next)=>Some(next),
                        Err(_)=>None,
                    };
                    let periodic=next.is_none();
                    if let Some(next)=next{
                        let dirty=match next{
                            Ok(frame)=>{
                                if frame["accountId"]!=account||frame["organizationId"].as_str()!=organization.as_deref(){continue;}
                                if frame["data"]["cacheRevoked"]==true||frame["data"]["revokedWorkspaceIds"].as_array().is_some_and(|ids|ids.iter().any(|v|v==&workspace)){
                                    return Some((json!({"id":id,"err":"Cloud access changed. Reopen this computer."}),(api,auth,account,organization,workspace,session,feed,live_rx,receiver,None,previous,next_read)));
                                }
                                queue_hint(&frame,&workspace)
                            },
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_))=>true,
                            Err(_)=>return None,
                        };
                        if !dirty{continue;}
                    }
                    let interval = if *live_rx.borrow() {
                        std::time::Duration::from_secs(120)
                    } else {
                        QUEUE_REVALIDATE
                    };
                    next_read=tokio::time::Instant::now()+interval;
                    match queue(&api,&auth,&account,organization.as_deref(),&workspace,&session).await{
                        Ok(page)=>{
                            if !deliver_queue_page(&page,&previous,periodic){continue;}
                            previous=page.clone();
                            return Some((json!({"id":id,"item":page}),(api,auth,account,organization,workspace,session,feed,live_rx,receiver,None,previous,next_read)));
                        }
                        Err(error) if periodic=>{
                            if let Some(repeats)=super::failure_log::admit(&format!("queue {workspace} {session}")){
                                tracing::warn!(workspace=%workspace,chat=%session,repeats,reason=%super::failure_log::reason(&error),error=%format!("{error:#}"),"cloud queue revalidation failed");
                            }
                            continue
                        },
                        Err(error)=>{
                            tracing::warn!(workspace=%workspace,chat=%session,reason=%super::failure_log::reason(&error),error=%format!("{error:#}"),"cloud queue could not be revalidated");
                            return Some((json!({"id":id,"err":format!("Cloud queue could not be revalidated. Reopen this computer. ({})",super::failure_log::reason(&error))}),(api,auth,account,organization,workspace,session,feed,live_rx,receiver,None,previous,next_read)));
                        }
                    }
                }
            }).boxed();
            return Ok(Some(RpcReply::Stream(stream)));
        }
        if matches!(name,methods::UPLOAD_CHUNK|methods::UPLOAD_COMMIT|methods::READ_ATTACHMENT_CHUNK){
            let reply=assets::forward(&api,&auth,&account,organization.as_deref(),&workspace,name,p).await?;
            return Ok(Some(RpcReply::Stream(futures::stream::once(async move{json!({"id":id,"ok":reply})}).boxed())));
        }
        let mut p=p;
        let gone=move|name:&str,p:&Value,page:&Value|refused_reply(name,p,"cloud_task_queue_not_found",Some(page)).map(|reply|RpcReply::Stream(futures::stream::once(async move{json!({"id":id,"ok":reply})}).boxed()));
        // A row the app holds no revision for is acted on at its current one.
        if follows_current_revision(name,&p) && p["revision"].as_i64().is_none_or(|r|r<=0) {
            let page=queue(&api,&auth,&account,organization.as_deref(),&workspace,&string(&p,"chatId")?).await?;
            match current_revision(&page,&p) {
                Some(revision)=>p["revision"]=json!(revision),
                None=>if let Some(reply)=gone(name,&p,&page) {return Ok(Some(reply));},
            }
        }
        let needs_snapshot=name==methods::BEGIN_QUEUED_MESSAGE_EDIT||name==methods::UPDATE_QUEUED_MESSAGE||(name==methods::FINISH_QUEUED_MESSAGE_EDIT&&p["action"]=="commit");
        let before=if needs_snapshot {Some(queue(&api,&auth,&account,organization.as_deref(),&workspace,&string(&p,"chatId")?).await?)}else{None};
        if needs_snapshot {
            // Editing starts from the row as it is now: its text comes from this read.
            if name==methods::BEGIN_QUEUED_MESSAGE_EDIT && let Some(revision)=before.as_ref().and_then(|page|current_revision(page,&p)) {p["revision"]=json!(revision);}
            if let Some(reply)=stale_reply(name,&p,before.as_ref()) {
                return Ok(Some(RpcReply::Stream(futures::stream::once(async move{json!({"id":id,"ok":reply})}).boxed())));
            }
            let row=queue_row(before.as_ref(),&p).ok_or_else(||anyhow::anyhow!("The queue changed. Review its current row before editing."))?;
            if name!=methods::BEGIN_QUEUED_MESSAGE_EDIT {for key in["attachments","fileRefs","skillRefs","annotations","asGoal","runSelection"]{if p.get(key).is_none(){if let Some(value)=row.get(key).or_else(||row["input"].get(key)){p[key]=value.clone();}}}}
        }
        let mut request=if name==methods::CLOUD_TASK_COMMAND {serde_json::from_value::<wire::Request>(p["request"].clone())?}else{
            tracing::info!(
                legacy_path = "task_commands::normalize",
                workspace = %workspace,
                method = name,
                "cloud legacy path telemetry"
            );
            normalize(name,&p).inspect_err(|error|tracing::warn!(workspace=%workspace,chat=?chat,method=name,error=%format!("{error:#}"),"cloud task command refused before sending"))?
        };
        let selected_queue = match &request.action {wire::Action::Queue{input,..}|wire::Action::Edit{input,..}=>input.run_selection.is_some(),_=>false};
        ensure!(!selected_queue || queue_selection_version==wire::QUEUE_RUN_SELECTION_VERSION,"This server cannot save the selected agent with queued messages yet. Your draft is preserved; wait for the current turn to finish, then Send.");
        // A server older than this app takes fewer files per message (eight)
        // and would refuse more with a generic error: say so first.
        let files=action_files(&request.action);
        ensure!(files<=attachment_limit,"{}",zuse_protocol::cloud_assets::too_many_message(attachment_limit));
        scoped(&auth,&account,organization.as_deref())?;
        let query=if name==methods::CLOUD_TASK_COMMAND {submit_query(&p)} else {Vec::new()};
        command_id=Some(request.command_id.clone());
        let attempt_failed=|command:&str,attempt:&'static str,error:&anyhow::Error|{
            tracing::warn!(workspace=%workspace,chat=?chat,method=name,command_id=%command,attempt,reason=%super::failure_log::reason(error),error=%format!("{error:#}"),"cloud task command not admitted");
        };
        let mut result=api.request_scoped(&token,&["v1","cloud","workspaces",&workspace,"task-commands"],Some(serde_json::to_value(&request)?),organization.as_deref(),&query).await;
        if let Err(error)=&result {attempt_failed(&request.command_id,"first",error);}
        let retry_started = tokio::time::Instant::now();
        while retry_starting_steer(&request.action, result.as_ref().err().and_then(|e| e.downcast_ref::<super::CloudHttpFailure>()).and_then(|super::CloudHttpFailure(_, code)| code.as_deref()), retry_started.elapsed()) {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            scoped(&auth,&account,organization.as_deref())?;
            result=api.request_scoped(&token,&["v1","cloud","workspaces",&workspace,"task-commands"],Some(serde_json::to_value(&request)?),organization.as_deref(),&query).await;
            if let Err(error)=&result {attempt_failed(&request.command_id,"steer-wait",error);}
        }
        // The row changed since the app read it (edited, or claimed and put
        // back): read its current revision and send once more, under an id
        // derived from the first. The user never sees a stale revision.
        if name!=methods::CLOUD_TASK_COMMAND && follows_current_revision(name,&p) && stale_revision(&result) {
            scoped(&auth,&account,organization.as_deref())?;
            let page=queue(&api,&auth,&account,organization.as_deref(),&workspace,&request.session_id).await?;
            match current_revision(&page,&p) {
                None=>if let Some(reply)=gone(name,&p,&page) {return Ok(Some(reply));},
                Some(revision) if p["revision"].as_i64()!=Some(revision)=>{
                    tracing::info!(workspace=%workspace,chat=?chat,method=name,command_id=%request.command_id,revision,"queued row changed; sending at its current revision");
                    p["revision"]=json!(revision);
                    p["cloudCommandId"]=json!(refreshed_command_id(&request.command_id));
                    request=normalize(name,&p)?;
                    command_id=Some(request.command_id.clone());
                    scoped(&auth,&account,organization.as_deref())?;
                    result=api.request_scoped(&token,&["v1","cloud","workspaces",&workspace,"task-commands"],Some(serde_json::to_value(&request)?),organization.as_deref(),&query).await;
                    if let Err(error)=&result {attempt_failed(&request.command_id,"current-revision",error);}
                }
                Some(_)=>{}
            }
        }
        // The exact typed body/ID is retained by this owned operation. A lost HTTP
        // response never becomes a different command or an opaque guest RPC.
        let refused=result.as_ref().err().and_then(|error|error.downcast_ref::<super::CloudHttpFailure>()).and_then(|super::CloudHttpFailure(_,code)|refused_reply(name,&p,code.as_deref()?,before.as_ref()));
        if let Some(reply)=refused {
            return Ok(Some(RpcReply::Stream(futures::stream::once(async move{json!({"id":id,"ok":reply})}).boxed())));
        }
        let result=match result {Ok(value)=>value,Err(original) if original.downcast_ref::<super::TaskRejection>().is_some()||original.downcast_ref::<super::unknown_outcome::UnknownOutcome>().is_some()=>return Err(original),Err(original)=>{
            scoped(&auth,&account,organization.as_deref())?;
            match api.request_scoped(&token,&["v1","cloud","workspaces",&workspace,"task-commands"],Some(serde_json::to_value(&request)?),organization.as_deref(),&query).await{
                Ok(value)=>value,Err(retry)=>{attempt_failed(&request.command_id,"retry",&retry);return Err(original)},
            }
        }};
        scoped(&auth,&account,organization.as_deref())?;
        ensure!(result["durablyAdmitted"]==true&&result["commandId"]==request.command_id,"The cloud action did not return its durable admission identity. Check its original action before retrying.");
        let attachment=passive_attachment(&auth,&account,organization.as_deref(),&workspace,&request,&result)?;
        let mut response=local_reply(name,&p,result,before.as_ref())?;
        if let Some(attachment)=attachment {response["passiveAttachment"]=attachment;}
        Ok(Some(RpcReply::Stream(futures::stream::once(async move{json!({"id":id,"ok":response})}).boxed())))
    }.await;
    // Files staged for this computer are forgotten once another account or
    // workspace is selected, and only then: any other failed call (a thumbnail
    // that can't be read, a refused command) says nothing about an upload
    // still on its way.
    let (api, auth, account, organization, workspace) = cleanup;
    if run.is_err() && scoped(&auth, &account, organization.as_deref()).is_err() {
        api.task_commands
            .uploads
            .revoke(&account, organization.as_deref(), &workspace);
    }
    run.map_err(|error| {
        // The real cause is logged here, where it is still known; the app
        // gets a sentence that names the same reason.
        let reason = super::failure_log::reason(&error);
        tracing::warn!(
            workspace = %logged_workspace,
            chat = ?chat,
            method = name,
            command_id = ?command_id,
            reason = %reason,
            error = %format!("{error:#}"),
            "cloud task command failed"
        );
        if let Some(rejection) = error.downcast_ref::<super::TaskRejection>() {
            rejection.rpc()
        } else if let Some(unknown) = error.downcast_ref::<super::unknown_outcome::UnknownOutcome>()
        {
            unknown.rpc()
        } else if super::task_command_not_admitted(&error) {
            // The server was not reached, or failed before answering (a
            // deploy, a restart): nothing new was admitted under this command
            // id, and admission is idempotent by it. The app sends the same
            // request again instead of showing a final failure.
            RpcError::Capability(zuse_protocol::cloud_task_commands::TASK_UNREACHABLE.into())
        } else {
            let description = error.to_string();
            let code = error
                .downcast_ref::<super::CloudHttpFailure>()
                .and_then(|super::CloudHttpFailure(_, code)| code.as_deref())
                .unwrap_or(&description);
            RpcError::Failed(action_failure_message(code, &reason))
        }
    })
}

fn retry_starting_steer(
    action: &wire::Action,
    code: Option<&str>,
    elapsed: std::time::Duration,
) -> bool {
    matches!(action, wire::Action::SteerNow { .. })
        && code == Some("cloud_task_steer_turn_required")
        && elapsed < std::time::Duration::from_secs(10)
}

/// The sentence for a failed cloud action. `error` is the server's code (or
/// the error text when it gave none); `reason` is the stable reason the
/// sentence always ends with, so a shown or copied failure says what failed.
pub(super) fn action_failure_message(error: &str, reason: &str) -> String {
    let with_reason = |message: &str| {
        if reason.is_empty() || message.contains(reason) {
            message.to_owned()
        } else {
            format!("{message} ({reason})")
        }
    };
    if error.contains(zuse_protocol::workspace_account::WORKSPACE_PLAN_REQUIRED) {
        return with_reason(
            "This workspace needs a paid plan. Open Settings → Billing to upgrade.",
        );
    }
    for (code, message) in [
        (
            "cloud_task_steer_turn_required",
            "The turn is still starting. Your message is queued; try Steer again shortly.",
        ),
        (
            "cloud_task_steer_turn_changed",
            "The running turn changed. Your message is queued; review it and try Steer again.",
        ),
        (
            "cloud_task_queue_author_review_required",
            "Edit and save this queued message before sending it as yourself.",
        ),
        (
            "cloud_task_active_selection_unavailable",
            "The running turn’s agent settings are unavailable. Your message is queued; reconnect and retry.",
        ),
        (
            "cloud_task_steer_harness_changed",
            "This message uses a different agent. Let it run next, or use Send now to switch agents.",
        ),
        (
            "cloud_task_steer_selection_changed",
            "This queued message uses different agent settings. It is still queued. Click Steer to use the running turn’s model, or let it run afterward.",
        ),
    ] {
        if error.contains(code) {
            return with_reason(message);
        }
    }
    if error.contains("cannot save the selected agent") {
        with_reason(error)
    } else if human_sentence(reason) {
        // The cause already reads as a sentence: show it as it is, never
        // wrapped in a second, generic one.
        reason.to_owned()
    } else {
        with_reason("The cloud didn't take that change. Check the queue, then try again.")
    }
}

/// Whether a failure's reason is a sentence for people (it ends like one)
/// rather than a code such as `http 503 workspace_gateway_reconnecting`.
fn human_sentence(reason: &str) -> bool {
    let reason = reason.trim();
    reason.contains(' ') && reason.ends_with(['.', '!', '?'])
}

/// Read-only projection of a durable initial admission, visibly distinct from
/// the guest's transcript format/cursor and never an execution authority.
/// An API-registered empty conversation is a local presentation, never a guest checkpoint.
pub(super) fn registered_head(
    workspace: &Workspace,
    session_id: &str,
    session: &Value,
) -> Result<zuse_model::cloud::Head> {
    ensure!(
        session["sessionId"].as_str() == Some(session_id)
            && session["threadId"].as_str() == Some(workspace.chat_id.as_str()),
        "Cloud conversation scope changed."
    );
    let mut value = session
        .get("chat")
        .cloned()
        .unwrap_or_else(|| session.clone());
    value["id"] = json!(session_id);
    value["threadId"] = json!(workspace.chat_id);
    value["deviceId"] = json!(format!("cloud:{}", workspace.workspace_id));
    value["cwd"] = json!(".");
    value["archived"] = json!(false);
    ensure!(
        value["config"].is_object(),
        "Cloud conversation configuration is unavailable."
    );
    let chat: zuse_protocol::Chat = serde_json::from_value(value)?;
    let rows = Vec::new();
    Ok(zuse_model::cloud::Head {
        slack_results: Default::default(),
        agent_usage: None,
        schema_version: 1,
        payload_format: "zuse-cloud-admission-v1".into(),
        workspace_id: workspace.workspace_id.clone(),
        session_id: session_id.into(),
        runtime_generation: 0,
        cursor: zuse_model::cloud::Cursor {
            epoch: format!("admission-session:{session_id}"),
            version: 0,
        },
        chat: chat.clone(),
        conversations: vec![chat],
        transcript: zuse_model::TranscriptUpdate {
            frame: zuse_model::TranscriptFrame::Reset {
                reset: rows.clone().into(),
            },
            context_usage: None,
            thread_goal: None,
            replay_baseline: Some(zuse_model::TranscriptBaseline::capture(&rows)),
            rejected_sends: Vec::new(),
        },
        queue: json!([]),
        queue_paused: session["queuePaused"].as_bool().unwrap_or(false),
        older_message_sequence: None,
    })
}

pub(super) fn admission_head(
    workspace: &Workspace,
    intent: &Value,
    at: i64,
    queue_paused: bool,
) -> Result<zuse_model::cloud::Head> {
    let time = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at)
        .ok_or_else(|| anyhow::anyhow!("Invalid cloud admission timestamp."))?;
    let harness = if intent["agent"] == "claude" {
        json!("claude-code")
    } else {
        intent["agent"].clone()
    };
    let sandbox = match intent["runtimeMode"].as_str() {
        Some("full-access") => "danger-full-access",
        Some("auto") => "auto",
        _ => "workspace-write",
    };
    let chat: zuse_protocol::Chat = serde_json::from_value(
        json!({"id":workspace.initial_session_id,"deviceId":format!("cloud:{}",workspace.workspace_id),"title":intent["title"],"archived":workspace.archived(),"cwd":".","branch":workspace.branch,"checkoutId":null,"config":{"harness":harness,"model":intent["model"],"reasoning":intent["reasoning"],"modelOptions":intent.get("modelOptions").cloned().unwrap_or(json!({})),"sandbox":sandbox},"lastMessagePreview":intent["firstMessage"],"lastMessageAt":time,"createdAt":time,"threadId":workspace.chat_id}),
    )?;
    let assets: Vec<Asset> =
        serde_json::from_value(intent.get("attachments").cloned().unwrap_or(json!([])))?;
    let refs = assets.iter().map(asset_ref).collect::<Result<Vec<_>>>()?;
    let text = zuse_protocol::message_attachments::with_attachments(
        intent["firstMessage"].as_str().unwrap_or_default(),
        &refs,
    );
    let rows = vec![zuse_model::SessionMessageEntry {
        id: intent["turnId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .unwrap_or(&workspace.initial_session_id)
            .to_owned(),
        role: zuse_model::MessageRole::User,
        parts: vec![zuse_model::MessagePart::Text {
            id: "admission-text".into(),
            text,
        }],
        created_at: at,
        device_id: chat.device_id.clone(),
        status: None,
        continuation_of: None,
        duration_ms: None,
    }];
    Ok(zuse_model::cloud::Head {
        slack_results: Default::default(),
        agent_usage: None,
        schema_version: 1,
        payload_format: "zuse-cloud-admission-v1".into(),
        workspace_id: workspace.workspace_id.clone(),
        session_id: workspace.initial_session_id.clone(),
        runtime_generation: 0,
        cursor: zuse_model::cloud::Cursor {
            epoch: format!(
                "admission:{}",
                intent["commandId"]
                    .as_str()
                    .unwrap_or(&workspace.workspace_id)
            ),
            version: 0,
        },
        chat: chat.clone(),
        conversations: vec![chat],
        transcript: zuse_model::TranscriptUpdate {
            frame: zuse_model::TranscriptFrame::Reset {
                reset: rows.clone().into(),
            },
            context_usage: None,
            thread_goal: None,
            replay_baseline: Some(zuse_model::TranscriptBaseline::capture(&rows)),
            rejected_sends: Vec::new(),
        },
        queue: json!([]),
        queue_paused,
        older_message_sequence: None,
    })
}

#[cfg(test)]
mod tests;
