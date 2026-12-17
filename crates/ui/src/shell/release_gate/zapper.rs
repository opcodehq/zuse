//! Flow 1: New Zapper → Runs on Cloud → project → Create.
use super::*;

pub(super) fn new_zapper_on_cloud(gate: &mut Gate) -> Result<(), String> {
    let shell = gate.shell.clone();
    let state = gate.state.clone();
    shell.update(gate.cx, |shell, cx| shell.open_new_zapper(cx));
    gate.tick();
    let id = gate.wait("New Zapper opens", Duration::from_secs(10), |gate| {
        gate.cx
            .update(|_, cx| shell.read(cx).gate_zapper_draft_id())
            .ok_or_else(|| gate.ui_state())
    })?;
    let suffix = &id[..8];
    shell.update(gate.cx, |shell, cx| {
        shell.gate_fill_zapper(
            &format!("Release gate {suffix}"),
            "Release gate check. Introduce yourself in one short sentence, then stop. Do not start any work.",
            cx,
        );
        shell.gate_zapper_runs_on_cloud(cx);
    });
    // Runs on → Cloud loads the account's Cloud agents and projects.
    gate.wait(
        "Runs on Cloud loads the Cloud projects and agents",
        Duration::from_secs(60),
        |gate| {
            let picker = gate.cloud_picker();
            let listed = gate
                .cx
                .update(|_, cx| state.read(cx).cloud_sidebar_projects(cx))
                .iter()
                .any(|project| project["projectId"] == PROJECT);
            if picker.loaded && listed && !picker.models.is_empty() {
                Ok(())
            } else {
                Err(format!(
                    "project listed: {listed}; picker: {}",
                    picker.brief()
                ))
            }
        },
    )?;
    let picked = shell.update(gate.cx, |shell, cx| shell.gate_zapper_project(PROJECT, cx));
    if let Err(seen) = picked {
        return Err(gate.failure("the Cloud project menu lists the staging project", &seen));
    }
    gate.tick();
    let page = gate.cx.update(|_, cx| shell.read(cx).gate_zapper_page(cx));
    gate.note(format!("New Zapper: {page}"));

    // Today's bug: the form asked to "Connect Claude" while Claude was
    // connected. What Create would launch on must be a connected agent.
    let launch = gate
        .cx
        .update(|_, cx| shell.read(cx).gate_zapper_launch(cx));
    let picker = gate.cloud_picker();
    gate.expect(
        "the coordinator launches on a connected agent (no \"Connect …\" refusal)",
        launch.is_ok(),
        format!(
            "launch: {launch:?}; usable offers {:?}; connect required {:?}",
            picker.usable, picker.connect_required
        ),
    )?;
    gate.note(format!(
        "coordinator launches on {}",
        launch.unwrap_or_default()
    ));

    let toasts_before = gate.toasts.len();
    shell.update(gate.cx, |shell, cx| shell.gate_create_zapper(cx));
    gate.tick();
    let created = gate.wait("Create Zapper finishes", Duration::from_secs(180), |gate| {
        let (pending, page) = gate.cx.update(|_, cx| {
            let shell = shell.read(cx);
            (shell.gate_zapper_pending(), shell.gate_zapper_page(cx))
        });
        let exists = gate.cx.update(|_, cx| {
            let state = state.read(cx);
            state.zappers.iter().any(|z| z.id == id)
                && state.cloud_zapper_workspaces.contains_key(&id)
        });
        if exists {
            return Ok(true);
        }
        if !pending && gate.toasts.len() > toasts_before {
            return Ok(false);
        }
        Err(format!("New Zapper: {page}"))
    })?;
    // A refused Create leaves the form open with an error toast (today:
    // "bad params: Select a cloud computer").
    if created {
        return verify_and_delete(gate, &id);
    }
    let page = gate.cx.update(|_, cx| shell.read(cx).gate_zapper_page(cx));
    let failure = gate.failure(
        "Create makes the cloud Zapper",
        &format!("error toast {:?}; New Zapper: {page}", gate.toasts.last()),
    );
    // The computer may exist even though Create failed: remove it.
    let mut params = gate.scope();
    params["zapperId"] = json!(id);
    let removed = gate.engine_call(zuse_protocol::methods::CLOUD_ZAPPER_COMPUTER_DELETE, params);
    gate.note(format!("cleanup of the Zapper's computer: {removed:?}"));
    Err(failure)
}

