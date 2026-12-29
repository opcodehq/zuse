//! An Intern's threads, one list for every surface that shows them: the
//! Background work row above the Intern's composer (working threads only)
//! and its Threads tab. A local Intern's threads
//! are chats on its computer; a cloud Intern's run on their own computers,
//! which the account's list carries with their Intern link and which never
//! show as project chats (see `AppState::intern_thread_owner`).
use super::*;
use zuse_protocol::failure_class::FailureClass;
use zuse_protocol::interns::{Intern, InternWorker};
use zuse_protocol::presentation::intern_panel::{ThreadRank, ordered_intern_threads};
use zuse_protocol::presentation::intern_threads::{ThreadMark, thread_mark};
use zuse_viewport::intern_issues::desktop_thread_label;

/// One of an Intern's threads as its lists show it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ThreadEntry {
    /// Its id among the Intern's `workers`: what opening it resolves.
    pub chat_id: String,
    pub name: String,
    pub mark: ThreadMark,
}

/// An Intern's threads in list order (working first, then those waiting on
/// the user, queued, then the rest; newest first within each), less the
/// ones `hidden` says are archived. `status` reads a thread's mark and its
/// conversation's title from wherever it runs.
pub(super) fn thread_entries(
    intern: &Intern,
    hidden: impl Fn(&str) -> bool,
    status: impl Fn(&InternWorker) -> (ThreadMark, Option<String>),
) -> Vec<ThreadEntry> {
    let read: Vec<(&InternWorker, ThreadMark, Option<String>)> = intern
        .workers
        .iter()
        .filter(|w| !hidden(&w.chat_id))
        .map(|w| {
            let (mark, title) = status(w);
            let mark = if w.queued() { ThreadMark::Queued } else { mark };
            (w, mark, title)
        })
        .collect();
    let mark_of = |w: &InternWorker| {
        read.iter()
            .find(|(worker, _, _)| worker.chat_id == w.chat_id)
            .map_or(ThreadMark::NotStarted, |(_, mark, _)| *mark)
    };
    ordered_intern_threads(read.iter().map(|(w, _, _)| *w), |w| match mark_of(w) {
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
            name: desktop_thread_label(intern, &w.chat_id, title.as_deref()),
            mark: *mark,
        }
    })
    .collect()
}

/// [`thread_entries`] for `intern`. `chats` is the state of the computer its
/// local threads are chats on; `local` is this app's state, whose account
/// list carries a cloud Intern's thread computers.
pub(super) fn intern_thread_entries(
    intern: &Intern,
    chats: &AppState,
    local: &AppState,
    hidden: impl Fn(&str) -> bool,
    cx: &App,
) -> Vec<ThreadEntry> {
    if !local.cloud_intern_workspaces.contains_key(&intern.id) {
        return thread_entries(intern, hidden, |w| {
            let status = super::interns::local_thread_mark(chats, &w.chat_id);
            let title = chats
                .chats
                .iter()
                .find(|c| c.id == w.chat_id)
                .and_then(|c| c.title.clone());
            (status, title)
        });
    }
    let rows = local.cloud_intern_thread_rows(&intern.id, cx);
    thread_entries(intern, hidden, |w| {
        let Some(row) = rows
            .iter()
            .find(|(owner, _)| owner.thread_id == w.chat_id)
            .and_then(|(_, row)| super::sidebar_model::CloudRow::parse(row))
        else {
            // Delegated; its computer is not listed yet.
            return (ThreadMark::NotStarted, None);
        };
        let activity = local.cloud_chat_activity(&row.workspace, cx);
        let last = &row.raw["lastTurn"];
        let mark = match thread_mark(false, Some(row.status(&activity)), true) {
            // Its last turn is over, but not finished. One a person stopped
            // did not fail.
            ThreadMark::Done
                if matches!(last["state"].as_str(), Some("failed" | "interrupted"))
                    && last["outcomeCode"].as_str() != Some(FailureClass::Stopped.as_str()) =>
            {
                ThreadMark::Failed
            }
            mark => mark,
        };
        (mark, row.title.clone())
    })
}

