//! The engine's run groups as this window reads them, and which one the chat
//! area compares (see `zuse_protocol::run_groups`).
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui::{Context, Task};
use zuse_protocol::run_groups::{self, RunGroup, RunGroupMember, RunGroupStatus};
use zuse_protocol::{Chat, ChatIndicator};
use zuse_rpc::methods;

use crate::state::{AppState, EngineHandle};

#[derive(Default)]
pub struct RunGroups {
    /// The engine answered the watch, so it can start groups.
    pub(crate) ready: bool,
    pub(crate) rows: Vec<RunGroup>,
    /// Each candidate's last message, parsed once per change.
    messages: HashMap<String, (String, Arc<crate::markdown::BlockTree>)>,
    /// The candidate opened from the comparison, while it is the selected chat.
    opened: Option<String>,
    /// The choice being carried out: the group, and the candidate to keep.
    pub(crate) choosing: Option<(String, Option<String>)>,
    /// A choice that would stop agents still working, waiting for a yes:
    /// the group, and the candidate to keep.
    pub(crate) asking: Option<(String, Option<String>)>,
}

impl RunGroups {
    /// The open group `chat_id` is a candidate of.
    pub(crate) fn of(&self, chat_id: &str) -> Option<&RunGroup> {
        run_groups::open_group(&self.rows, chat_id)
    }

    /// The open group whose lead is `chat_id`.
    pub(crate) fn led_by(&self, chat_id: &str) -> Option<String> {
        self.of(chat_id)
            .filter(|group| group.lead == chat_id)
            .map(|group| group.id.clone())
    }

    /// Whether the row of an open group's lead stands for `chat_id`, which
    /// then takes none of its own.
    pub(crate) fn listed_elsewhere(&self, chat_id: &str) -> bool {
        run_groups::listed_under(&self.rows, chat_id).is_some()
    }

    /// The model a chat ran in a group, open or chosen from.
    pub(crate) fn candidate_model(&self, chat_id: &str) -> Option<String> {
        self.rows
            .iter()
            .find_map(|group| group.member(chat_id))
            .map(candidate_name)
    }

    /// The model that leads the title of a chat that was not kept: it shares
    /// that title with the others of its group.
    pub(crate) fn passed_over_model(&self, chat: &Chat, chats: &[Chat]) -> Option<String> {
        let group = self.rows.iter().find(|group| {
            !group.is_open()
                && group.winner.as_deref() != Some(&chat.id)
                && group.member(&chat.id).is_some()
        })?;
        run_groups::candidates(group, chats)
            .any(|(_, other)| other.id != chat.id && other.title == chat.title)
            .then(|| self.candidate_model(&chat.id))?
    }

    /// Whether the choice being carried out archives `chat_id`. Stopping its
    /// agent takes a moment, and it takes no sidebar row meanwhile.
    pub(crate) fn leaving(&self, chat_id: &str) -> bool {
        self.choosing.as_ref().is_some_and(|(group, winner)| {
            winner.as_deref() != Some(chat_id)
                && self
                    .rows
                    .iter()
                    .any(|row| row.id == *group && row.member(chat_id).is_some())
        })
    }

    /// Take the engine's list. False when nothing changed.
    pub(crate) fn apply(&mut self, rows: Vec<RunGroup>) -> bool {
        if self.ready && self.rows == rows {
            return false;
        }
        self.ready = true;
        let mut messages = HashMap::new();
        for member in rows
            .iter()
            .filter(|group| group.is_open())
            .flat_map(|group| &group.members)
        {
            let Some(text) = &member.message else {
                continue;
            };
            let parsed = match self.messages.remove(&member.chat_id) {
                Some(parsed) if parsed.0 == *text => parsed,
                _ => (text.clone(), Arc::new(crate::markdown::parse_full(text))),
            };
            messages.insert(member.chat_id.clone(), parsed);
        }
        self.messages = messages;
        self.rows = rows;
        true
    }

    /// Add a group the engine just started, ahead of the watch.
    pub(crate) fn started(&mut self, group: RunGroup) {
        let mut rows = self.rows.clone();
        rows.retain(|row| row.id != group.id);
        rows.push(group);
        self.apply(rows);
    }

    pub(crate) fn message(&self, chat_id: &str) -> Option<Arc<crate::markdown::BlockTree>> {
        self.messages.get(chat_id).map(|(_, tree)| tree.clone())
    }

    /// Show `chat_id` itself once it is selected, not its group's comparison.
    pub(crate) fn open_candidate(&mut self, chat_id: &str) {
        self.opened = Some(chat_id.to_owned());
    }

    pub(crate) fn close_candidate(&mut self) {
        self.opened = None;
    }

    /// The selection moved: a candidate that was left compares again next time.
    pub(crate) fn selected(&mut self, chat_id: Option<&str>) {
        if self.opened.as_deref() != chat_id {
            self.opened = None;
        }
    }

    /// The group shown for `selected`: its thread row is open and no candidate
    /// was opened from it.
    pub(crate) fn compared(&self, selected: Option<&str>) -> Option<&RunGroup> {
        let selected = selected?;
        self.of(selected)
            .filter(|group| group.lead == selected && self.opened.as_deref() != Some(selected))
    }

