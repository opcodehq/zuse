//! Flows 2 and 3: a new chat on Cloud, and its connection dropping.
use super::*;
use crate::shell::cloud_conversation::CloudConversation;

/// The prompt never contains the expected answer, so a match is the agent's.
const PROMPT: &str = "This is an automated test. Reply with one word: the letters e, 2, e, \
then a hyphen, then the letters o and k, all lowercase. Use no tools.";
const EXPECT: &str = "e2e-ok";
/// What names [`PROMPT`] among the conversation's messages.
const PROMPT_TAG: &str = "This is an automated test.";
/// The notice a started chat must never show (today's bug).
const CHOOSE_MODEL: &str = "Choose a Cloud model before starting.";

pub(super) fn new_cloud_chat(gate: &mut Gate) -> Result<(), String> {
    let chat = start_cloud_chat(gate)?;
    let checked = started_chat_has_no_model_notice(gate, &chat);
    let deleted = delete_cloud_chat(gate, &chat);
    checked.and(deleted)
}

pub(super) fn reconnects_after_api_restart(gate: &mut Gate) -> Result<(), String> {
    let chat = start_cloud_chat(gate)?;
    let checked = reconnects(gate, &chat);
    let deleted = delete_cloud_chat(gate, &chat);
    checked.and(deleted)
}

/// New chat → Run on → Cloud → the staging project, then send: the steps
/// and checks of flow 2 up to the agent's reply.
pub(super) fn start_cloud_chat(gate: &mut Gate) -> Result<Entity<CloudConversation>, String> {
    start_cloud_chat_on(gate, None)
}

/// [`start_cloud_chat`] up to Send, with `model` picked in the draft's model
/// picker once the automatic pick has been checked.
pub(super) fn open_cloud_chat_on(
    gate: &mut Gate,
    model: Option<&str>,
) -> Result<Entity<CloudConversation>, String> {
    let project = gate.project();
    let shell = gate.shell.clone();
    let state = gate.state.clone();
    shell.update(gate.cx, |shell, cx| shell.open_new_session(None, cx));
    gate.tick();
    let pickers = gate.pickers();
    pickers.update(gate.cx, |pickers, cx| pickers.gate_load_cloud(cx));
    gate.wait(
        "Run on lists Cloud on the staging project",
        Duration::from_secs(60),
        |gate| {
            let picker = gate.cloud_picker();
            if picker.loaded
                && picker
                    .projects
                    .iter()
                    .any(|row| row["projectId"] == project)
            {
                Ok(())
            } else {
                Err(picker.brief())
            }
        },
    )?;
    let picked = pickers.update(gate.cx, |pickers, cx| {
        pickers.gate_run_on_cloud(project, cx)
    });
    if let Err(seen) = picked {
        return Err(gate.failure("Run on → Cloud takes the staging project", &seen));
    }
    // A connected model is chosen by itself, and the chip names it.
    let picker = gate.wait(
        "a Cloud model is picked by itself and named on the chip",
        Duration::from_secs(60),
        |gate| {
            let picker = gate.cloud_picker();
            if picker.ready && picker.chip.is_some() && picker.model.is_some() {
                Ok(picker)
            } else {
                Err(picker.brief())
            }
        },
    )?;
    gate.note(format!(
        "chip \"{}\" ({:?} {:?}) paid by {:?}; usable offers {:?}",
        picker.chip.clone().unwrap_or_default(),
        picker.harness,
        picker.model,
        picker.selected_payers,
        picker.usable
    ));
    let automatic = picker.model.clone().unwrap_or_default();
    gate.expect(
        "the automatic pick is a connected agent's model, not a credit model",
        !zuse_protocol::cloud_launch::is_credit_model(&automatic)
            && picker
                .selected_payers
                .iter()
                .any(|(_, payer)| payer.starts_with("connection")),
        picker.brief(),
    )?;
    // Today's bug: credit models were missing from the model list.
    let credits: Vec<&String> = picker
        .models
        .iter()
        .filter(|id| {
            id.split_once('/')
                .is_some_and(|(_, model)| zuse_protocol::cloud_launch::is_credit_model(model))
        })
        .collect();
    if target().credit_models {
        gate.expect(
            "the Cloud model list includes credit models",
            !credits.is_empty(),
            picker.brief(),
        )?;
        gate.note(format!(
            "{} credit models listed, e.g. {:?}",
            credits.len(),
            credits.iter().take(3).collect::<Vec<_>>()
        ));
    } else {
        gate.note(format!(
            "not checked on the {} target: it has no credit models ({} listed)",
            target().name,
            credits.len()
        ));
    }
    gate.expect(
        "the draft shows no Cloud model notice",
        picker.notice.is_none(),
        format!("notice {:?}", picker.notice),
    )?;
    if let Some(model) = model {
        let picked = pickers.update(gate.cx, |pickers, cx| pickers.gate_pick_model(model, cx));
        if let Err(seen) = picked {
            return Err(gate.failure("the draft's model picker takes the model", &seen));
        }
        gate.tick();
        let picker = gate.cloud_picker();
        gate.expect(
            &format!("the draft is ready to start on {model}"),
            picker.ready && picker.model.as_deref() == Some(model) && picker.notice.is_none(),
            picker.brief(),
        )?;
    }

    let composer = gate
        .cx
        .update(|_, cx| shell.read(cx).chat(cx).composer().clone());
    let toasts_before = gate.toasts.len();
    composer.update(gate.cx, |composer, cx| {
        composer
            .input
            .update(cx, |input, cx| input.set_text(PROMPT, cx));
        composer.submit_for_test(cx);
    });
    gate.tick();
    let chat = gate.wait(
        "Send opens the new cloud chat",
        Duration::from_secs(240),
        |gate| {
            let front = gate
                .cx
                .update(|_, cx| shell.read(cx).chat(cx).front.cloud().cloned());
            if let Some(chat) = front {
                return Ok(chat);
            }
            let picker = gate.cloud_picker();
            let toast = gate
                .toasts
                .get(toasts_before..)
                .unwrap_or_default()
                .to_vec();
            Err(format!(
                "still on the draft; toasts {toast:?}; picker notice {:?}; cloud project {:?}",
                picker.notice,
                gate.cx.update(|_, cx| state
                    .read(cx)
                    .cloud_project
                    .as_ref()
                    .map(|p| p["projectId"].clone()))
            ))
        },
    )?;
    let target = gate.cx.update(|_, cx| chat.read(cx).target.clone());
    gate.note(format!(
        "cloud chat {} on computer {}",
        target.initial_session, target.workspace
    ));
    Ok(chat)
}

