//! The lead on this computer: finding it, telling it what the owner decided,
//! and the deck of stopped chats in its conversation ([`deck::LeadDeck`]).
//! The shell adds its sidebar row and its start dialog.
use crate::state::AppState;
use gpui::{App, Entity, Task};
use zuse_protocol::interns::{Intern, InternAction, InternCommand, InternStatus};
use zuse_protocol::lead::{INTERN_ID, LeadCase, LeadCommand, LeadMode};

mod deck;
pub(crate) use deck::{LeadDeck, LeadDeckEvent};

/// How the modes read in the menu and the start dialog.
pub(crate) const MODES: [(LeadMode, &str, &str, &str); 3] = [
    (
        LeadMode::Ask,
        "Ask first",
        "You send every reply",
        crate::icons::STATUS_QUESTION,
    ),
    (
        LeadMode::Auto,
        "Auto",
        "Asks only when unsure",
        crate::icons::MAGIC_STICK_3,
    ),
    (
        LeadMode::Off,
        "Off",
        "Leaves your chats alone",
        crate::icons::MOON,
    ),
];

pub(crate) fn mode_label(mode: LeadMode) -> &'static str {
    MODES
        .iter()
        .find(|(known, ..)| *known == mode)
        .map_or("", |(_, label, ..)| label)
}

/// Whether the lead is turned on, and `state`'s computer can run one.
pub(crate) fn offered(state: &AppState, cx: &App) -> bool {
    state.lead_enabled(cx) && runs(state)
}

/// Whether `state`'s computer can run a lead.
pub(crate) fn runs(state: &AppState) -> bool {
    state.local_device_id.is_some()
        && state.engine().is_some_and(|engine| {
            engine
                .engine_info()
                .supports(zuse_protocol::lead::CAPABILITY)
        })
}

/// The lead living on `state`'s computer, once it was started.
pub(crate) fn intern(state: &AppState) -> Option<&Intern> {
    let here = state.local_device_id.as_deref()?;
    state.interns.iter().find(|intern| {
        intern.lead.is_some()
            && intern.status != InternStatus::Archived
            && intern.config.home_device_id == here
    })
}

/// The lead whose conversation is open in `state`.
pub(crate) fn open_in(state: &AppState) -> Option<&Intern> {
    let chat = state.selected_chat.as_deref()?;
    intern(state).filter(|intern| intern.coordinator_chat_id == chat)
}

/// Longest waiting first, so nothing sinks to the bottom.
pub(crate) fn waiting(intern: &Intern) -> Vec<LeadCase> {
    let mut cases = intern
        .lead
        .as_ref()
        .map(|lead| lead.cases.clone())
        .unwrap_or_default();
    cases.sort_by_key(|case| case.stopped_at);
    cases
}

/// Sends `lead` and keeps the list as the engine answers it. A card the owner
/// decided on goes at once, and comes back when the engine refuses.
pub(crate) fn tell(
    state: &Entity<AppState>,
    lead: LeadCommand,
    cx: &mut App,
) -> Task<Result<Intern, String>> {
    let (engine, home) = {
        let state = state.read(cx);
        (state.engine().cloned(), state.local_device_id.clone())
    };
    let (Some(engine), Some(home)) = (engine, home) else {
        return Task::ready(Err("This computer isn't connected".into()));
    };
    let decided = match &lead {
        LeadCommand::Send { case_id, .. } | LeadCommand::Skip { case_id } => Some(case_id.clone()),
        _ => None,
    };
    let command = InternCommand {
        command_id: uuid::Uuid::new_v4().to_string(),
        intern_id: INTERN_ID.into(),
        expected_revision: None,
        action: InternAction::Lead { lead },
    };
    let mut params = match serde_json::to_value(&command) {
        Ok(params) => params,
        Err(error) => return Task::ready(Err(error.to_string())),
    };
    params["targetDeviceId"] = home.into();
    let taken = decided.and_then(|id| take_case(state, &id, cx));
    let state = state.clone();
    cx.spawn(async move |cx| {
        let answer = engine
            .client()
            .call(zuse_protocol::control::INTERN_COMMAND, params)
            .await
            .map_err(|error| error.to_string())
            .and_then(|value| {
                serde_json::from_value::<Intern>(value).map_err(|error| error.to_string())
            });
        state.update(cx, |state, cx| {
            match &answer {
                Ok(intern) => match state.interns.iter_mut().find(|z| z.id == intern.id) {
                    Some(known) if known.revision <= intern.revision => *known = intern.clone(),
                    Some(_) => {}
                    None => state.interns.push(intern.clone()),
                },
                Err(_) => {
                    if let Some(case) = taken
                        && let Some(lead) = state
                            .interns
                            .iter_mut()
                            .find(|z| z.id == INTERN_ID)
                            .and_then(|z| z.lead.as_mut())
                        && !lead.cases.iter().any(|known| known.id == case.id)
                    {
                        lead.cases.push(case);
                    }
                }
            }
            cx.notify();
        });
        answer
    })
}

fn take_case(state: &Entity<AppState>, id: &str, cx: &mut App) -> Option<LeadCase> {
    state.update(cx, |state, cx| {
        let lead = state
            .interns
            .iter_mut()
            .find(|z| z.id == INTERN_ID)?
            .lead
            .as_mut()?;
        let at = lead.cases.iter().position(|case| case.id == id)?;
        cx.notify();
        Some(lead.cases.remove(at))
    })
}
