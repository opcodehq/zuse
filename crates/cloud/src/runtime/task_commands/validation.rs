use super::*;
use std::path::{Component, Path};
pub(in crate::runtime) fn id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-:.".contains(&b))
}
pub(super) fn relative(value: &str) -> bool {
    value.len() <= 4096
        && !value.contains('\\')
        && !value.contains('\0')
        && !Path::new(value).is_absolute()
        && Path::new(value)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}
pub(in crate::runtime) fn input(input: &wire::Input) -> Result<(), ApiError> {
    if input.text.len() > wire::MAX_TEXT_BYTES
        || input.attachments.len() + input.computer_files.len()
            > zuse_protocol::cloud_assets::MAX_ASSETS
        || !computer_files(&input.computer_files)
        || input.file_refs.len() > 64
        || input.skill_refs.len() > 64
        || input.annotations.len() > 64
        || input.file_refs.iter().any(|v| !relative(v))
        || input
            .skill_refs
            .iter()
            .any(|v| v.is_empty() || v.len() > 4096)
        || input.annotations.iter().any(|v| v.len() > 16384)
        || (input.text.trim().is_empty()
            && input.attachments.is_empty()
            && input.computer_files.is_empty()
            && input.file_refs.is_empty()
            && input.skill_refs.is_empty())
    {
        return Err(ApiError::bad_request("cloud_task_input_invalid"));
    }
    if input.run_selection.as_ref().is_some_and(|s| {
        s.model.is_empty()
            || s.model.len() > 512
            || s.model.chars().any(char::is_control)
            || s.model_options.len() > 64
    }) {
        return Err(ApiError::bad_request("cloud_task_queue_selection_invalid"));
    }
    if let Some(selection) = input.run_selection.as_ref()
        && let Some(payer) = selection.payer.as_ref()
    {
        use zuse_protocol::cloud_launch::{Billing, Payer};
        let valid_payer = match (Billing::of(selection.harness, &selection.model), payer) {
            (Some(Billing::Credits), Payer::Credits) => true,
            (Some(Billing::Agent { .. }), Payer::Connection { connection_id }) => id(connection_id),
            _ => false,
        };
        if !valid_payer {
            return Err(ApiError::bad_request("cloud_task_payer_mismatch"));
        }
    }
    if input.attachments.iter().any(|a| {
        !id(&a.asset_id)
            || a.size_bytes > zuse_protocol::cloud_assets::MAX_BYTES
            || !zuse_protocol::cloud_assets::supported_mime(&a.mime_type)
            || a.original_name.len() > 512
            || a.sha256.len() > 128
    }) {
        return Err(ApiError::bad_request("cloud_task_asset_invalid"));
    }
    if !held_within_total(&input.attachments) {
        return Err(ApiError::bad_request("cloud_task_assets_too_large"));
    }
    Ok(())
}
/// A message's server-held files fit
/// [`zuse_protocol::cloud_assets::MAX_MESSAGE_BYTES`] together.
pub(super) fn held_within_total(assets: &[zuse_protocol::cloud_assets::Asset]) -> bool {
    held_bytes(assets) <= zuse_protocol::cloud_assets::MAX_MESSAGE_BYTES
}
pub(super) fn held_bytes(assets: &[zuse_protocol::cloud_assets::Asset]) -> usize {
    assets
        .iter()
        .fold(0usize, |sum, a| sum.saturating_add(a.size_bytes))
}
/// Whether a request's message carries a source label, which only the
/// server's own Slack intake may set.
pub(super) fn carries_source(request: &wire::Request) -> bool {
    match &request.action {
        wire::Action::Queue { input, .. } | wire::Action::Edit { input, .. } => {
            input.source.is_some()
        }
        _ => false,
    }
}
pub(super) fn request(request: &wire::Request) -> Result<(), ApiError> {
    if !id(&request.command_id) || !id(&request.session_id) {
        return Err(ApiError::bad_request("cloud_task_command_identity_invalid"));
    }
    if serde_json::to_vec(request).map_or(true, |v| v.len() > 196_608) {
        return Err(ApiError::bad_request("cloud_task_command_too_large"));
    }
    match &request.action {
        wire::Action::CreateSession { title } => {
            if title
                .as_ref()
                .is_some_and(|v| v.len() > 512 || v.chars().any(char::is_control))
            {
                return Err(ApiError::bad_request("cloud_task_session_title_invalid"));
            }
        }
        wire::Action::PauseQueue { .. } => {}
        wire::Action::ReviewUnknown {
            interrupted_command_id,
        } => {
            if !id(interrupted_command_id) {
                return Err(ApiError::bad_request("cloud_task_command_identity_invalid"));
            }
        }
        wire::Action::Retry { message_id } | wire::Action::Dismiss { message_id } => {
            if !id(message_id) {
                return Err(ApiError::bad_request("cloud_task_command_identity_invalid"));
            }
        }
        wire::Action::Queue {
            queue_id,
            message_id,
            input: body,
            ..
        } => {
            if !id(queue_id) || !id(message_id) {
                return Err(ApiError::bad_request("cloud_task_queue_identity_invalid"));
            }
            input(body)?;
        }
        wire::Action::Edit {
            queue_id,
            revision,
            input: body,
            ..
        } => {
            if !id(queue_id) || *revision < 1 {
                return Err(ApiError::bad_request("cloud_task_queue_revision_invalid"));
            }
            input(body)?;
        }
        wire::Action::Delete {
            queue_id, revision, ..
        }
        | wire::Action::Move {
            queue_id, revision, ..
        }
        | wire::Action::SendNow { queue_id, revision }
        | wire::Action::SteerNow {
            queue_id, revision, ..
        }
        | wire::Action::BeginEdit {
            queue_id, revision, ..
        } => {
            if !id(queue_id) || *revision < 1 {
                return Err(ApiError::bad_request("cloud_task_queue_revision_invalid"));
            }
        }
        wire::Action::RenewEdit { queue_id, lease_id }
        | wire::Action::CancelEdit { queue_id, lease_id } => {
            if !id(queue_id) || !id(lease_id) {
                return Err(ApiError::bad_request("cloud_task_queue_lease_invalid"));
            }
        }
        wire::Action::Submit {
            message_id,
            payload,
            attachments,
            ..
        } => {
            if !id(message_id) || attachments.len() > zuse_protocol::cloud_assets::MAX_ASSETS {
                return Err(ApiError::bad_request("cloud_task_message_invalid"));
            }
            if !held_within_total(attachments) {
                return Err(ApiError::bad_request("cloud_task_assets_too_large"));
            }
            if let zuse_protocol::session_commands::SessionCommandPayload::Run {
                request,
                message_id: inner,
            } = payload
            {
                if inner != message_id
                    || request.prompt.len() > wire::MAX_TEXT_BYTES
                    || !relative(&request.cwd)
                    || request.resume.is_some()
                    || request.worktree.is_some()
                    || request.mcp.is_some()
                    || !computer_files(&request.attachments)
                {
                    return Err(ApiError::bad_request("cloud_task_runtime_binding_required"));
                }
                if attachments.len() + request.attachments.len()
                    > zuse_protocol::cloud_assets::MAX_ASSETS
                {
                    return Err(ApiError::bad_request("cloud_task_message_invalid"));
                }
            }
        }
    }
    // A message, and an answer to a question: a computer that slept while a
    // turn waited for its answer keeps that turn, and the answer resumes it.
    let can_wake = matches!(
        &request.action,
        wire::Action::Submit {
            payload: zuse_protocol::session_commands::SessionCommandPayload::Run { .. }
                | zuse_protocol::session_commands::SessionCommandPayload::RespondInput { .. },
            ..
        } | wire::Action::Queue { .. }
            | wire::Action::SendNow { .. }
            | wire::Action::Retry { .. }
    );
    if !can_wake && request.wake != wire::WakePolicy::PreserveSleep {
        return Err(ApiError::bad_request("cloud_task_control_cannot_wake"));
    }
    Ok(())
}