/// [`open_cloud_chat_on`], with its first reply on screen.
pub(super) fn start_cloud_chat_on(
    gate: &mut Gate,
    model: Option<&str>,
) -> Result<Entity<CloudConversation>, String> {
    let chat = open_cloud_chat_on(gate, model)?;
    let reply = wait_for_reply(
        gate,
        &chat,
        "the agent replies to the first message",
        Reply {
            to: PROMPT_TAG,
            says: "",
        },
    )?;
    gate.note(format!(
        "agent replied {:?}{}",
        reply.chars().take(80).collect::<String>(),
        if reply.to_lowercase().contains(EXPECT) {
            ""
        } else {
            " (not the requested word)"
        }
    ));
    Ok(chat)
}

/// Wait for that reply ([`Gate::reply_to`]).
fn wait_for_reply(
    gate: &mut Gate,
    chat: &Entity<CloudConversation>,
    expected: &str,
    wanted: Reply,
) -> Result<String, String> {
    let chat = chat.clone();
    gate.wait(expected, Duration::from_secs(420), |gate| {
        gate.reply_to(wanted).map_err(|seen| {
            gate.cx.update(|_, cx| {
                let view = chat.read(cx);
                format!(
                    "{seen}; {}; error {:?}; {}",
                    view.gate_transcript_summary(cx),
                    view.gate_error(),
                    view.gate_availability(cx)
                )
            })
        })
    })
}

/// The started chat, as the user sees it: its composer shows no "Choose
/// a Cloud model" notice, for a while after the reply too.
fn started_chat_has_no_model_notice(
    gate: &mut Gate,
    chat: &Entity<CloudConversation>,
) -> Result<(), String> {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        let (notice, chip) = gate.cx.update(|_, cx| {
            let pickers = chat.read(cx).composer.read(cx).pickers().clone();
            let pickers = pickers.read(cx);
            (
                pickers.cloud_model_notice(cx).map(|(text, _)| text),
                pickers.gate_cloud(cx).chip,
            )
        });
        let painted = gate
            .cx
            .debug_bounds("native-cloud-models-title Choose a Cloud model before starting.")
            .is_some();
        if notice.is_some() || painted {
            return Err(gate.failure(
                "the started chat shows no \"Choose a Cloud model\" notice",
                &format!("notice {notice:?} (painted: {painted}); model chip {chip:?}"),
            ));
        }
        if Instant::now() >= until {
            gate.note(format!(
                "started chat: no \"{CHOOSE_MODEL}\" notice; model chip {chip:?}"
            ));
            return Ok(());
        }
        gate.tick();
    }
}

