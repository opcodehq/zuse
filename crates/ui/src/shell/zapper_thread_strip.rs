//! A Zapper's threads, one list for every surface that shows them: the
//! Background work row above the Zapper's composer (working threads only)
//! and its Threads tab. A local Zapper's threads
//! are chats on its computer; a cloud Zapper's run on their own computers,
//! which the account's list carries with their Zapper link and which never
//! show as project chats (see `AppState::zapper_thread_owner`).
use super::*;
use zuse_protocol::presentation::zapper_panel::{ThreadRank, ordered_zapper_threads};
use zuse_protocol::presentation::zapper_threads::{ThreadMark, thread_mark};
use zuse_protocol::zappers::{Zapper, ZapperWorker};
use zuse_viewport::zapper_issues::desktop_thread_label;

/// One of a Zapper's threads as its lists show it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ThreadEntry {
    /// Its id among the Zapper's `workers`: what opening it resolves.
    pub chat_id: String,
    pub name: String,
    pub mark: ThreadMark,
}

/// A Zapper's threads in list order (working first, then those waiting on
/// the user, queued, then the rest; newest first within each), less the
/// ones `hidden` says are archived. `status` reads a thread's mark and its
/// conversation's title from wherever it runs.
pub(super) fn thread_entries(
    zapper: &Zapper,
    hidden: impl Fn(&str) -> bool,
    status: impl Fn(&ZapperWorker) -> (ThreadMark, Option<String>),
) -> Vec<ThreadEntry> {
    let read: Vec<(&ZapperWorker, ThreadMark, Option<String>)> = zapper
        .workers
        .iter()
        .filter(|w| !hidden(&w.chat_id))
        .map(|w| {
            let (mark, title) = status(w);
            let mark = if w.queued() { ThreadMark::Queued } else { mark };
            (w, mark, title)
        })
        .collect();
    let mark_of = |w: &ZapperWorker| {
        read.iter()
            .find(|(worker, _, _)| worker.chat_id == w.chat_id)
            .map_or(ThreadMark::NotStarted, |(_, mark, _)| *mark)
    };
    ordered_zapper_threads(read.iter().map(|(w, _, _)| *w), |w| match mark_of(w) {
        ThreadMark::Working => ThreadRank::Working,
        ThreadMark::NeedsYou | ThreadMark::Failed => ThreadRank::NeedsYou,
        ThreadMark::Queued => ThreadRank::Queued,
        ThreadMark::Done | ThreadMark::NotStarted => ThreadRank::Idle,
    })
    .into_iter()
    .map(|w| {
        let (_, mark, title) = read
            .iter()
            .find(|(worker, _, _)| worker.chat_id == w.chat_id)
            .expect("ordered from read");
        ThreadEntry {
            chat_id: w.chat_id.clone(),
            name: desktop_thread_label(zapper, &w.chat_id, title.as_deref()),
            mark: *mark,
        }
    })
    .collect()
}

/// [`thread_entries`] for `zapper`. `chats` is the state of the computer its
/// local threads are chats on; `local` is this app's state, whose account
/// list carries a cloud Zapper's thread computers.
pub(super) fn zapper_thread_entries(
    zapper: &Zapper,
    chats: &AppState,
    local: &AppState,
    hidden: impl Fn(&str) -> bool,
    cx: &App,
) -> Vec<ThreadEntry> {
    if !local.cloud_zapper_workspaces.contains_key(&zapper.id) {
        return thread_entries(zapper, hidden, |w| {
            let status = super::zappers::local_thread_mark(chats, &w.chat_id);
            let title = chats
                .chats
                .iter()
                .find(|c| c.id == w.chat_id)
                .and_then(|c| c.title.clone());
            (status, title)
        });
    }
    let rows = local.cloud_zapper_thread_rows(&zapper.id, cx);
    thread_entries(zapper, hidden, |w| {
        let Some(row) = rows
            .iter()
            .find(|(owner, _)| owner.thread_id == w.chat_id)
            .and_then(|(_, row)| super::sidebar_model::CloudRow::parse(row))
        else {
            // Delegated; its computer is not listed yet.
            return (ThreadMark::NotStarted, None);
        };
        let activity = local.cloud_chat_activity(&row.workspace, cx);
        (
            thread_mark(false, Some(row.status(&activity)), true),
            row.title.clone(),
        )
    })
}