/// The threads of `entries` whose turn is going, one that waits for an
/// answer included: what the Background work row lists.
fn working(mut entries: Vec<ThreadEntry>) -> Vec<ThreadEntry> {
    entries.retain(|entry| matches!(entry.mark, ThreadMark::Working | ThreadMark::NeedsYou));
    entries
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

    /// The Intern's threads whose turn is going right now, while its
    /// coordinator is in front: what the composer's Background work row
    /// lists with its agents (see `Composer::background_work_pill`). A
    /// finished thread leaves it; the Threads tab and the sidebar keep
    /// every thread. One answer for a local and a cloud Intern.
    pub(super) fn working_intern_threads(&self, cx: &App) -> Vec<ThreadEntry> {
        if !self.local_state.read(cx).interns_enabled(cx) {
            return Vec::new();
        }
        let conversation = self.conversation_state(cx);
        let chats = conversation.read(cx);
        let Some(intern) = chats
            .selected_chat
            .as_deref()
            .and_then(|chat| chats.coordinator_for_chat(chat))
        else {
            return Vec::new();
        };
        working(intern_thread_entries(
            intern,
            chats,
            self.local_state.read(cx),
            |chat| chats.chat_is_archived(chat),
            cx,
        ))
    }

    /// The Background work row asked to open a working thread: beside the
    /// chat, as a subagent opens ([`Shell::open_intern_thread_beside`]).
    pub(super) fn open_intern_thread_beside(
        &mut self,
        thread: &str,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let thread = thread.to_owned();
        self.defer_root(cx, move |shell, cx| {
            shell.open_intern_thread_beside(&thread, title, cx)
        });
    }

    /// The Intern's threads as its Threads tab lists them.
    #[cfg(test)]
    pub(super) fn gate_threads_tab(&self, cx: &App) -> Vec<(String, ThreadMark)> {
        let conversation = self.conversation_state(cx);
        let chats = conversation.read(cx);
        chats
            .selected_chat
            .as_deref()
            .and_then(|chat| chats.coordinator_for_chat(chat))
            .map(|intern| {
                intern_thread_entries(intern, chats, self.local_state.read(cx), |_| false, cx)
            })
            .unwrap_or_default()
            .into_iter()
            .map(|entry| (entry.chat_id, entry.mark))
            .collect()
    }

    /// The threads above the composer right now, as `(thread chat, mark)`:
    /// what the release gate reads as "a thread appeared".
    #[cfg(test)]
    pub(super) fn gate_thread_strip(&self, cx: &App) -> Vec<(String, ThreadMark)> {
        self.working_intern_threads(cx)
            .into_iter()
            .map(|entry| (entry.chat_id, entry.mark))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn intern(workers: serde_json::Value) -> Intern {
        let mut z: Intern = serde_json::from_value(serde_json::json!({
            "id": "seo", "revision": 1,
            "config": {"name": "seo agent", "purpose": "", "homeDeviceId": "", "workerDeviceId": "",
                "repositories": [], "coordinatorModel": {"harness": "codex", "model": null},
                "maxConcurrentWorkers": 4, "maxFollowups": 3},
            "status": "active", "coordinatorChatId": "intern-seo-0",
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
    fn one_thread_list_orders_marks_and_names_every_intern_thread() {
        let worker = |id: &str, objective: &str, queue: Option<u32>| {
            serde_json::json!({"chatId": id, "deviceId": "", "spaceId": "", "objective": objective,
                "followups": 0, "queuePosition": queue})
        };
        let z = intern(serde_json::json!([
            worker("intern-worker-a", "Audit titles", None),
            worker("intern-worker-b", "Fix sitemap", None),
            worker("intern-worker-c", "Old", None),
            worker("intern-worker-d", "Later", Some(1)),
        ]));
        let entries = thread_entries(
            &z,
            |chat| chat == "intern-worker-c",
            |w| match w.chat_id.as_str() {
                "intern-worker-a" => (ThreadMark::Done, None),
                "intern-worker-b" => (ThreadMark::Working, Some("Sitemap".into())),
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
                ("intern-worker-b", ThreadMark::Working),
                ("intern-worker-d", ThreadMark::Queued),
                ("intern-worker-a", ThreadMark::Done),
            ]
        );
        assert!(entries[0].name.contains("Fix sitemap") || entries[0].name.contains("Sitemap"));
    }

    /// A cloud Intern's thread, as the account lists its computer: ready
    /// from the first seconds, with its turn. The bar above the composer has
    /// it until the turn is over, waiting for an answer included, and the
    /// Threads tab says the same. A turn that ended without finishing never
    /// reads done.
    #[gpui::test]
    fn a_cloud_thread_is_at_work_until_its_listed_turn_ends(cx: &mut gpui::TestAppContext) {
        let z = intern(serde_json::json!([{"chatId": "worker-1", "deviceId": "",
            "spaceId": "", "objective": "Audit titles", "followups": 0}]));
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.apply_cloud_account(serde_json::json!({"user":{"id":"owner"},"orgId":null}));
            state
                .cloud_intern_workspaces
                .insert(z.id.clone(), "home".into());
            state.interns = vec![z.clone()];
            state
        });
        for (turn, last, mark, at_work) in [
            (Some("running"), None, ThreadMark::Working, true),
            (Some("waiting-input"), None, ThreadMark::NeedsYou, true),
            (None, None, ThreadMark::Done, false),
            (None, Some("finished"), ThreadMark::Done, false),
            (None, Some("cancelled"), ThreadMark::Done, false),
            (None, Some("another-word"), ThreadMark::Done, false),
            (None, Some("failed"), ThreadMark::Failed, false),
            (None, Some("interrupted"), ThreadMark::Failed, false),
            (
                None,
                Some("interrupted runtime_lost"),
                ThreadMark::Failed,
                false,
            ),
            // A person's Stop caught it before the agent read it.
            (None, Some("interrupted stopped"), ThreadMark::Done, false),
            // The last one ended so; the next one runs.
            (Some("running"), Some("failed"), ThreadMark::Working, true),
        ] {
            let mut row = serde_json::json!({"workspaceId":"w1","projectId":"p","state":"ready",
                "desiredState":"ready","createdAt":1,"updatedAt":2,
                "computerPurpose":"zapper-thread",
                "zapperThread":{"zapperId":"seo","coordinatorChatId":"intern-seo-0",
                    "workerChatId":"worker-1","name":"Audit titles"}});
            if let Some(turn) = turn {
                row["turn"] = serde_json::json!(turn);
            }
            if let Some(last) = last {
                let (state, code) = last.split_once(' ').unwrap_or((last, ""));
                row["lastTurn"] = serde_json::json!({"state": state});
                if !code.is_empty() {
                    row["lastTurn"]["outcomeCode"] = serde_json::json!(code);
                }
            }
            state.update(cx, |state, cx| {
                assert!(state.apply_cloud_sidebar_catalog(
                    &serde_json::json!({"accountId":"owner","organizationId":null,
                        "ownerId":"owner","projects":[]}),
                    &serde_json::json!({"accountId":"owner","organizationId":null,
                        "workspaces":[row]}),
                    cx,
                ));
            });
            state.read_with(cx, |state, cx| {
                let entries = intern_thread_entries(&z, state, state, |_| false, cx);
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].mark, mark, "{turn:?} {last:?}");
                assert_eq!(!working(entries).is_empty(), at_work, "{turn:?} {last:?}");
            });
        }
    }

    /// 2026-12-29: three threads whose computers were refused read "working"
    /// for two days, in Background work and in the thread opened beside.
    #[gpui::test]
    fn a_thread_whose_computer_was_refused_failed_and_says_why(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (send, _requests) = tokio::sync::mpsc::channel(1);
        let (_reply, receive) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::Controller::from_test_client(zuse_rpc::RpcClient::new(send, receive));
        let z = intern(serde_json::json!([{"chatId": "worker-1", "deviceId": "",
            "spaceId": "", "objective": "Audit titles", "followups": 0}]));
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.apply_cloud_account(serde_json::json!({"user":{"id":"owner"},"orgId":null}));
            state
                .cloud_intern_workspaces
                .insert(z.id.clone(), "home".into());
            state.interns = vec![z.clone()];
            state
        });
        cx.update(|cx| crate::computers::claim_this_computer(&state, cx));
        let thread = cx.new(|_| {
            let mut thread = AppState::new();
            thread.open_test_cloud_computer(crate::state::CloudTarget {
                controller,
                subject: "owner".into(),
                organization: None,
                workspace: "w1".into(),
                initial_session: "s1".into(),
            });
            thread
        });
        for (refused, mark) in [(false, ThreadMark::Working), (true, ThreadMark::Failed)] {
            let mut row = serde_json::json!({"workspaceId":"w1","projectId":"p",
                "state":"provisioning","desiredState":"ready","createdAt":1,"updatedAt":2,
                "initialSessionId":"s1","computerPurpose":"zapper-thread",
                "zapperThread":{"zapperId":"seo","coordinatorChatId":"intern-seo-0",
                    "workerChatId":"worker-1","name":"Audit titles"}});
            if refused {
                row["allocationRecovery"] = serde_json::json!({"state":"rejected",
                    "reason":"no-computer","retryAvailable":true,"operationId":"op"});
            }
            state.update(cx, |state, cx| {
                assert!(state.apply_cloud_sidebar_catalog(
                    &serde_json::json!({"accountId":"owner","organizationId":null,
                        "ownerId":"owner","projects":[]}),
                    &serde_json::json!({"accountId":"owner","organizationId":null,
                        "workspaces":[row]}),
                    cx,
                ));
            });
            state.read_with(cx, |state, cx| {
                let entries = intern_thread_entries(&z, state, state, |_| false, cx);
                assert_eq!(entries[0].mark, mark);
                assert_eq!(working(entries).is_empty(), refused);
            });
            assert_eq!(
                thread.read_with(cx, |thread, cx| thread.start_refused(cx)),
                refused.then_some("No computer is available right now")
            );
        }
    }
}