/// The Zapper exists: its computer comes up, its coordinator replies, then
/// it is deleted (always, so staging never keeps a gate computer).
fn verify_and_delete(gate: &mut Gate, id: &str) -> Result<(), String> {
    let checked = verify(gate, id);
    let deleted = delete(gate, id);
    checked.and(deleted)
}

fn verify(gate: &mut Gate, id: &str) -> Result<(), String> {
    let shell = gate.shell.clone();
    let state = gate.state.clone();
    let workspace = gate
        .cx
        .update(|_, cx| state.read(cx).cloud_zapper_workspaces.get(id).cloned())
        .unwrap_or_default();
    gate.note(format!("Zapper {id} on computer {workspace}"));
    gate.wait(
        "the Zapper's computer comes up",
        Duration::from_secs(420),
        |gate| {
            gate.cx.update(|_, cx| {
                let state = state.read(cx);
                match state.cloud_zapper_computer_status(id) {
                    Some(zuse_protocol::zappers::ComputerStatus::Running) => Ok(()),
                    status => Err(format!(
                        "computer status {status:?}, row {}",
                        state
                            .cloud_zapper_computers
                            .get(id)
                            .map(|row| row["state"].to_string())
                            .unwrap_or_else(|| "missing".into())
                    )),
                }
            })
        },
    )?;
    let coordinator = gate.cx.update(|_, cx| {
        state
            .read(cx)
            .zappers
            .iter()
            .find(|z| z.id == id)
            .map(|z| z.coordinator_chat_id.clone())
    });
    gate.note(format!("coordinator chat {coordinator:?}"));
    let reply = gate.wait(
        "the coordinator replies in its chat",
        Duration::from_secs(420),
        |gate| {
            // Read the conversation in front through the shell's own
            // resolver, so this holds wherever the Zapper's conversation is
            // hosted (a cloud Zapper now opens as its computer's chat).
            gate.cx.update(|_, cx| {
                let shell = shell.read(cx);
                let state = shell.conversation_state(cx);
                let state = state.read(cx);
                let reply = state
                    .transcript
                    .iter()
                    .filter(|entry| entry.role == zuse_model::MessageRole::Assistant)
                    .flat_map(|entry| entry.parts.iter())
                    .find_map(|part| match part {
                        zuse_model::MessagePart::Text { text, .. } if !text.trim().is_empty() => {
                            Some(text.trim().to_string())
                        }
                        _ => None,
                    });
                match reply {
                    Some(reply) if state.selected_chat_is_zapper_coordinator() => Ok(reply),
                    _ => Err(format!(
                        "chat {:?} (Zapper {}), {} entries, route {:?}",
                        state.selected_chat,
                        state.selected_chat_is_zapper_coordinator(),
                        state.transcript.len(),
                        shell.route
                    )),
                }
            })
        },
    )?;
    gate.note(format!(
        "coordinator said: {}",
        reply.chars().take(160).collect::<String>()
    ));
    Ok(())
}

fn delete(gate: &mut Gate, id: &str) -> Result<(), String> {
    let shell = gate.shell.clone();
    let state = gate.state.clone();
    gate.wait(
        "no Zapper command is in flight",
        Duration::from_secs(60),
        |gate| {
            if gate.cx.update(|_, cx| shell.read(cx).gate_zapper_pending()) {
                Err("a Zapper command is in flight".into())
            } else {
                Ok(())
            }
        },
    )?;
    let started = shell.update(gate.cx, |shell, cx| shell.gate_delete_zapper(id, cx));
    gate.expect(
        "Delete Zapper starts",
        started,
        "the Zapper is not listed".into(),
    )?;
    gate.wait(
        "Delete Zapper removes it",
        Duration::from_secs(120),
        |gate| {
            gate.cx.update(|_, cx| {
                let state = state.read(cx);
                if state.zappers.iter().any(|z| z.id == id) {
                    Err("the Zapper is still listed".into())
                } else {
                    Ok(())
                }
            })
        },
    )
}