/// Restart the staging API under an open chat: it reconnects by itself,
/// never shows the stopped strip, and the next message gets a reply.
fn reconnects(gate: &mut Gate, chat: &Entity<CloudConversation>) -> Result<(), String> {
    let chat = chat.clone();
    gate.wait(
        "the chat's computer is connected",
        Duration::from_secs(120),
        |gate| {
            gate.cx.update(|_, cx| {
                let view = chat.read(cx);
                if view.gate_live(cx) {
                    Ok(())
                } else {
                    Err(view.gate_availability(cx))
                }
            })
        },
    )?;
    gate.restart_staging_api()?;
    let mut strips: Vec<String> = vec![];
    let mut down = false;
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut live_since: Option<Instant> = None;
    loop {
        let (strip, live, availability) = gate.cx.update(|_, cx| {
            let view = chat.read(cx);
            (
                view.gate_strip(cx),
                view.gate_live(cx),
                view.gate_availability(cx),
            )
        });
        if let Some((stopped, text)) = &strip {
            let line = format!(
                "{} \"{text}\"",
                if *stopped { "stopped" } else { "reconnecting" }
            );
            if strips.last() != Some(&line) {
                gate.note(format!("strip: {line} ({availability})"));
                strips.push(line);
            }
            // Today's bug: the chat gave up and waited for Reconnect.
            if *stopped {
                return Err(gate.failure(
                    "the chat never shows the stopped \"Couldn't reach the computer\" strip",
                    &format!("strip \"{text}\"; {availability}"),
                ));
            }
        }
        if !live && !down {
            down = true;
            gate.note(format!("connection dropped ({availability})"));
        }
        live_since = match (live, live_since) {
            (true, Some(since)) => Some(since),
            (true, None) => Some(Instant::now()),
            (false, _) => None,
        };
        // Back, and staying back with no strip, after the drop was seen.
        if down
            && strip.is_none()
            && live_since.is_some_and(|since| since.elapsed() > Duration::from_secs(10))
        {
            gate.note("reconnected by itself");
            break;
        }
        if Instant::now() >= deadline {
            return Err(gate.failure(
                "the chat reconnects by itself after the API restart",
                &format!(
                    "drop seen: {down}; live: {live}; strip {strip:?}; {availability}; strips so far {strips:?}"
                ),
            ));
        }
        gate.tick();
    }
    if !down {
        gate.note("the connection never visibly dropped; checking it still answers");
    }
    let composer = gate.cx.update(|_, cx| chat.read(cx).composer.clone());
    let word = format!("again{}", super::team_intern::nonce());
    composer.update(gate.cx, |composer, cx| {
        composer.input.update(cx, |input, cx| {
            input.set_text(
                &format!("Reply with this whole code as a single word: {word}"),
                cx,
            )
        });
        composer.submit_for_test(cx);
    });
    gate.tick();
    let reply = wait_for_reply(
        gate,
        &chat,
        "a message after the reconnect gets its reply",
        Reply {
            to: &word,
            says: &word,
        },
    )?;
    gate.note(format!(
        "after reconnect the agent replied {:?}",
        reply.chars().take(80).collect::<String>()
    ));
    Ok(())
}

/// Remove the gate's chat and its computer from staging.
pub(super) fn delete_cloud_chat(
    gate: &mut Gate,
    chat: &Entity<CloudConversation>,
) -> Result<(), String> {
    let target = gate.cx.update(|_, cx| chat.read(cx).target.clone());
    delete_computer(gate, &target.workspace)
}

/// Remove one of the gate's cloud computers from staging by its id.
pub(super) fn delete_computer(gate: &mut Gate, workspace: &str) -> Result<(), String> {
    let mut params = gate.scope();
    params["workspaceId"] = json!(workspace);
    params["commandId"] = json!(uuid::Uuid::new_v4().to_string());
    match gate.engine_call(zuse_protocol::methods::CLOUD_DELETE, params) {
        Ok(_) => {
            gate.note(format!("deleted computer {workspace}"));
            Ok(())
        }
        Err(error) => Err(gate.failure(
            "the gate's cloud chat is deleted",
            &format!("CloudDelete {workspace}: {error}"),
        )),
    }
}