    /// The group's row speaks for every candidate: one waiting for an answer
    /// first, then one still working.
    pub(crate) fn row_status(&self, chat: &Chat, own: ChatIndicator) -> ChatIndicator {
        let Some(group) = self.of(&chat.id).filter(|group| group.lead == chat.id) else {
            return own;
        };
        let any = |status| group.members.iter().any(|member| member.status == status);
        if any(RunGroupStatus::NeedsInput) {
            ChatIndicator::AwaitingInput
        } else if any(RunGroupStatus::Running) {
            ChatIndicator::Working
        } else {
            own
        }
    }
}

/// A candidate as its tab, its card and its archived row name it: its model.
pub(crate) fn candidate_name(member: &RunGroupMember) -> String {
    match &member.config.model {
        Some(model) => crate::pickers::model_name(model),
        None => crate::pickers::harness_display_name(crate::pickers::chat_provider(&member.config))
            .to_owned(),
    }
}

/// A chat's title on its sidebar row.
pub(crate) fn row_title(state: &AppState, chat: &Chat) -> String {
    let title = crate::transcript::single_line(chat.title.as_deref().unwrap_or("New session"));
    match state.run_groups.passed_over_model(chat, &state.chats) {
        Some(model) => format!("{model} · {title}"),
        None => title.to_string(),
    }
}

/// How many agents choosing `winner` would stop.
pub(crate) fn still_working(group: &RunGroup, winner: Option<&str>) -> usize {
    group
        .members
        .iter()
        .filter(|member| Some(member.chat_id.as_str()) != winner && !member.status.is_settled())
        .count()
}

/// Time a candidate has worked: its finished turns, plus the one running now.
pub(crate) fn elapsed_ms(
    finished: Option<i64>,
    running_since: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> i64 {
    let running = running_since.map_or(0, |since| (now - since).num_milliseconds().max(0));
    finished.unwrap_or(0) + running
}

/// Follow the engine's groups while it stays connected. An engine without
/// them refuses the method, and the picker then offers one model, as before.
pub(crate) fn watch(engine: EngineHandle, cx: &mut Context<AppState>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut delay = 1;
        loop {
            match engine
                .client()
                .subscribe_checked(methods::WATCH_RUN_GROUPS, serde_json::json!({}))
                .await
            {
                Ok(mut stream) => {
                    while let Some(value) = stream.recv().await {
                        let Ok(rows) = serde_json::from_value::<Vec<RunGroup>>(value) else {
                            break;
                        };
                        let alive = this.update(cx, |state, cx| {
                            if state.run_groups.apply(rows) {
                                cx.notify();
                            }
                        });
                        if alive.is_err() {
                            return;
                        }
                        delay = 1;
                    }
                }
                Err(zuse_rpc::RpcError::UnknownMethod(_)) => return,
                Err(_) => {}
            }
            cx.background_executor()
                .timer(Duration::from_secs(delay))
                .await;
            delay = (delay * 2).min(60);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group() -> RunGroup {
        serde_json::from_value(serde_json::json!({
            "id": "g", "spaceId": "s", "prompt": "p", "base": "abc", "state": "open", "lead": "a",
            "createdAt": "2026-01-01T00:00:00Z",
            "members": [
                {"chatId": "a", "config": {"harness": "claude-code"}, "status": "finished", "message": "Done."},
                {"chatId": "b", "config": {"harness": "codex"}, "status": "running"},
            ],
        }))
        .unwrap()
    }

    #[test]
    fn the_thread_row_compares_until_a_candidate_is_opened_and_again_after_it_is_left() {
        let mut groups = RunGroups::default();
        assert!(groups.apply(vec![group()]));
        assert!(!groups.apply(vec![group()]));
        assert!(groups.message("a").is_some());
        assert!(groups.compared(Some("a")).is_some());
        assert!(groups.compared(Some("b")).is_none());
        groups.open_candidate("a");
        groups.selected(Some("a"));
        assert!(groups.compared(Some("a")).is_none());
        groups.selected(Some("other"));
        assert!(groups.compared(Some("a")).is_some());
    }

    #[test]
    fn choosing_counts_only_the_agents_it_would_stop() {
        let group = group();
        assert_eq!(still_working(&group, Some("a")), 1);
        assert_eq!(still_working(&group, Some("b")), 0);
        assert_eq!(still_working(&group, None), 1);
    }

    #[test]
    fn candidates_share_a_row_until_the_choice_and_are_named_by_model_after_it() {
        let mut groups = RunGroups::default();
        let mut row = group();
        row.members[1].config.model = Some("gpt-5.5".into());
        groups.apply(vec![row.clone()]);
        assert!(!groups.listed_elsewhere("a"));
        assert!(groups.listed_elsewhere("b"));

        row.state = zuse_protocol::run_groups::RunGroupState::Kept;
        row.winner = Some("a".into());
        groups.apply(vec![row]);
        assert!(!groups.listed_elsewhere("b"));
        let chat = |id: &str| -> Chat {
            serde_json::from_value(serde_json::json!({
                "id": id, "deviceId": "d", "title": "Limit logins", "archived": false,
                "createdAt": "2026-01-01T00:00:00Z",
            }))
            .unwrap()
        };
        let mut chats = vec![chat("a"), chat("b")];
        assert!(groups.passed_over_model(&chats[0], &chats).is_none());
        assert_eq!(
            groups.passed_over_model(&chats[1], &chats),
            groups.candidate_model("b")
        );
        chats[1].title = Some("Renamed".into());
        assert!(groups.passed_over_model(&chats[1], &chats).is_none());
    }
}
