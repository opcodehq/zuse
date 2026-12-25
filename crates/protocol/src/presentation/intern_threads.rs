//! One vocabulary for an Intern thread on every surface (the sidebar, the
//! Overview's Threads list, the Threads tab, an issue's Owner and Thread
//! rows, desktop and web): its state mark, which colour that mark wears,
//! and the name it goes by.
use crate::ChatIndicator;
use crate::interns::{Intern, InternIssue, InternIssueOwner, InternIssueStatus};
use crate::view::single_line;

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
    pub fn tone(self) -> Option<InternIssueStatus> {
        match self {
            Self::Working => Some(InternIssueStatus::InProgress),
            Self::NeedsYou => Some(InternIssueStatus::NeedsYou),
            Self::Failed => Some(InternIssueStatus::Blocked),
            Self::Done => Some(InternIssueStatus::Done),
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
pub fn thread_issue<'a>(intern: &'a Intern, chat_id: &str) -> Option<&'a InternIssue> {
    let owns = |issue: &&InternIssue| {
        matches!(
            &issue.details.owner,
            Some(InternIssueOwner::Thread { chat_id: owner }) if owner == chat_id
        )
    };
    intern.issues.iter().find(owns).or_else(|| {
        intern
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
pub fn thread_label(intern: &Intern, chat_id: &str, chat_title: Option<&str>) -> String {
    if let Some(issue) = thread_issue(intern, chat_id) {
        let title = single_line(&issue.details.title);
        return match title.trim() {
            "" => issue.code(),
            title => format!("{} \u{b7} {title}", issue.code()),
        };
    }
    let chat_title = chat_title.map(without_delegation_header);
    // One named from inside a header says nothing: the objective does.
    if let Some(title) = chat_title
        .map(single_line)
        .filter(|title| !title.trim().is_empty())
    {
        return title;
    }
    intern
        .workers
        .iter()
        .find(|worker| worker.chat_id == chat_id)
        .map(|worker| single_line(without_delegation_header(&worker.objective)))
        .filter(|objective| !objective.trim().is_empty())
        .map(|objective| objective.chars().take(OBJECTIVE_CHARS).collect())
        .unwrap_or_else(|| "Earlier thread".into())
}

/// Opens the prompt a thread delegated from a cloud conversation runs with:
/// it tells the thread's agent where the work came from. It is for the agent
/// only; no title, tab, panel or list ever shows it.
pub const DELEGATION_HEADER: &str = "[Delegated by cloud workspace ";

/// The prompt a delegated thread's agent receives: [`DELEGATION_HEADER`]
/// naming the delegating conversation, then the task.
pub fn delegated_prompt(workspace: &str, session: &str, task: &str) -> String {
    format!("{DELEGATION_HEADER}{workspace} session {session}]\n{task}")
}

/// What people read of a delegated thread's prompt or of a title named from
/// it: the task, without the [`DELEGATION_HEADER`] line and the Intern's
/// message header that may follow it. A title cut inside a header is all
/// header, so nothing is left.
pub fn without_delegation_header(text: &str) -> &str {
    super::intern_message::without_envelope(delegated_message(text))
}

/// The message a delegated prompt carries, with its Intern's header if it has
/// one: `text` without a leading [`DELEGATION_HEADER`] line.
pub fn delegated_message(text: &str) -> &str {
    let trimmed = text.trim_start();
    if !trimmed.starts_with(DELEGATION_HEADER) {
        return text;
    }
    match trimmed.split_once(']') {
        Some((_, rest)) => rest.trim_start(),
        None => "",
    }
}

#[cfg(test)]
mod delegation_tests {
    use super::*;

    #[test]
    fn thread_titles_never_show_the_delegation_header() {
        let prompt = delegated_prompt("w1", "s1", "Audit the sitemap\nDetails");
        assert!(prompt.starts_with(DELEGATION_HEADER));
        assert_eq!(
            without_delegation_header(&prompt),
            "Audit the sitemap\nDetails"
        );
        // Named from the prompt's first line, cut short.
        assert_eq!(
            without_delegation_header("[Delegated by cloud workspace w1 se"),
            ""
        );
        assert_eq!(without_delegation_header("Fix login"), "Fix login");

        // An Intern's task has the Intern's header under the first one.
        let sender = crate::presentation::intern_message::InternSender {
            intern_id: "seo".into(),
            chat_id: "intern-seo-0".into(),
            name: "seo ]\n\n agent".into(),
            avatar: None,
            activity: false,
            person: None,
        };
        let task = "Audit the sitemap\n\nDetails";
        let message = crate::presentation::intern_message::from_sender(&sender, task);
        let both = delegated_prompt("w1", "s1", &message);
        assert_eq!(delegated_message(&both), message);
        assert_eq!(without_delegation_header(&both), task);
        // As a title: one line, then cut at any length.
        let line = single_line(&both);
        assert_eq!(
            without_delegation_header(&line),
            "Audit the sitemap Details"
        );
        for cut in 0..=line.find("Audit").unwrap() {
            let title = without_delegation_header(&line[..cut]);
            assert!(
                !title.contains("Message from") && !title.contains("seo"),
                "{title}"
            );
        }

        let intern: Intern = serde_json::from_value(serde_json::json!({
            "id": "seo", "revision": 1,
            "config": {"name": "seo agent", "purpose": "", "homeDeviceId": "", "workerDeviceId": "",
                "repositories": [], "coordinatorModel": {"harness": "codex", "model": null},
                "maxConcurrentWorkers": 4, "maxFollowups": 3},
            "status": "active", "coordinatorChatId": "intern-seo-0",
            "previousCoordinatorChats": [], "decisions": [], "issues": [],
            "workers": [{"chatId": "w", "deviceId": "", "spaceId": "", "followups": 0,
                "objective": prompt}]
        }))
        .unwrap();
        for title in [
            Some("[Delegated by cloud workspace w1 session s1]"),
            Some("[Delegated by cloud workspace w1 se"),
            None,
        ] {
            assert_eq!(
                thread_label(&intern, "w", title),
                "Audit the sitemap Details"
            );
        }
        assert_eq!(
            thread_label(&intern, "w", Some("Sitemap audit")),
            "Sitemap audit"
        );
    }
}