impl ChatSurface {
    /// The key of the computer whose conversation is in front ("" is this
    /// computer).
    pub(super) fn front_computer_key(&self) -> String {
        self.chat.remote_front().map_or_else(
            || crate::computers::LOCAL.to_owned(),
            |(key, _)| key.to_owned(),
        )
    }

    /// The Zapper's threads that are working right now, while its
    /// coordinator is in front: what the composer's Background work row
    /// lists with its agents (see `Composer::background_work_pill`). A
    /// finished thread leaves it; the Threads tab and the sidebar keep
    /// every thread. One answer for a local and a cloud Zapper.
    pub(super) fn working_zapper_threads(&self, cx: &App) -> Vec<ThreadEntry> {
        if !self.local_state.read(cx).zappers_enabled(cx) {
            return Vec::new();
        }
        let conversation = self.conversation_state(cx);
        let chats = conversation.read(cx);
        let Some(zapper) = chats
            .selected_chat
            .as_deref()
            .and_then(|chat| chats.coordinator_for_chat(chat))
        else {
            return Vec::new();
        };
        zapper_thread_entries(
            zapper,
            chats,
            self.local_state.read(cx),
            |chat| chats.chat_is_archived(chat),
            cx,
        )
        .into_iter()
        .filter(|entry| entry.mark == ThreadMark::Working)
        .collect()
    }

    /// The Background work row asked to open a working thread: beside the
    /// chat, as a subagent opens ([`Shell::open_zapper_thread_beside`]).
    pub(super) fn open_zapper_thread_beside(
        &mut self,
        thread: &str,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let thread = thread.to_owned();
        self.defer_root(cx, move |shell, cx| {
            shell.open_zapper_thread_beside(&thread, title, cx)
        });
    }

    /// The threads above the composer right now, as `(thread chat, mark)`:
    /// what the release gate reads as "a thread appeared".
    #[cfg(test)]
    pub(super) fn gate_thread_strip(&self, cx: &App) -> Vec<(String, ThreadMark)> {
        self.working_zapper_threads(cx)
            .into_iter()
            .map(|entry| (entry.chat_id, entry.mark))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zapper(workers: serde_json::Value) -> Zapper {
        let mut z: Zapper = serde_json::from_value(serde_json::json!({
            "id": "seo", "revision": 1,
            "config": {"name": "seo agent", "purpose": "", "homeDeviceId": "", "workerDeviceId": "",
                "repositories": [], "coordinatorModel": {"harness": "codex", "model": null},
                "maxConcurrentWorkers": 4, "maxFollowups": 3},
            "status": "active", "coordinatorChatId": "zapper-seo-0",
            "previousCoordinatorChats": [], "workers": [], "decisions": [], "issues": []
        }))
        .unwrap();
        z.workers = serde_json::from_value(workers).unwrap();
        z
    }

    /// The strip and the Threads tab read one list: archived threads leave
    /// it, a queued thread is queued whatever its chat says, working threads
    /// lead, and each is named for its task.
    #[test]
    fn one_thread_list_orders_marks_and_names_every_zapper_thread() {
        let worker = |id: &str, objective: &str, queue: Option<u32>| {
            serde_json::json!({"chatId": id, "deviceId": "", "spaceId": "", "objective": objective,
                "followups": 0, "queuePosition": queue})
        };
        let z = zapper(serde_json::json!([
            worker("zapper-worker-a", "Audit titles", None),
            worker("zapper-worker-b", "Fix sitemap", None),
            worker("zapper-worker-c", "Old", None),
            worker("zapper-worker-d", "Later", Some(1)),
        ]));
        let entries = thread_entries(
            &z,
            |chat| chat == "zapper-worker-c",
            |w| match w.chat_id.as_str() {
                "zapper-worker-a" => (ThreadMark::Done, None),
                "zapper-worker-b" => (ThreadMark::Working, Some("Sitemap".into())),
                _ => (ThreadMark::Working, None),
            },
        );
        let read: Vec<_> = entries
            .iter()
            .map(|e| (e.chat_id.as_str(), e.mark))
            .collect();
        assert_eq!(
            read,
            vec![
                ("zapper-worker-b", ThreadMark::Working),
                ("zapper-worker-d", ThreadMark::Queued),
                ("zapper-worker-a", ThreadMark::Done),
            ]
        );
        assert!(entries[0].name.contains("Fix sitemap") || entries[0].name.contains("Sitemap"));
    }
}
