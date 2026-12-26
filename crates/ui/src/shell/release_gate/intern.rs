//! Flow 1: New Intern → Runs on Cloud → project → Create.
use super::*;

pub(super) fn new_intern_on_cloud(gate: &mut Gate) -> Result<(), String> {
    let id = create(
        gate,
        "Release gate check. Introduce yourself in one short sentence, then stop. Do not start any work.",
    )?;
    verify_and_delete(gate, &id)
}

/// New Intern → Runs on Cloud → the staging project → Create, with
/// `purpose`: the clicks of flow 1 up to Create finishing. Returns the
/// Intern's id; a refused Create cleans up and fails.
pub(super) fn create(gate: &mut Gate, purpose: &str) -> Result<String, String> {
    create_in(gate, purpose, &target().project)
}

/// [`create`] on the Cloud project `project` of the workspace in front.
pub(super) fn create_in(gate: &mut Gate, purpose: &str, project: &str) -> Result<String, String> {
    let shell = gate.shell.clone();
    let state = gate.state.clone();
    shell.update(gate.cx, |shell, cx| shell.open_new_intern(cx));
    gate.tick();
    let id = gate.wait("New Intern opens", Duration::from_secs(10), |gate| {
        gate.cx
            .update(|_, cx| shell.read(cx).gate_intern_draft_id())
            .ok_or_else(|| gate.ui_state())
    })?;
    let suffix = &id[..8];
    shell.update(gate.cx, |shell, cx| {
        shell.gate_fill_intern(&format!("Release gate {suffix}"), purpose, cx);
        shell.gate_intern_runs_on_cloud(cx);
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
                .any(|row| row["projectId"] == project);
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
    let picked = shell.update(gate.cx, |shell, cx| shell.gate_intern_project(project, cx));
    if let Err(seen) = picked {
        return Err(gate.failure("the Cloud project menu lists the staging project", &seen));
    }
    gate.tick();
    let page = gate.cx.update(|_, cx| shell.read(cx).gate_intern_page(cx));
    gate.note(format!("New Intern: {page}"));

    // Today's bug: the form asked to "Connect Claude" while Claude was
    // connected. What Create would launch on must be a connected agent.
    let mut launch = gate
        .cx
        .update(|_, cx| shell.read(cx).gate_intern_launch(cx));
    let picker = gate.cloud_picker();
    // A workspace that pays only with credits asks for a credit model, and
    // the form has no model picker: a person chooses one in Settings →
    // Default model, then comes back to Create.
    if let Err(refusal) = &launch
        && refusal.contains("Choose a credit model")
    {
        let refusal = refusal.clone();
        let credit = choose_credit_default(gate, &picker.models)?;
        gate.note(format!(
            "New Intern refused ({refusal:?}) with no model picker on the form; \
             chose {credit} in Settings → Default model"
        ));
        launch = gate
            .cx
            .update(|_, cx| shell.read(cx).gate_intern_launch(cx));
    }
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
    shell.update(gate.cx, |shell, cx| shell.gate_create_intern(cx));
    gate.tick();
    let created = gate.wait("Create Intern finishes", Duration::from_secs(180), |gate| {
        let (pending, page, open, refused) = gate.cx.update(|_, cx| {
            let shell = shell.read(cx);
            (
                shell.gate_intern_pending(),
                shell.gate_intern_page(cx),
                shell.gate_intern_draft_id().is_some(),
                shell.gate_intern_refused(),
            )
        });
        let exists = gate.cx.update(|_, cx| {
            let state = state.read(cx);
            state.interns.iter().any(|z| z.id == id)
                && state.cloud_intern_workspaces.contains_key(&id)
        });
        if exists && !open {
            return Ok(true);
        }
        if !pending && (refused.is_some() || gate.toasts.len() > toasts_before) {
            return Ok(false);
        }
        Err(format!("New Intern: {page}"))
    })?;
    // A refused Create leaves the form open with the reason in it, or in a
    // toast when it was refused before it was sent.
    if created {
        return Ok(id);
    }
    let page = gate.cx.update(|_, cx| shell.read(cx).gate_intern_page(cx));
    let refused = gate.cx.update(|_, cx| shell.read(cx).gate_intern_refused());
    let failure = gate.failure(
        "Create makes the cloud Intern",
        &format!(
            "refused {refused:?}; error toast {:?}; New Intern: {page}",
            gate.toasts.last()
        ),
    );
    // The computer may exist even though Create failed: remove it.
    let mut params = gate.scope();
    params["internId"] = json!(id);
    let removed = gate.engine_call(zuse_protocol::methods::CLOUD_INTERN_COMPUTER_DELETE, params);
    gate.note(format!("cleanup of the Intern's computer: {removed:?}"));
    Err(failure)
}

/// The Intern exists: its computer comes up, its coordinator replies, then
/// it is deleted (always, so staging never keeps a gate computer).
pub(super) fn verify_and_delete(gate: &mut Gate, id: &str) -> Result<(), String> {
    let checked = verify(gate, id);
    let deleted = delete(gate, id);
    checked.and(deleted)
}

fn verify(gate: &mut Gate, id: &str) -> Result<(), String> {
    let state = gate.state.clone();
    computer_comes_up(gate, id)?;
    let coordinator = gate.cx.update(|_, cx| {
        state
            .read(cx)
            .interns
            .iter()
            .find(|z| z.id == id)
            .map(|z| z.coordinator_chat_id.clone())
    });
    gate.note(format!("coordinator chat {coordinator:?}"));
    // Read through the shell's own resolver for the conversation in front,
    // so this holds wherever the Intern's conversation is hosted.
    let reply = gate.wait(
        "the coordinator replies in its chat",
        Duration::from_secs(420),
        |gate| {
            let screen = gate.screen();
            match screen.assistant.first() {
                Some(reply) if screen.intern => Ok(reply.clone()),
                _ => Err(screen.brief()),
            }
        },
    )?;
    gate.note(format!(
        "coordinator said: {}",
        reply.chars().take(160).collect::<String>()
    ));
    Ok(())
}

/// The Intern's computer reaches Running.
pub(super) fn computer_comes_up(gate: &mut Gate, id: &str) -> Result<(), String> {
    let state = gate.state.clone();
    let workspace = gate
        .cx
        .update(|_, cx| state.read(cx).cloud_intern_workspaces.get(id).cloned())
        .unwrap_or_default();
    gate.note(format!("Intern {id} on computer {workspace}"));
    gate.wait(
        "the Intern's computer comes up",
        Duration::from_secs(420),
        |gate| {
            gate.cx.update(|_, cx| {
                let state = state.read(cx);
                match state.cloud_intern_computer_status(id) {
                    Some(zuse_protocol::interns::ComputerStatus::Running) => Ok(()),
                    status => Err(format!(
                        "computer status {status:?}, row {}",
                        state
                            .cloud_intern_computers
                            .get(id)
                            .map(|row| row["state"].to_string())
                            .unwrap_or_else(|| "missing".into())
                    )),
                }
            })
        },
    )?;
    Ok(())
}

pub(super) fn delete(gate: &mut Gate, id: &str) -> Result<(), String> {
    let shell = gate.shell.clone();
    let state = gate.state.clone();
    gate.wait(
        "no Intern command is in flight",
        Duration::from_secs(60),
        |gate| {
            if gate.cx.update(|_, cx| shell.read(cx).gate_intern_pending()) {
                Err("an Intern command is in flight".into())
            } else {
                Ok(())
            }
        },
    )?;
    let started = shell.update(gate.cx, |shell, cx| shell.gate_delete_intern(id, cx));
    gate.expect(
        "Delete Intern starts",
        started,
        "the Intern is not listed".into(),
    )?;
    gate.wait(
        "Delete Intern removes it",
        Duration::from_secs(120),
        |gate| {
            gate.cx.update(|_, cx| {
                let state = state.read(cx);
                if state.interns.iter().any(|z| z.id == id) {
                    Err("the Intern is still listed".into())
                } else {
                    Ok(())
                }
            })
        },
    )
}

/// Credit models good enough for these flows at a hundredth of the price of
/// the largest ones: an Intern's turn sends over 20,000 tokens.
pub(super) const CHEAP_CREDIT_MODELS: [&str; 2] = ["managed/gpt-6-luna", "managed/glm-5.3-flash"];

/// Settings → Default model → a credit model the Cloud picker lists, as a
/// person in a credits-only workspace does before creating a cloud Intern.
fn choose_credit_default(gate: &mut Gate, models: &[String]) -> Result<String, String> {
    let credits: Vec<(&str, &str)> = models
        .iter()
        .filter_map(|id| id.split_once('/'))
        .filter(|(_, model)| zuse_protocol::cloud_launch::is_credit_model(model))
        .collect();
    let (harness, model) = CHEAP_CREDIT_MODELS
        .iter()
        .find_map(|preferred| credits.iter().find(|(_, model)| model == preferred))
        .or_else(|| credits.first())
        .copied()
        .ok_or_else(|| {
            gate.failure(
                "the Cloud picker lists a credit model to choose",
                &format!("models {models:?}"),
            )
        })?;
    let provider = zuse_protocol::HarnessId::try_from(harness.to_owned())
        .map_err(|_| gate.failure("a credit model's agent is known", harness))?;
    let selection = zuse_protocol::presentation::DefaultModelSelection {
        provider,
        model: model.to_owned(),
        label: model.to_owned(),
        model_options: Default::default(),
    };
    gate.cx.update(|_, cx| {
        settings::update(settings::SavePolicy::Immediate, cx, |settings| {
            settings.default_model = Some(selection);
        });
        cx.refresh_windows();
    });
    gate.tick();
    Ok(format!("{harness}/{model}"))
}
