//! One vocabulary for a Zapper thread on every surface (the sidebar, the
//! Overview's Threads list, the Threads tab, an issue's Owner and Thread
//! rows, desktop and web): its state mark, which colour that mark wears,
//! and the name it goes by.
use crate::ChatIndicator;
use crate::view::single_line;
use crate::zappers::{Zapper, ZapperIssue, ZapperIssueOwner, ZapperIssueStatus};

/// Where a thread stands, as one mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThreadMark {
    Working,
    NeedsYou,
    Failed,
    /// Waiting for a free slot; it has no chat yet.
    Queued,
    Done,
    /// Delegated, but no turn has run yet.
    NotStarted,
}

/// The shape a mark is drawn with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadGlyph {
    /// A filled dot.
    Dot,
    /// The clock glyph.
    Clock,
    /// The check glyph.
    Check,
    /// A hollow ring.
    Ring,
}

impl ThreadMark {
    pub const ALL: [Self; 6] = [
        Self::Working,
        Self::NeedsYou,
        Self::Failed,
        Self::Queued,
        Self::Done,
        Self::NotStarted,
    ];

    /// Stable key, shared with the web client.
    pub fn key(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::NeedsYou => "needsYou",
            Self::Failed => "failed",
            Self::Queued => "queued",
            Self::Done => "done",
            Self::NotStarted => "notStarted",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::NeedsYou => "Needs you",
            Self::Failed => "Failed",
            Self::Queued => "Queued",
            Self::Done => "Done",
            Self::NotStarted => "Not started",
        }
    }

    pub fn glyph(self) -> ThreadGlyph {
        match self {
            Self::Working | Self::NeedsYou | Self::Failed => ThreadGlyph::Dot,
            Self::Queued => ThreadGlyph::Clock,
            Self::Done => ThreadGlyph::Check,
            Self::NotStarted => ThreadGlyph::Ring,
        }
    }

    /// The issue status whose colour the mark wears, so a working thread
    /// reads like In progress and one waiting on you like Needs you. `None`
    /// is the theme's quiet grey (queued, not started).
    pub fn tone(self) -> Option<ZapperIssueStatus> {
        match self {
            Self::Working => Some(ZapperIssueStatus::InProgress),
            Self::NeedsYou => Some(ZapperIssueStatus::NeedsYou),
            Self::Failed => Some(ZapperIssueStatus::Blocked),
            Self::Done => Some(ZapperIssueStatus::Done),
            Self::Queued | Self::NotStarted => None,
        }
    }
}

/// A thread's mark. The start queue decides first (a queued thread has no
/// chat); then its chat's state, where `None` means no chat yet. A settled
/// chat is done once a turn has run (`started`).
pub fn thread_mark(queued: bool, indicator: Option<ChatIndicator>, started: bool) -> ThreadMark {
    match indicator {
        _ if queued => ThreadMark::Queued,
        None => ThreadMark::NotStarted,
        Some(ChatIndicator::Working) => ThreadMark::Working,
        Some(ChatIndicator::AwaitingInput) => ThreadMark::NeedsYou,
        Some(ChatIndicator::Errored) => ThreadMark::Failed,
        Some(ChatIndicator::Completed | ChatIndicator::Idle) if started => ThreadMark::Done,
        Some(ChatIndicator::Completed | ChatIndicator::Idle) => ThreadMark::NotStarted,
    }
}

/// The issue a thread works on: the one it owns, else one that lists it.
pub fn thread_issue<'a>(zapper: &'a Zapper, chat_id: &str) -> Option<&'a ZapperIssue> {
    let owns = |issue: &&ZapperIssue| {
        matches!(
            &issue.details.owner,
            Some(ZapperIssueOwner::Thread { chat_id: owner }) if owner == chat_id
        )
    };
    zapper.issues.iter().find(owns).or_else(|| {
        zapper
            .issues
            .iter()
            .find(|issue| issue.threads.iter().any(|thread| thread == chat_id))
    })
}

/// Longest objective shown as a name.
const OBJECTIVE_CHARS: usize = 80;