/// Files a run or queued message carries are paths already uploaded to the
/// computer (the server never sees their bytes); the computer checks they are
/// its uploads.
fn computer_files(paths: &[String]) -> bool {
    paths.len() <= zuse_protocol::cloud_assets::MAX_ASSETS
        && paths.iter().all(|path| {
            path.starts_with('/')
                && path.len() <= 1024
                && !path.chars().any(char::is_control)
                && !path.split('/').any(|part| part == "..")
        })
}

#[cfg(test)]
mod computer_file_tests {
    #[test]
    fn a_run_may_carry_computer_upload_paths_but_nothing_else() {
        assert!(super::computer_files(&[]));
        assert!(super::computer_files(&[
            "/home/zuse/.zuse-data/uploads/a/shot.png".into()
        ]));
        assert!(!super::computer_files(&["relative.png".into()]));
        assert!(!super::computer_files(&[
            "/home/zuse/../../etc/passwd".into()
        ]));
        assert!(super::computer_files(&vec!["/u/a".to_owned(); 20]));
        assert!(!super::computer_files(&vec!["/u/a".to_owned(); 21]));
    }
}

#[cfg(test)]
mod wake_tests {
    use super::*;
    use zuse_protocol::session_commands::SessionCommandPayload as Payload;

    fn submit(payload: Payload) -> wire::Request {
        wire::Request {
            command_id: "cmd_1".into(),
            session_id: "chat_1".into(),
            action: wire::Action::Submit {
                message_id: "msg_1".into(),
                payload,
                attachments: vec![],
                based_on: None,
            },
            wake: wire::WakePolicy::ExplicitResume,
        }
    }

    #[test]
    fn an_answer_wakes_a_sleeping_computer_but_a_stop_never_does() {
        let answer = submit(Payload::RespondInput {
            request_id: "question_1".into(),
            answers: vec![],
        });
        assert!(request(&answer).is_ok());
        let stop = submit(Payload::Interrupt {});
        assert_eq!(
            request(&stop).unwrap_err().code,
            "cloud_task_control_cannot_wake"
        );
    }
}