/// A thread's name: `CODE · issue title` for the issue it works on, else its
/// conversation's title, else its objective, else "Earlier thread" (a
/// released thread with no title).
pub fn thread_label(zapper: &Zapper, chat_id: &str, chat_title: Option<&str>) -> String {
    if let Some(issue) = thread_issue(zapper, chat_id) {
        let title = single_line(&issue.details.title);
        return match title.trim() {
            "" => issue.code(),
            title => format!("{} \u{b7} {title}", issue.code()),
        };
    }
    if let Some(title) = chat_title.map(single_line).filter(|title| {
        // A worker's first prompt is the handoff envelope; a chat named
        // from it says nothing, so fall through to the objective.
        let title = title.trim();
        !title.is_empty() && !title.starts_with(super::zapper_message::PREFIX)
    }) {
        return title;
    }
    zapper
        .workers
        .iter()
        .find(|worker| worker.chat_id == chat_id)
        .map(|worker| single_line(&worker.objective))
        .filter(|objective| !objective.trim().is_empty())
        .map(|objective| objective.chars().take(OBJECTIVE_CHARS).collect())
        .unwrap_or_else(|| "Earlier thread".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zappers::{ZapperIssueDetails, ZapperWorker};

    fn zapper() -> Zapper {
        let mut zapper: Zapper = serde_json::from_value(serde_json::json!({
            "id": "z", "revision": 1,
            "config": {
                "name": "Z", "purpose": "", "homeDeviceId": "local", "repositories": [],
                "coordinatorModel": {"harness": "mock", "model": null},
                "workerDeviceId": "local", "maxConcurrentWorkers": 1, "maxFollowups": 3
            },
            "status": "active", "coordinatorChatId": "zapper-z-0",
            "previousCoordinatorChats": [], "decisions": [], "workers": [],
        }))
        .unwrap();
        let worker = |chat: &str, objective: &str| ZapperWorker {
            chat_id: chat.into(),
            device_id: "local".into(),
            space_id: "repo".into(),
            objective: objective.into(),
            followups: 0,
            queue_position: None,
        };
        zapper.workers = vec![
            worker("owner", "Drop the card"),
            worker("lister", "List it"),
            worker("listed", "Only listed"),
            worker("loose", "Fix the\n  build"),
            worker("blank", "  "),
        ];
        let issue = |number: u32, title: &str, owner: Option<&str>, threads: &[&str]| ZapperIssue {
            id: format!("issue-{number}"),
            number,
            details: ZapperIssueDetails {
                title: title.into(),
                owner: owner.map(|chat| ZapperIssueOwner::Thread {
                    chat_id: chat.into(),
                }),
                ..Default::default()
            },
            created_at: 0,
            updated_at: 0,
            threads: threads.iter().map(|t| (*t).to_owned()).collect(),
            pull_requests: vec![],
            activity: vec![],
        };
        zapper.issues = vec![
            // Lists `owner` too, but `lister` owns it.
            issue(30, "Older issue", Some("lister"), &["owner", "lister"]),
            issue(26, "Drop the Needs you\n card", Some("owner"), &["owner"]),
            issue(31, "Listed only", None, &["listed"]),
            issue(7, " ", Some("blank"), &[]),
        ];
        zapper
    }

    /// ZAP-15: `CODE · issue title` on every surface, never the generated
    /// chat title, falling back to the thread title, then the objective.
    #[test]
    fn a_thread_is_named_by_its_issue_then_title_then_objective() {
        let zapper = zapper();
        let label = |chat: &str, title: Option<&str>| thread_label(&zapper, chat, title);
        assert_eq!(
            label("owner", Some("ZAP-26 in opcodehq/zuse")),
            "ZAP-26 \u{b7} Drop the Needs you card"
        );
        assert_eq!(label("lister", None), "ZAP-30 \u{b7} Older issue");
        assert_eq!(label("listed", Some("chat")), "ZAP-31 \u{b7} Listed only");
        assert_eq!(label("blank", Some("chat")), "ZAP-7");
        assert_eq!(label("loose", Some("Tidy  the notes")), "Tidy the notes");
        assert_eq!(label("loose", Some(" ")), "Fix the build");
        assert_eq!(
            label("loose", Some("[Message from Zapper Ops] Fix the build")),
            "Fix the build"
        );
        assert_eq!(label("loose", None), "Fix the build");
        assert_eq!(label("gone", None), "Earlier thread");
    }

    #[test]
    fn marks_follow_the_queue_then_the_chat() {
        use ChatIndicator as C;
        assert_eq!(
            thread_mark(true, Some(C::Working), true),
            ThreadMark::Queued
        );
        assert_eq!(thread_mark(true, None, false), ThreadMark::Queued);
        assert_eq!(thread_mark(false, None, false), ThreadMark::NotStarted);
        assert_eq!(
            thread_mark(false, Some(C::Working), false),
            ThreadMark::Working
        );
        assert_eq!(
            thread_mark(false, Some(C::AwaitingInput), true),
            ThreadMark::NeedsYou
        );
        assert_eq!(
            thread_mark(false, Some(C::Errored), true),
            ThreadMark::Failed
        );
        assert_eq!(thread_mark(false, Some(C::Idle), true), ThreadMark::Done);
        assert_eq!(
            thread_mark(false, Some(C::Completed), true),
            ThreadMark::Done
        );
        assert_eq!(
            thread_mark(false, Some(C::Idle), false),
            ThreadMark::NotStarted
        );
    }

    /// The owner's ask: working wears In progress yellow and needs you the
    /// Needs you orange, never the same colour; failed is Blocked red.
    #[test]
    fn marks_wear_the_issue_status_colours() {
        use ZapperIssueStatus as S;
        assert_eq!(ThreadMark::Working.tone(), Some(S::InProgress));
        assert_eq!(ThreadMark::NeedsYou.tone(), Some(S::NeedsYou));
        assert_eq!(ThreadMark::Failed.tone(), Some(S::Blocked));
        assert_eq!(ThreadMark::Done.tone(), Some(S::Done));
        assert_eq!(ThreadMark::Done.glyph(), ThreadGlyph::Check);
        assert_eq!(ThreadMark::Queued.glyph(), ThreadGlyph::Clock);
        assert_eq!(ThreadMark::NotStarted.glyph(), ThreadGlyph::Ring);
        let tones: Vec<_> = ThreadMark::ALL.iter().filter_map(|m| m.tone()).collect();
        for (i, a) in tones.iter().enumerate() {
            assert!(
                !tones[i + 1..].contains(a),
                "two marks share {a:?}'s colour"
            );
        }
    }

    /// The web client ports this file and checks itself against the same
    /// cases. `ZAPPER_PARITY_WRITE=1` rewrites them after a deliberate change.
    #[test]
    fn web_port_marks_and_names_threads_the_same() {
        use serde_json::json;
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/web-solid/src/features/zappers/thread-parity.json"
        );
        let indicators: [(Option<ChatIndicator>, &str); 6] = [
            (None, "none"),
            (Some(ChatIndicator::Working), "working"),
            (Some(ChatIndicator::AwaitingInput), "awaitingInput"),
            (Some(ChatIndicator::Errored), "errored"),
            (Some(ChatIndicator::Completed), "completed"),
            (Some(ChatIndicator::Idle), "idle"),
        ];
        let mut marks = Vec::new();
        for queued in [false, true] {
            for started in [false, true] {
                for (indicator, key) in indicators {
                    marks.push(json!({
                        "queued": queued, "status": key, "started": started,
                        "mark": thread_mark(queued, indicator, started).key(),
                    }));
                }
            }
        }
        let looks: serde_json::Map<String, serde_json::Value> = ThreadMark::ALL
            .iter()
            .map(|m| {
                let glyph = match m.glyph() {
                    ThreadGlyph::Dot => "dot",
                    ThreadGlyph::Clock => "clock",
                    ThreadGlyph::Check => "check",
                    ThreadGlyph::Ring => "ring",
                };
                let tone = m.tone().map(|s| serde_json::to_value(s).unwrap());
                (
                    m.key().to_owned(),
                    json!({ "label": m.label(), "glyph": glyph, "tone": tone }),
                )
            })
            .collect();
        let zapper = zapper();
        let labels: Vec<_> = [
            ("owner", Some("ZAP-26 in opcodehq/zuse")),
            ("lister", None),
            ("listed", Some("chat")),
            ("blank", Some("chat")),
            ("loose", Some("Tidy  the notes")),
            ("loose", Some(" ")),
            ("loose", Some("[Message from Zapper Ops] Fix the build")),
            ("loose", None),
            ("gone", None),
        ]
        .into_iter()
        .map(|(chat, title)| {
            json!({ "chatId": chat, "title": title, "label": thread_label(&zapper, chat, title) })
        })
        .collect();
        let expected = json!({
            "zapper": { "workers": zapper.workers, "issues": zapper.issues },
            "marks": marks,
            "looks": looks,
            "labels": labels,
        });
        let text = serde_json::to_string_pretty(&expected).unwrap() + "\n";
        if std::env::var_os("ZAPPER_PARITY_WRITE").is_some() {
            std::fs::write(path, &text).unwrap();
        }
        let on_disk = std::fs::read_to_string(path).unwrap_or_default();
        assert_eq!(
            on_disk, text,
            "thread-parity.json is stale; rerun with ZAPPER_PARITY_WRITE=1"
        );
    }
}
