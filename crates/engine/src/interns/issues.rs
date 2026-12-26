//! Issue changes share the Intern receipt transaction and revision check.
use super::*;

pub(super) fn apply(
    intern: &mut Intern,
    command: &InternCommand,
    tx: &rusqlite::Transaction<'_>,
    actor: Option<&str>,
    coordinator: bool,
) -> Result<()> {
    let now = chrono::Utc::now().timestamp_millis();
    let intern_workers: Vec<String> = intern.workers.iter().map(|w| w.chat_id.clone()).collect();
    let mut notify = false;
    let mut reply: Option<String> = None;
    // Keep the exact selection for the recipients even though the timeline
    // groups the conversation under its original root.
    let mut selected = None;
    let mut changes: Vec<InternIssueChange> = vec![];
    let mut delivery: Option<InternIssueDelivery> = None;
    let mut asked_for: Option<String> = None;
    let (status, coordinator_chat) = (intern.status, intern.coordinator_chat_id.clone());
    let (id, kind, text) = match &command.action {
        InternAction::CreateIssue { issue_id, details } => {
            valid_id(issue_id)?;
            ensure!(
                !intern.issues.iter().any(|i| i.id == *issue_id),
                "issue already exists"
            );
            validate(intern, issue_id, details)?;
            let mut details = details.clone();
            if coordinator {
                ensure!(
                    !matches!(details.current_owner(), Some(InternIssueOwner::User)),
                    "create the issue for yourself, then hand it over with askUser"
                );
                ensure!(
                    matches!(
                        details.status,
                        InternIssueStatus::Backlog | InternIssueStatus::Todo
                    ),
                    "new issues start in backlog or todo; delegate moves one to inProgress"
                );
            }
            details.normalize(false);
            let number = intern
                .issues
                .iter()
                .map(|i| i.number)
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .context("issue numbers exhausted")?;
            notify = details.assigned && !details.status.terminal();
            intern.issues.push(InternIssue {
                id: issue_id.clone(),
                number,
                details,
                created_at: now,
                updated_at: now,
                threads: vec![],
                pull_requests: vec![],
                activity: vec![],
            });
            (issue_id, "created", "Created the issue".to_owned())
        }
        InternAction::EditIssue { issue_id, details } => {
            validate(intern, issue_id, details)?;
            let child_in_progress = intern.issues.iter().any(|i| {
                i.details.parent.as_deref() == Some(issue_id.as_str())
                    && i.details.status == InternIssueStatus::InProgress
            });
            let issue = find(intern, issue_id)?;
            let mut details = details.clone();
            if coordinator {
                transition(issue, &details, child_in_progress)?;
            }
            details.normalize(!issue.threads.is_empty());
            if issue.details == details {
                return Ok(());
            }
            notify = details.assigned && !details.status.terminal();
            let mut summary = vec![];
            let (before, after) = (issue.details.current_owner(), details.current_owner());
            if before != after {
                summary.push(match &after {
                    Some(owner) => format!("Owner: {}", owner_label(owner)),
                    None => "Removed owner".to_owned(),
                });
                if before == Some(InternIssueOwner::User) {
                    summary.push("Decision received".to_owned());
                }
                changes.push(change(
                    "owner",
                    before.as_ref().map(owner_value),
                    after.as_ref().map(owner_value),
                ));
            }
            if issue.details.status != details.status {
                // Reopening is how follow-ups on shipped work start: the
                // activity says so, and `new_request` reads it from there.
                if issue.details.status.terminal() && !details.status.terminal() {
                    summary.push("Reopened".to_owned());
                }
                summary.push(format!("Status changed to {}", details.status.label()));
                changes.push(change(
                    "status",
                    Some(wire(&issue.details.status)),
                    Some(wire(&details.status)),
                ));
            }
            if issue.details.priority != details.priority {
                summary.push(format!("Priority changed to {}", details.priority.label()));
                changes.push(change(
                    "priority",
                    Some(wire(&issue.details.priority)),
                    Some(wire(&details.priority)),
                ));
            }
            let old = &issue.details;
            if old.title != details.title {
                changes.push(change(
                    "title",
                    Some(old.title.clone()),
                    Some(details.title.clone()),
                ));
            }
            if old.due_date != details.due_date {
                changes.push(change(
                    "dueDate",
                    old.due_date.clone(),
                    details.due_date.clone(),
                ));
            }
            if old.labels != details.labels {
                let joined = |labels: &[String]| (!labels.is_empty()).then(|| labels.join(", "));
                changes.push(change(
                    "labels",
                    joined(&old.labels),
                    joined(&details.labels),
                ));
            }
            for (field, before, after) in [
                ("description", &old.description, &details.description),
                ("doneCriteria", &old.done_criteria, &details.done_criteria),
                ("outOfScope", &old.out_of_scope, &details.out_of_scope),
            ] {
                if before != after {
                    changes.push(change(field, None, None));
                }
            }
            if summary.is_empty() {
                summary.push("Updated issue details".into());
                if changes.is_empty() {
                    changes.push(change("details", None, None));
                }
            }
            issue.details = details;
            (issue_id, "updated", summary.join(" · "))
        }
        InternAction::LinkIssueThread { issue_id, chat_id } => {
            ensure!(
                intern.workers.iter().any(|w| w.chat_id == *chat_id),
                "thread must belong to this Intern"
            );
            let issue = find(intern, issue_id)?;
            // Handing your own open issue to a thread that already works in
            // that area is the same handoff as delegating a new thread, also
            // for a thread already linked to it (it reported blocked).
            let handoff = issue.details.current_owner() == Some(InternIssueOwner::Intern)
                && !issue.details.status.terminal();
            if issue.threads.contains(chat_id) && !handoff {
                return Ok(());
            }
            if handoff {
                hand_to_thread(issue, chat_id, &mut changes);
                (
                    issue_id,
                    "thread",
                    format!("Handed to thread {chat_id} · In progress"),
                )
            } else {
                issue.threads.push(chat_id.clone());
                changes.push(change("thread", None, Some(chat_id.clone())));
                (issue_id, "thread", format!("Linked thread {chat_id}"))
            }
        }
        InternAction::LinkIssuePullRequest {
            issue_id,
            url,
            title,
        } => {
            // Only canonical HTTPS GitHub PR links are admitted, never arbitrary
            // executable schemes, credentials, query parameters or fragments.
            let url = canonical_pr(url)?;
            ensure!(title.len() <= 500, "pull request title exceeds 500 bytes");
            let issue = find(intern, issue_id)?;
            if issue.pull_requests.iter().any(|pr| pr.url == url) {
                return Ok(());
            }
            notify = true;
            changes.push(change("pullRequest", None, Some(url.clone())));
            issue.pull_requests.push(InternIssuePullRequest {
                url: url.clone(),
                title: title.trim().to_owned(),
            });
            (
                issue_id,
                "pullRequest",
                format!("Linked pull request {url}"),
            )
        }
        InternAction::UnlinkIssueThread { issue_id, chat_id } => {
            let issue = find(intern, issue_id)?;
            if !issue.threads.contains(chat_id) {
                return Ok(());
            }
            issue.threads.retain(|id| id != chat_id);
            changes.push(change("thread", Some(chat_id.clone()), None));
            (issue_id, "thread", format!("Unlinked thread {chat_id}"))
        }
        InternAction::UnlinkIssuePullRequest { issue_id, url } => {
            let url = canonical_pr(url)?;
            let issue = find(intern, issue_id)?;
            if !issue.pull_requests.iter().any(|pr| pr.url == url) {
                return Ok(());
            }
            issue.pull_requests.retain(|pr| pr.url != url);
            changes.push(change("pullRequest", Some(url.clone()), None));
            (
                issue_id,
                "pullRequest",
                format!("Unlinked pull request {url}"),
            )
        }
        InternAction::CommentIssue {
            issue_id,
            text,
            reply_to,
        } => {
            ensure!(
                !text.trim().is_empty() && text.len() <= 65536,
                "comment must contain 1–65536 bytes"
            );
            // Only the owner's authenticated scope arrives without an actor;
            // coordinator and worker credentials always carry theirs.
            let person = actor.is_none() && !coordinator;
            let answered_since = issue_revision(tx, &intern.id, issue_id)?;
            let issue = find(intern, issue_id)?;
            let target = match reply_to {
                Some(parent) => Some(
                    issue
                        .activity
                        .iter()
                        .find(|a| a.id == *parent)
                        .cloned()
                        .context("reply target not found")?,
                ),
                None => None,
            };
            // Replies stay one level deep: answering a reply answers its thread.
            selected = reply_to.as_deref();
            reply = target
                .as_ref()
                .map(|t| t.reply_to.clone().unwrap_or_else(|| t.id.clone()));
            notify = true;
            let waiting = issue.details.status == InternIssueStatus::NeedsYou;
            if person {
                let recipient = recipient(
                    issue,
                    target.as_ref(),
                    waiting,
                    &intern_workers,
                    command.expected_revision,
                    answered_since,
                    &coordinator_chat,
                );
                delivery = match recipient {
                    Recipient::Thread(chat) => Some(route(
                        tx,
                        &command.intern_id,
                        status,
                        issue,
                        &intern_workers,
                        chat,
                    )?),
                    Recipient::Intern(reason) => Some(InternIssueDelivery {
                        chat_id: coordinator_chat.clone(),
                        state: InternIssueDeliveryState::Queued,
                        detail: Some(reason.into()),
                        reply: None,
                    }),
                    Recipient::None => None,
                };
            }
            // A person answering an issue that waits on them hands it back:
            // to the thread doing the work, else to the Intern.
            if !coordinator && waiting {
                match delivery.as_ref() {
                    // The thread the answer went to takes the issue back.
                    Some(d)
                        if d.state == InternIssueDeliveryState::Queued
                            && d.chat_id != coordinator_chat =>
                    {
                        hand_back(issue, &intern_workers, Some(&d.chat_id))
                    }
                    // Held from its thread: the Intern owns it, never that
                    // stopped thread or another one picked in its place.
                    Some(d) if d.state == InternIssueDeliveryState::Held => {
                        issue.details.owner = Some(InternIssueOwner::Intern);
                        issue.details.normalize(!issue.threads.is_empty());
                    }
                    // Left to the Intern, or no routing: the existing contract.
                    _ => hand_back(issue, &intern_workers, None),
                }
            }
            (issue_id, "comment", text.trim().to_owned())
        }
        InternAction::AskUser {
            issue_id,
            question,
            recommendation,
        } => {
            ensure!(
                !question.trim().is_empty() && question.len() <= 8192,
                "question must contain 1–8192 bytes"
            );
            let issue = find(intern, issue_id)?;
            ensure!(
                !issue.details.status.terminal(),
                "reopen the issue before asking about it"
            );
            // The question belongs to the thread that held the issue, if it
            // still works for this Intern; its answer goes straight back there.
            asked_for = match issue.details.current_owner() {
                Some(InternIssueOwner::Thread { chat_id }) if intern_workers.contains(&chat_id) => {
                    Some(chat_id)
                }
                _ => None,
            };
            let (before_owner, before_status) =
                (issue.details.current_owner(), issue.details.status);
            issue.details.owner = Some(InternIssueOwner::User);
            issue.details.normalize(!issue.threads.is_empty());
            if before_owner != issue.details.current_owner() {
                changes.push(change(
                    "owner",
                    before_owner.as_ref().map(owner_value),
                    Some("user".into()),
                ));
            }
            if before_status != issue.details.status {
                changes.push(change(
                    "status",
                    Some(wire(&before_status)),
                    Some(wire(&issue.details.status)),
                ));
            }
            notify = !coordinator;
            let text = match recommendation.as_deref().map(str::trim) {
                Some(r) if !r.is_empty() => {
                    format!("{}\n\nRecommendation: {r}", question.trim())
                }
                _ => question.trim().to_owned(),
            };
            (issue_id, "question", text)
        }
        InternAction::CloseIssue {
            issue_id,
            outcome,
            note,
        } => {
            ensure!(
                !note.trim().is_empty() && note.len() <= 8192,
                "say what happened in the note (1–8192 bytes)"
            );
            let issue = find(intern, issue_id)?;
            let (status, verb) = match outcome {
                InternIssueOutcome::Completed => (InternIssueStatus::Done, "Completed"),
                InternIssueOutcome::Merged => {
                    ensure!(
                        !issue.pull_requests.is_empty(),
                        "link the merged pull request before closing the issue as merged"
                    );
                    (InternIssueStatus::Done, "Merged")
                }
                InternIssueOutcome::Dropped => (InternIssueStatus::Canceled, "Dropped"),
            };
            if issue.details.status != status {
                changes.push(change(
                    "status",
                    Some(wire(&issue.details.status)),
                    Some(wire(&status)),
                ));
            }
            issue.details.status = status;
            notify = !coordinator;
            (issue_id, "closed", format!("{verb} · {}", note.trim()))
        }
        InternAction::Delegate {
            issue_id: Some(issue_id),
            worker,
            ..
        } => {
            let issue = find(intern, issue_id)?;
            ensure!(
                !issue.details.status.terminal(),
                "reopen the issue before starting work"
            );
            ensure!(
                issue.details.assigned,
                "assign the issue to this Intern before starting work"
            );
            hand_to_thread(issue, &worker.chat_id, &mut changes);
            (
                issue_id,
                "thread",
                format!("Started thread {} · In progress", worker.chat_id),
            )
        }
        _ => return Ok(()),
    };
    let issue = find(intern, id)?;
    issue.updated_at = now;
    let routed = delivery
        .as_ref()
        .filter(|d| d.chat_id != coordinator_chat)
        .map(|d| (d.chat_id.clone(), d.state, d.detail.clone()));
    if let Some((chat, InternIssueDeliveryState::Queued, _)) = &routed {
        let message = answer_message(issue, &text, selected);
        tx.execute(
            "INSERT INTO intern_outbox(id,intern,chat,action) VALUES(?1,?2,?3,?4)",
            params![
                answer_id(&command.command_id),
                command.intern_id,
                chat,
                serde_json::to_string(&InternAction::MessageWorker {
                    chat_id: chat.clone(),
                    text: message,
                    automatic: false,
                })?
            ],
        )?;
    }
    issue.activity.push(InternIssueActivity {
        actor: actor.map(str::to_owned),
        id: command.command_id.clone(),
        created_at: now,
        kind: kind.into(),
        text: text.clone(),
        reply_to: reply.clone(),
        delivery,
        thread: asked_for,
        changes,
    });
    if notify && !coordinator {
        // A reply carries what it answers, so the Intern can act without a lookup.
        let context = selected
            .and_then(|parent| issue.activity.iter().find(|a| a.id == parent))
            .map(|parent| {
                let quoted: String = parent.text.chars().take(280).collect();
                format!("\nIn reply to: {quoted}")
            })
            .unwrap_or_default();
        // Where the comment went rides the board's hidden `delivery`, not
        // this visible summary; the guide says not to relay a delivered one.
        let summary = format!(
            "{}: {}\n{}{}",
            issue.code(),
            issue.details.title,
            text,
            context
        );
        tx.execute(
            "INSERT INTO intern_events(id,intern,worker,kind,summary) VALUES(?1,?2,'','issueChanged',?3)",
            params![format!("issue-{}", command.command_id), intern.id, summary],
        )?;
    }
    Ok(())
}
/// The Intern as the coordinator prompt sees it. Issues carry only their recent
/// activity and a bounded description; storage keeps everything, and the
/// coordinator reads a full issue through `intern_issue`.
pub(super) fn coordinator_view(intern: &Intern) -> Result<serde_json::Value> {
    const RECENT_ACTIVITY: usize = 6;
    const ACTIVITY_TEXT: usize = 600;
    const DESCRIPTION: usize = 4000;
    let clip = |text: &str, max: usize| -> (String, bool) {
        if text.chars().count() > max {
            (
                format!("{}…", text.chars().take(max).collect::<String>()),
                true,
            )
        } else {
            (text.to_owned(), false)
        }
    };
    let mut view = serde_json::to_value(intern)?;
    // The purpose reaches the prompt as INSTRUCTIONS.md; once is enough.
    if let Some(config) = view["config"].as_object_mut() {
        config.remove("purpose");
    }
    view["issues"] = intern
        .issues
        .iter()
        .map(|issue| -> Result<serde_json::Value> {
            // Closed work is history: one line each keeps every turn's
            // prompt about the open board, not the archive.
            if issue.details.status.terminal() {
                return Ok(serde_json::json!({
                    "id": issue.id,
                    "code": issue.code(),
                    "title": issue.details.title,
                    "status": issue.details.status,
                }));
            }
            let mut details = serde_json::to_value(&issue.details)?;
            let (description, clipped) = clip(&issue.details.description, DESCRIPTION);
            details["description"] = serde_json::json!(description);
            let skip = issue.activity.len().saturating_sub(RECENT_ACTIVITY);
            let recent: Vec<_> = issue.activity[skip..]
                .iter()
                .map(|a| {
                    let mut a = a.clone();
                    a.text = clip(&a.text, ACTIVITY_TEXT).0;
                    a
                })
                .collect();
            let mut view = serde_json::json!({
                "id": issue.id,
                "code": issue.code(),
                "number": issue.number,
                "details": details,
                "descriptionClipped": clipped,
                "createdAt": issue.created_at,
                "updatedAt": issue.updated_at,
                "threads": issue.threads,
                "pullRequests": issue.pull_requests,
                "activityCount": issue.activity.len(),
                "recentActivity": recent,
            });
            // Its thread waits for a slot: the stored inProgress isn't running yet.
            if let Some(worker) = intern.issue_queued_worker(issue) {
                view["queued"] = serde_json::json!(true);
                view["queuePosition"] = serde_json::json!(worker.queue_position);
            }
            Ok(view)
        })
        .collect::<Result<Vec<_>>>()?
        .into();
    Ok(view)
}
/// The open issue linked to `chat` that holds a request the thread hasn't
/// seen yet, if any. That is a reopen (a status move out of done or canceled)
/// or a person's comment that didn't reach that thread itself, made after the
/// thread's last report on the issue and after the last request the Intern
/// sent it there. A coordinator message for such a request starts a fresh
/// follow-up budget; chasing the same request again does not. Order in the
/// activity log decides "after", never clocks.
pub(super) fn new_request(intern: &Intern, chat: &str) -> Option<String> {
    intern
        .issues
        .iter()
        .filter(|i| !i.details.status.terminal() && i.threads.iter().any(|t| t == chat))
        .find(|issue| {
            let seen = issue
                .activity
                .iter()
                .rposition(|a| {
                    (a.kind == "workerReport" && a.actor.as_deref() == Some(chat))
                        || is_request(a, chat)
                })
                .map_or(0, |at| at + 1);
            issue.activity[seen..]
                .iter()
                .any(|a| match a.kind.as_str() {
                    "updated" => a.changes.iter().any(|c| {
                        c.field == "status"
                            && matches!(c.before.as_deref(), Some("done" | "canceled"))
                            && !matches!(c.after.as_deref(), Some("done" | "canceled"))
                    }),
                    // The issue was handed to this thread (linkIssueThread).
                    "thread" => a
                        .changes
                        .iter()
                        .any(|c| c.field == "owner" && c.after.as_deref() == Some(chat)),
                    // Only the owner's comments arrive without an actor. One
                    // already handed to this thread is not news to it.
                    "comment" if a.actor.is_none() => !a.delivery.as_ref().is_some_and(|d| {
                        d.chat_id == chat
                            && !matches!(
                                d.state,
                                InternIssueDeliveryState::Held
                                    | InternIssueDeliveryState::Cancelled
                            )
                    }),
                    _ => false,
                })
        })
        .map(|issue| issue.id.clone())
}
/// The entry `record_request` leaves.
fn is_request(activity: &InternIssueActivity, chat: &str) -> bool {
    activity.kind == "thread" && activity.thread.as_deref() == Some(chat)
}
/// Notes on the issue that the Intern sent its thread the new request, which
/// also marks the request as seen for [`new_request`].
pub(super) fn record_request(
    intern: &mut Intern,
    issue_id: &str,
    chat: &str,
    command_id: &str,
    actor: Option<&str>,
) {
    let Some(issue) = intern.issues.iter_mut().find(|i| i.id == issue_id) else {
        return;
    };
    let now = chrono::Utc::now().timestamp_millis();
    issue.activity.push(InternIssueActivity {
        actor: actor.map(str::to_owned),
        id: format!("request-{command_id}"),
        created_at: now,
        kind: "thread".into(),
        text: format!("Sent the new request to thread {chat}"),
        thread: Some(chat.to_owned()),
        ..Default::default()
    });
    issue.updated_at = now;
}
/// Status moves the coordinator may make itself. Each one needs the evidence
/// that makes it true, so the board can't drift ahead of the work.
/// A parent issue is in progress while one of its children is.
fn transition(
    issue: &InternIssue,
    next: &InternIssueDetails,
    child_in_progress: bool,
) -> Result<()> {
    let before = &issue.details;
    if next.status != before.status {
        ensure!(
            !next.status.terminal(),
            "use closeIssue with completed, merged or dropped and a note"
        );
        match next.status {
            InternIssueStatus::InReview => ensure!(
                !issue.pull_requests.is_empty(),
                "link the pull request before moving the issue to inReview"
            ),
            InternIssueStatus::InProgress => ensure!(
                matches!(next.current_owner(), Some(InternIssueOwner::Intern))
                    || !issue.threads.is_empty()
                    || child_in_progress,
                "an issue is inProgress only while a thread works on it: delegate {{issueId: \"{}\"}} or linkIssueThread it to a thread already working in that area (either moves it to inProgress for you), or, for a parent issue, start a thread on one of its child issues (details.parent: \"{}\") first",
                issue.id,
                issue.id
            ),
            InternIssueStatus::NeedsYou => {
                bail!("hand the issue to the user with askUser")
            }
            _ => {}
        }
    }
    ensure!(
        next.current_owner() == before.current_owner()
            || next.current_owner() != Some(InternIssueOwner::User),
        "hand the issue to the user with askUser"
    );
    ensure!(
        before.done_criteria.trim().is_empty() || !next.done_criteria.trim().is_empty(),
        "keep the issue's doneCriteria; edit it rather than clearing it"
    );
    Ok(())
}
/// The user answered: the thread their answer went to takes the issue back,
/// else the newest linked thread still working for the Intern, else the Intern.
fn hand_back(issue: &mut InternIssue, workers: &[String], routed: Option<&str>) {
    let thread = routed.map(str::to_owned).or_else(|| {
        issue
            .threads
            .iter()
            .rev()
            .find(|id| workers.contains(id))
            .cloned()
    });
    issue.details.owner = Some(match thread {
        Some(chat_id) => InternIssueOwner::Thread { chat_id },
        None => InternIssueOwner::Intern,
    });
    issue.details.normalize(!issue.threads.is_empty());
}
fn owner_label(owner: &InternIssueOwner) -> String {
    match owner {
        InternIssueOwner::Intern => "Intern".into(),
        InternIssueOwner::User => "You".into(),
        // Clients swap a thread's chat id for its title.
        InternIssueOwner::Thread { chat_id } => chat_id.clone(),
    }
}
/// An owner as a change value: `user`, `zapper` (the Intern itself, by the
/// stored name older apps read), or the thread's chat id.
fn owner_value(owner: &InternIssueOwner) -> String {
    match owner {
        InternIssueOwner::Intern => "zapper".into(),
        InternIssueOwner::User => "user".into(),
        InternIssueOwner::Thread { chat_id } => chat_id.clone(),
    }
}
/// A status or priority by its wire name.
fn wire(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}
/// Make `chat` the issue's owner and move it to inProgress, recording each change.
fn hand_to_thread(issue: &mut InternIssue, chat: &str, changes: &mut Vec<InternIssueChange>) {
    let (before_owner, before_status) = (issue.details.current_owner(), issue.details.status);
    let linked = issue.threads.iter().any(|t| t == chat);
    if !linked {
        issue.threads.push(chat.to_owned());
    }
    issue.details.owner = Some(InternIssueOwner::Thread {
        chat_id: chat.to_owned(),
    });
    issue.details.status = InternIssueStatus::InProgress;
    issue.details.normalize(true);
    if !linked {
        changes.push(change("thread", None, Some(chat.to_owned())));
    }
    changes.push(change(
        "owner",
        before_owner.as_ref().map(owner_value),
        Some(chat.to_owned()),
    ));
    if before_status != InternIssueStatus::InProgress {
        changes.push(change(
            "status",
            Some(wire(&before_status)),
            Some(wire(&issue.details.status)),
        ));
    }
}

fn change(field: &str, before: Option<String>, after: Option<String>) -> InternIssueChange {
    InternIssueChange {
        field: field.into(),
        before,
        after,
    }
}

/// Outbox and transcript message id of a person's comment sent to a thread.
const ANSWER: &str = ":answer";
pub(super) fn answer_id(comment: &str) -> String {
    format!("{comment}{ANSWER}")
}
/// Who a person's comment goes to.
#[derive(Debug, PartialEq, Eq)]
enum Recipient {
    /// One thread, named explicitly by what the person answered.
    Thread(String),
    /// The Intern decides, and the comment says why.
    Intern(&'static str),
    /// An ordinary comment: the Intern hears about it as before.
    None,
}
/// A comment reaches a thread directly only when it answers that thread
/// explicitly: a reply to something the thread wrote, or an answer to the
/// open question asked for it. Nothing else is guessed.
fn recipient(
    issue: &InternIssue,
    target: Option<&InternIssueActivity>,
    waiting: bool,
    workers: &[String],
    expected: Option<u32>,
    changed: Option<u32>,
    coordinator: &str,
) -> Recipient {
    let question = |q: &InternIssueActivity| {
        let newest = issue.activity.iter().rev().find(|a| a.kind == "question");
        if !waiting {
            return Recipient::None;
        }
        if newest.map(|n| &n.id) != Some(&q.id) {
            return Recipient::Intern(
                "A newer question replaced this one, so the Intern routes your answer",
            );
        }
        match (&q.thread, expected) {
            (Some(_), None) => Recipient::Intern(
                "Routing an answer to its thread needs the issue revision you answered, so the Intern routes this one",
            ),
            (Some(chat), Some(e)) if changed.is_none_or(|c| e >= c) => {
                Recipient::Thread(chat.clone())
            }
            (Some(_), Some(_)) => Recipient::Intern(
                "The issue changed after you opened it, so the Intern routes your answer",
            ),
            (None, _) => Recipient::Intern(
                "No single thread is tied to this question, so the Intern routes your answer",
            ),
        }
    };
    match target {
        Some(t) => match t.actor.as_deref() {
            Some(actor)
                if actor != coordinator
                    && (t.kind == "workerReport"
                        || issue.threads.iter().any(|c| c == actor)
                        || workers.iter().any(|c| c == actor)) =>
            {
                Recipient::Thread(actor.to_owned())
            }
            _ if t.kind == "question" => question(t),
            _ => Recipient::None,
        },
        None if waiting => match issue.activity.iter().rev().find(|a| a.kind == "question") {
            Some(q) => question(q),
            None => Recipient::Intern(
                "No single thread is tied to this question, so the Intern routes your answer",
            ),
        },
        None => Recipient::None,
    }
}
/// Whether `chat` may receive a person's comment now: never a closed issue,
/// a stopped or archived Intern, a thread that left the Intern or the issue,
/// or a thread the person stopped. Held comments stay on the issue.
fn route(
    db: &Connection,
    intern_id: &str,
    status: InternStatus,
    issue: &InternIssue,
    workers: &[String],
    chat: String,
) -> Result<InternIssueDelivery> {
    let reason = hold_reason(db, intern_id, status, issue, workers, &chat)?;
    Ok(InternIssueDelivery {
        chat_id: chat,
        state: if reason.is_some() {
            InternIssueDeliveryState::Held
        } else {
            InternIssueDeliveryState::Queued
        },
        detail: reason.map(str::to_owned),
        reply: None,
    })
}
fn hold_reason(
    db: &Connection,
    intern_id: &str,
    status: InternStatus,
    issue: &InternIssue,
    workers: &[String],
    chat: &str,
) -> Result<Option<&'static str>> {
    if issue.details.status.terminal() {
        return Ok(Some("This issue is closed"));
    }
    match status {
        InternStatus::Stopped => return Ok(Some("The Intern is stopped")),
        InternStatus::Archived => return Ok(Some("The Intern is archived")),
        InternStatus::Active | InternStatus::Paused => {}
    }
    if !workers.iter().any(|w| w == chat) {
        return Ok(Some("This thread no longer works for the Intern"));
    }
    if !issue.threads.iter().any(|t| t == chat) {
        return Ok(Some("This thread is no longer linked to the issue"));
    }
    let hold: Option<String> = db
        .query_row(
            "SELECT reason FROM intern_worker_holds WHERE intern=?1 AND chat=?2",
            params![intern_id, chat],
            |r| r.get(0),
        )
        .optional()?;
    if hold.as_deref().map(HoldSource::of) == Some(HoldSource::User) {
        return Ok(Some(
            "You stopped this thread. Continue it from its conversation first",
        ));
    }
    Ok(None)
}
/// The revision at which an issue's details last changed, when tracked.
fn issue_revision(db: &Connection, intern: &str, issue: &str) -> Result<Option<u32>> {
    Ok(db
        .query_row(
            "SELECT revision FROM intern_targets WHERE intern=?1 AND target=?2",
            params![intern, issue_target(issue)],
            |r| r.get(0),
        )
        .optional()?)
}
/// What the thread reads: who answered, where, and what they answered.
fn answer_message(issue: &InternIssue, text: &str, reply: Option<&str>) -> String {
    let quoted = reply
        .and_then(|id| issue.activity.iter().find(|a| a.id == id))
        .map(|a| {
            let quoted: String = a.text.chars().take(280).collect();
            format!("\n\nIn reply to: {quoted}")
        })
        .unwrap_or_default();
    format!(
        "The person replied on {} \"{}\":\n\n{}{}",
        issue.code(),
        issue.details.title,
        text.trim(),
        quoted
    )
}
/// Refresh routed comments from the outbox: queued, retrying, sent, or
/// answered once a report was correlated to the delivered message.
pub(super) fn mark_deliveries(db: &Connection, intern: &mut Intern) -> Result<()> {
    use std::collections::{HashMap, HashSet};
    let coordinators: Vec<String> = std::iter::once(intern.coordinator_chat_id.clone())
        .chain(intern.previous_coordinator_chats.iter().cloned())
        .collect();
    let routed = |d: &InternIssueDelivery| d.state != InternIssueDeliveryState::Held;
    let entries = || {
        intern
            .issues
            .iter()
            .flat_map(|i| &i.activity)
            .filter(|a| a.delivery.as_ref().is_some_and(routed))
    };
    if entries().next().is_none() {
        return Ok(());
    }
    // A fixed number of queries per Intern, whatever its history.
    let outbox: HashMap<String, (String, Option<String>)> = db
        .prepare_cached(
            "SELECT id,phase,error FROM intern_outbox WHERE intern=?1 AND id LIKE '%:answer'",
        )?
        .query_map([&intern.id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect::<rusqlite::Result<_>>()?;
    let to_intern: Vec<String> = entries()
        .filter(|a| {
            a.delivery
                .as_ref()
                .is_some_and(|d| coordinators.contains(&d.chat_id))
        })
        .map(|a| format!("issue-{}", a.id))
        .collect();
    let mut acknowledged: HashSet<String> = HashSet::new();
    let mut notified: HashSet<String> = HashSet::new();
    if !to_intern.is_empty() {
        acknowledged = db
            .prepare_cached(
                "SELECT id FROM intern_events WHERE intern=?1 AND id LIKE 'issue-%' AND acknowledged<>0",
            )?
            .query_map([&intern.id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let wanted: Vec<String> = to_intern
            .iter()
            .flat_map(|event| {
                coordinators
                    .iter()
                    .map(move |chat| super::supervision::event_id(&[chat, event]))
            })
            .collect();
        for chunk in wanted.chunks(400) {
            let sql = format!(
                "SELECT id FROM intern_notifications WHERE id IN ({})",
                vec!["?"; chunk.len()].join(",")
            );
            let mut stmt = db.prepare(&sql)?;
            for id in
                stmt.query_map(rusqlite::params_from_iter(chunk), |r| r.get::<_, String>(0))?
            {
                notified.insert(id?);
            }
        }
    }
    let paused = intern.status == InternStatus::Paused;
    for issue in &mut intern.issues {
        let ids: HashSet<String> = issue.activity.iter().map(|a| a.id.clone()).collect();
        for entry in &mut issue.activity {
            let Some(delivery) = entry.delivery.as_mut().filter(|d| routed(d)) else {
                continue;
            };
            if coordinators.contains(&delivery.chat_id) {
                // The Intern hears through its event; it's sent once the
                // Intern was woken with it or acknowledged it.
                let event = format!("issue-{}", entry.id);
                let woken = coordinators
                    .iter()
                    .any(|chat| notified.contains(&super::supervision::event_id(&[chat, &event])));
                if acknowledged.contains(&event) || woken {
                    delivery.state = InternIssueDeliveryState::Sent;
                } else if paused {
                    delivery.state = InternIssueDeliveryState::Queued;
                }
                continue;
            }
            let Some((phase, error)) = outbox.get(&answer_id(&entry.id)).cloned() else {
                continue;
            };
            (delivery.state, delivery.detail) = match phase.as_str() {
                "pending" => (
                    InternIssueDeliveryState::Queued,
                    paused.then(|| "Waiting for the Intern to resume".to_owned()),
                ),
                "sending" if error.is_some() => (InternIssueDeliveryState::Retrying, error),
                "sending" => (InternIssueDeliveryState::Queued, None),
                "sent" | "settled" if delivery.reply.as_ref().is_some_and(|r| ids.contains(r)) => {
                    (InternIssueDeliveryState::Answered, None)
                }
                "sent" | "settled" => (InternIssueDeliveryState::Sent, None),
                _ => (
                    InternIssueDeliveryState::Cancelled,
                    Some(error.unwrap_or_else(|| "Stopped before it was sent".into())),
                ),
            };
        }
    }
    Ok(())
}
/// Recheck a routed comment just before it goes out: the issue, Intern or
/// thread may have changed since it was queued.
pub(super) fn answer_hold(
    db: &Connection,
    intern: &Intern,
    outbox: &str,
) -> Result<Option<String>> {
    let Some(comment) = outbox.strip_suffix(ANSWER) else {
        return Ok(None);
    };
    let workers: Vec<String> = intern.workers.iter().map(|w| w.chat_id.clone()).collect();
    for issue in &intern.issues {
        if let Some(chat) = issue
            .activity
            .iter()
            .find(|a| a.id == comment)
            .and_then(|a| a.delivery.as_ref())
            .map(|d| d.chat_id.clone())
        {
            return Ok(
                hold_reason(db, &intern.id, intern.status, issue, &workers, &chat)?
                    .map(str::to_owned),
            );
        }
    }
    Ok(Some("The comment is no longer on the issue".into()))
}
/// The person's comment a finished turn answered: the transcript message
/// that started the turn ending at `turn`. `None` while the transcript
/// hasn't caught up to that turn; `Some(None)` when another message started it.
pub(super) fn answered_message(
    entries: &[zuse_model::SessionMessageEntry],
    turn: &str,
) -> Option<Option<String>> {
    let end = entries.iter().position(|e| e.id == turn)?;
    Some(
        entries[..end]
            .iter()
            .rev()
            .find(|e| e.role == zuse_model::MessageRole::User)
            .map(|e| e.id.clone())
            .filter(|id| id.ends_with(ANSWER)),
    )
}
impl Interns {
    /// Whether `chat` was sent a routed comment that no report answers yet:
    /// only then is a finished turn worth matching against its transcript.
    pub(super) fn unanswered(&self, intern: &str, chat: &str) -> Result<bool> {
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let sent: Vec<String> = db
            .prepare_cached(
                "SELECT id FROM intern_outbox WHERE intern=?1 AND chat=?2 AND id LIKE '%:answer' AND phase IN ('sent','settled')",
            )?
            .query_map(params![intern, chat], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if sent.is_empty() {
            return Ok(false);
        }
        let state: Option<String> = db
            .query_row("SELECT state FROM interns WHERE id=?1", [intern], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(state) = state else {
            return Ok(false);
        };
        let intern: Intern = serde_json::from_str(&state)?;
        Ok(intern.issues.iter().flat_map(|i| &i.activity).any(|a| {
            sent.iter()
                .any(|id| id.strip_suffix(ANSWER) == Some(a.id.as_str()))
                && a.delivery.as_ref().is_some_and(|d| d.reply.is_none())
        }))
    }
    /// Match a finished turn to the routed comment whose message started it,
    /// by transcript identity alone. `Ok(false)`: it answers none.
    pub(super) fn correlate(
        &self,
        intern: &str,
        chat: &str,
        report: &str,
        started: Option<&str>,
    ) -> Result<bool> {
        let Some(message) = started else {
            return Ok(false);
        };
        let delivered = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?
            .query_row(
                "SELECT 1 FROM intern_outbox WHERE id=?1 AND intern=?2 AND chat=?3 AND phase IN ('sent','settled')",
                params![message, intern, chat],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !delivered {
            return Ok(false);
        }
        self.link_answer(intern, chat, report, message)?;
        Ok(true)
    }
    /// Record that `report` answers the comment delivered as `message`, and
    /// nest the report under it if it's already posted. A recorded answer is
    /// never replaced, so a reread or replay can't move a reply.
    pub(super) fn link_answer(
        &self,
        intern_id: &str,
        chat: &str,
        report: &str,
        message: &str,
    ) -> Result<()> {
        let comment = message
            .strip_suffix(ANSWER)
            .context("not a routed comment")?;
        let mut db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let tx = db.transaction()?;
        let delivered = tx
            .query_row(
                "SELECT 1 FROM intern_outbox WHERE id=?1 AND intern=?2 AND chat=?3 AND phase IN ('sent','settled')",
                params![message, intern_id, chat],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        ensure!(delivered, "that comment was not delivered to this thread");
        let state: String =
            tx.query_row("SELECT state FROM interns WHERE id=?1", [intern_id], |r| {
                r.get(0)
            })?;
        let mut intern: Intern = serde_json::from_str(&state)?;
        let before = intern.clone();
        for issue in &mut intern.issues {
            let Some(entry) = issue.activity.iter_mut().find(|a| a.id == comment) else {
                continue;
            };
            let root = entry.reply_to.clone().unwrap_or_else(|| entry.id.clone());
            let Some(delivery) = entry.delivery.as_mut().filter(|d| d.chat_id == chat) else {
                continue;
            };
            if delivery.reply.is_some() {
                continue;
            }
            delivery.reply = Some(report.to_owned());
            if let Some(posted) = issue.activity.iter_mut().find(|a| {
                a.id == report && a.actor.as_deref() == Some(chat) && a.reply_to.is_none()
            }) {
                posted.reply_to = Some(root);
            }
        }
        let changed = intern != before;
        if changed {
            intern.revision = intern
                .revision
                .checked_add(1)
                .context("Intern revision exhausted")?;
            record_changes(&tx, &before, &intern)?;
            tx.execute(
                "UPDATE interns SET state=?2 WHERE id=?1",
                params![intern.id, serde_json::to_string(&intern)?],
            )?;
        }
        tx.commit()?;
        if changed {
            self.inner.changed.send_modify(|n| *n = n.wrapping_add(1));
        }
        Ok(())
    }
}
/// Turns already found to answer no routed comment, so the transcript isn't
/// reread every pass. Memory only: after a restart a turn is checked once more.
static CHECKED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub(super) fn checked_turn(report: &str) -> bool {
    CHECKED
        .lock()
        .is_ok_and(|seen| seen.iter().any(|r| r == report))
}
pub(super) fn remember_turn(report: &str) {
    if let Ok(mut seen) = CHECKED.lock() {
        if seen.len() >= 1024 {
            seen.remove(0);
        }
        seen.push(report.to_owned());
    }
}
fn find<'a>(intern: &'a mut Intern, id: &str) -> Result<&'a mut InternIssue> {
    intern
        .issues
        .iter_mut()
        .find(|i| i.id == id)
        .context("issue not found")
}
fn validate(intern: &Intern, id: &str, details: &InternIssueDetails) -> Result<()> {
    ensure!(
        !details.title.trim().is_empty() && details.title.len() <= 500,
        "issue title must contain 1–500 bytes"
    );
    ensure!(
        details.description.len() <= 1024 * 1024,
        "description exceeds 1 MiB"
    );
    ensure!(
        details.labels.len() <= 32
            && details
                .labels
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 80),
        "invalid issue labels"
    );
    if let Some(date) = &details.due_date {
        ensure!(
            date.len() == 10 && chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok(),
            "due date must be YYYY-MM-DD"
        );
    }
    ensure!(
        !details.relations.iter().any(|r| r == id),
        "relations must reference other issues, not the issue itself"
    );
    let unknown: Vec<&str> = details
        .relations
        .iter()
        .filter(|r| !intern.issues.iter().any(|i| i.id == **r))
        .map(String::as_str)
        .collect();
    ensure!(
        unknown.is_empty(),
        "relations must reference existing issues in this Intern; unknown: {}. Create those issues first (createIssue, one command each), then add the relation with editIssue, or leave relations empty for now",
        unknown.join(", ")
    );
    if let Some(InternIssueOwner::Thread { chat_id }) = &details.owner {
        ensure!(
            intern.workers.iter().any(|w| w.chat_id == *chat_id),
            "an owning thread must belong to this Intern"
        );
    }
    if let Some(parent) = &details.parent {
        ensure!(parent != id, "an issue can't be its own parent");
        ensure!(
            intern.issues.iter().any(|i| i.id == *parent),
            "parent issue {parent} doesn't exist yet: create it first (createIssue), then create or edit this issue with details.parent"
        );
    }
    ensure!(
        details.done_criteria.len() <= 65536 && details.out_of_scope.len() <= 65536,
        "doneCriteria and outOfScope are limited to 64 KiB each"
    );
    Ok(())
}
fn canonical_pr(input: &str) -> Result<String> {
    let path = input
        .trim()
        .strip_prefix("https://github.com/")
        .context("use an HTTPS GitHub pull request URL")?
        .trim_end_matches('/');
    let parts: Vec<_> = path.split('/').collect();
    ensure!(
        parts.len() == 4
            && parts[2] == "pull"
            && parts[3].parse::<u64>().is_ok_and(|n| n > 0)
            && parts[..2].iter().all(|s| !s.is_empty()
                && *s != "."
                && *s != ".."
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))),
        "invalid GitHub pull request URL"
    );
    Ok(format!("https://github.com/{path}"))
}

/// The status line a thread's final report starts with.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReportStatus {
    Done,
    Blocked,
}
/// Reads `Status: done` / `Status: blocked` (or `needs-decision`) from the
/// first lines of a report. Free-form reports carry no status.
pub(super) fn report_status(summary: &str) -> Option<ReportStatus> {
    summary.lines().take(5).find_map(|line| {
        let value = line
            .trim()
            .trim_start_matches(['*', '#', ' '])
            .strip_prefix("Status:")
            .or_else(|| line.trim().strip_prefix("status:"))?
            .trim()
            .trim_matches('*')
            .to_ascii_lowercase();
        if value.starts_with("done") {
            Some(ReportStatus::Done)
        } else if value.starts_with("blocked") || value.starts_with("needs") {
            Some(ReportStatus::Blocked)
        } else {
            None
        }
    })
}
/// Deduplicated worker reports are also persisted in every linked issue. A
/// report never claims the objective is done; failures surface as blockers.
pub(super) fn report(tx: &rusqlite::Transaction<'_>, event: &InternEvent) -> Result<()> {
    let state: String = tx.query_row(
        "SELECT state FROM interns WHERE id=?1",
        [&event.intern_id],
        |r| r.get(0),
    )?;
    let mut intern: Intern = serde_json::from_str(&state)?;
    let before = intern.clone();
    let mut changed = false;
    for issue in &mut intern.issues {
        if !issue.threads.contains(&event.worker_chat_id) {
            continue;
        }
        // Nested under the routed comment whose message started this turn.
        let reply_to = issue
            .activity
            .iter()
            .find(|a| {
                a.delivery.as_ref().is_some_and(|d| {
                    d.chat_id == event.worker_chat_id
                        && d.reply.as_deref() == Some(event.id.as_str())
                })
            })
            .map(|a| a.reply_to.clone().unwrap_or_else(|| a.id.clone()));
        let now = chrono::Utc::now().timestamp_millis();
        issue.activity.push(InternIssueActivity {
            actor: Some(event.worker_chat_id.clone()),
            id: event.id.clone(),
            created_at: now,
            kind: "workerReport".into(),
            text: format!(
                "{}\n{}",
                match event.kind.as_str() {
                    "settled" => "Worker update",
                    "failed" => "Worker failed",
                    "interrupted" => "Worker interrupted",
                    "needsInput" => "Worker needs input",
                    _ => "Worker update",
                },
                event.summary
            ),
            reply_to,
            ..Default::default()
        });
        issue.updated_at = now;
        let reported = report_status(&event.summary);
        if !issue.details.status.terminal()
            && issue.details.status != InternIssueStatus::NeedsYou
            && (matches!(
                event.kind.as_str(),
                "failed" | "interrupted" | "needsInput" | "bindingPending"
            ) || matches!(reported, Some(ReportStatus::Blocked)))
        {
            // A blocked thread hands the issue back to the Intern to unblock.
            issue.details.status = InternIssueStatus::Blocked;
            issue.details.owner = Some(InternIssueOwner::Intern);
            issue.details.normalize(true);
        }
        changed = true;
    }
    if changed {
        intern.revision = intern
            .revision
            .checked_add(1)
            .context("Intern revision exhausted")?;
        record_changes(tx, &before, &intern)?;
        tx.execute(
            "UPDATE interns SET state=?2 WHERE id=?1",
            params![intern.id, serde_json::to_string(&intern)?],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interns::tests::{command, config, create, worker};
    fn details() -> InternIssueDetails {
        InternIssueDetails {
            title: "Ship the fix".into(),
            description: "Pass acceptance".into(),
            assigned: true,
            ..Default::default()
        }
    }
    fn issue(store: &Interns) -> InternIssue {
        store.get("release").unwrap().issues[0].clone()
    }
    fn add(store: &Interns) {
        store
            .command(command(
                "release",
                "issue",
                InternAction::CreateIssue {
                    issue_id: "fix".into(),
                    details: details(),
                },
            ))
            .unwrap();
    }
    #[test]
    fn issues_saved_before_owners_read_assigned_as_the_intern() {
        let legacy: InternIssueDetails = serde_json::from_str(
            r#"{"title":"Old","description":"","assigned":true,"dueDate":null}"#,
        )
        .unwrap();
        assert_eq!(legacy.current_owner(), Some(InternIssueOwner::Intern));
        assert!(legacy.done_criteria.is_empty());
    }
    #[test]
    fn issues_persist_with_receipts_and_reject_stale_edits() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");
        add(&store);
        let rev = store.get("release").unwrap().revision;
        let mut changed = details();
        changed.status = InternIssueStatus::InReview;
        let mut edit = command(
            "release",
            "edit",
            InternAction::EditIssue {
                issue_id: "fix".into(),
                details: changed.clone(),
            },
        );
        edit.expected_revision = Some(rev);
        let result = store.command(edit.clone()).unwrap();
        let mut stale = edit.clone();
        stale.command_id = "stale".into();
        assert!(store.command(stale).is_err());
        assert_eq!(issue(&store).details.status, InternIssueStatus::InReview);
        drop(store);
        let store = Interns::open(dir.path(), "local").unwrap();
        assert_eq!(store.command(edit).unwrap(), result);
        assert_eq!(issue(&store).number, 1);
        assert_eq!(issue(&store).activity.len(), 2);
        assert_eq!(store.events("release").unwrap().len(), 2);
    }
    #[test]
    fn invalid_links_and_delegations_do_not_partially_mutate_issues() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");
        add(&store);
        let before = store.get("release").unwrap();
        assert!(
            store
                .command(command(
                    "release",
                    "bad-thread",
                    InternAction::LinkIssueThread {
                        issue_id: "fix".into(),
                        chat_id: "foreign".into()
                    }
                ))
                .is_err()
        );
        for url in [
            "javascript:alert(1)",
            "https://github.com/a/b/pull/0",
            "https://github.com/../b/pull/2",
            "https://github.com/a/b/pull/2?token=x",
        ] {
            assert!(
                store
                    .command(command(
                        "release",
                        "bad-pr",
                        InternAction::LinkIssuePullRequest {
                            issue_id: "fix".into(),
                            url: url.into(),
                            title: "PR".into()
                        }
                    ))
                    .is_err()
            );
        }
        let mut outside = worker();
        outside.space_id = "outside".into();
        assert!(
            store
                .command(command(
                    "release",
                    "bad-delegate",
                    InternAction::Delegate {
                        issue_id: Some("fix".into()),
                        worker: outside,
                        model: config().coordinator_model,
                        reasoning: None,
                        base: "main".into()
                    }
                ))
                .is_err()
        );
        assert_eq!(store.get("release").unwrap(), before);
        assert!(store.outbox().unwrap().is_empty());
        store
            .command(command(
                "release",
                "pr",
                InternAction::LinkIssuePullRequest {
                    issue_id: "fix".into(),
                    url: "https://github.com/team/repo/pull/123/".into(),
                    title: "The fix".into(),
                },
            ))
            .unwrap();
        assert_eq!(
            issue(&store).pull_requests[0].url,
            "https://github.com/team/repo/pull/123"
        );
    }
    #[test]
    fn old_interns_default_to_no_issues_and_relations_stay_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");
        let mut json = serde_json::to_value(store.get("release").unwrap()).unwrap();
        json.as_object_mut().unwrap().remove("issues");
        assert!(
            serde_json::from_value::<Intern>(json)
                .unwrap()
                .issues
                .is_empty()
        );
        let mut invalid = details();
        invalid.relations.push("foreign".into());
        assert!(
            store
                .command(command(
                    "release",
                    "relation",
                    InternAction::CreateIssue {
                        issue_id: "fix".into(),
                        details: invalid
                    }
                ))
                .is_err()
        );
        add(&store);
        let mut invalid = details();
        invalid.due_date = Some("2026-02-30".into());
        assert!(
            store
                .command(command(
                    "release",
                    "date",
                    InternAction::EditIssue {
                        issue_id: "fix".into(),
                        details: invalid
                    }
                ))
                .is_err()
        );
    }
}

#[cfg(test)]
mod routing_tests {
    use super::*;
    use crate::interns::tests::{command, create, worker};

    fn store() -> (tempfile::TempDir, Interns) {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");
        (dir, store)
    }
    fn run(store: &Interns, id: &str, action: InternAction) -> Intern {
        store
            .command(command("release", id, action))
            .unwrap()
            .unwrap()
    }
    fn issue(store: &Interns) -> InternIssue {
        store.get("release").unwrap().issues[0].clone()
    }
    fn entry(store: &Interns, id: &str) -> InternIssueActivity {
        issue(store)
            .activity
            .into_iter()
            .find(|a| a.id == id)
            .unwrap()
    }
    /// An issue with two linked threads, each of which has reported once.
    fn board(store: &Interns) {
        run(
            store,
            "issue",
            InternAction::CreateIssue {
                issue_id: "fix".into(),
                details: InternIssueDetails {
                    title: "Ship the fix".into(),
                    description: String::new(),
                    assigned: true,
                    ..Default::default()
                },
            },
        );
        for chat in ["worker", "other"] {
            run(
                store,
                &format!("adopt-{chat}"),
                InternAction::AdoptWorker {
                    worker: InternWorker {
                        chat_id: chat.into(),
                        ..worker()
                    },
                },
            );
            run(
                store,
                &format!("link-{chat}"),
                InternAction::LinkIssueThread {
                    issue_id: "fix".into(),
                    chat_id: chat.into(),
                },
            );
            store
                .record_event(&InternEvent {
                    id: format!("report-{chat}"),
                    intern_id: "release".into(),
                    worker_chat_id: chat.into(),
                    kind: "settled".into(),
                    summary: format!("{chat}: A or B?"),
                    acknowledged: false,
                })
                .unwrap();
        }
    }
    #[test]
    fn linking_a_working_thread_hands_it_an_unstarted_issue() {
        let (_dir, store) = store();
        board(&store);
        // The first link handed the Intern's own issue to that thread; later
        // links only add threads.
        let fix = issue(&store);
        assert_eq!(fix.details.status, InternIssueStatus::InProgress);
        assert_eq!(
            fix.details.owner,
            Some(InternIssueOwner::Thread {
                chat_id: "worker".into()
            })
        );
        assert_eq!(fix.threads, ["worker", "other"]);
        assert!(
            fix.activity
                .iter()
                .any(|a| a.text.starts_with("Handed to thread worker"))
        );
    }
    fn assigned(id: &str) -> InternAction {
        InternAction::CreateIssue {
            issue_id: id.into(),
            details: InternIssueDetails {
                title: format!("Issue {id}"),
                assigned: true,
                ..Default::default()
            },
        }
    }
    fn follow_up(id: &str) -> InternCommand {
        let mut command = command(
            "release",
            id,
            InternAction::MessageWorker {
                chat_id: "worker".into(),
                text: "Continue".into(),
                automatic: true,
            },
        );
        command.expected_revision = None;
        command
    }
    #[test]
    fn a_fresh_handoff_gets_its_own_follow_up_budget_once() {
        let (_dir, store) = store();
        board(&store);
        for i in 0..3 {
            store.command(follow_up(&format!("chase-{i}"))).unwrap();
        }
        assert!(store.command(follow_up("chase-over")).is_err());
        run(&store, "issue-b", assigned("b"));
        run(
            &store,
            "link-b",
            InternAction::LinkIssueThread {
                issue_id: "b".into(),
                chat_id: "worker".into(),
            },
        );
        // The brief for the new issue goes through, then the limit holds again.
        store.command(follow_up("brief-b")).unwrap();
        for i in 0..3 {
            store.command(follow_up(&format!("chase-b-{i}"))).unwrap();
        }
        assert!(store.command(follow_up("chase-b-over")).is_err());
    }
    #[test]
    fn linking_a_thread_again_hands_back_an_issue_the_intern_owns() {
        let (_dir, store) = store();
        board(&store);
        // The issue came back to the Intern (the thread reported blocked).
        let mut details = issue(&store).details;
        details.owner = Some(InternIssueOwner::Intern);
        details.status = InternIssueStatus::Blocked;
        let mut edit = command(
            "release",
            "blocked",
            InternAction::EditIssue {
                issue_id: "fix".into(),
                details,
            },
        );
        edit.expected_revision = None;
        store.command(edit).unwrap();
        assert_eq!(issue(&store).details.status, InternIssueStatus::Blocked);
        run(
            &store,
            "link-again",
            InternAction::LinkIssueThread {
                issue_id: "fix".into(),
                chat_id: "worker".into(),
            },
        );
        let fix = issue(&store);
        assert_eq!(fix.details.status, InternIssueStatus::InProgress);
        assert_eq!(
            fix.details.owner,
            Some(InternIssueOwner::Thread {
                chat_id: "worker".into()
            })
        );
        assert_eq!(fix.threads, ["worker", "other"]);
    }
    fn reply(id: &str, to: &str) -> InternCommand {
        let mut command = command(
            "release",
            id,
            InternAction::CommentIssue {
                issue_id: "fix".into(),
                text: "B".into(),
                reply_to: Some(to.into()),
            },
        );
        command.expected_revision = None;
        command
    }
    fn answers(store: &Interns) -> Vec<(String, String)> {
        store
            .outbox()
            .unwrap()
            .into_iter()
            .filter(|(id, ..)| id.ends_with(ANSWER))
            .map(|(id, _, chat, ..)| (id, chat))
            .collect()
    }
    fn delivery(store: &Interns, id: &str) -> InternIssueDelivery {
        entry(store, id).delivery.unwrap()
    }

    #[test]
    fn a_reply_to_a_thread_reaches_exactly_that_thread_once() {
        let (dir, store) = store();
        board(&store);
        let answer = reply("answer", "report-other");
        store.command(answer.clone()).unwrap();
        store.command(answer.clone()).unwrap();
        assert_eq!(
            answers(&store),
            vec![("answer:answer".into(), "other".into())]
        );
        let routed = delivery(&store, "answer");
        assert_eq!(routed.chat_id, "other");
        assert_eq!(routed.state, InternIssueDeliveryState::Queued);
        // The thread reads what it was asked and the answer.
        let (_, _, _, action, _) = store.outbox().unwrap().pop().unwrap();
        let InternAction::MessageWorker {
            text, automatic, ..
        } = action
        else {
            panic!("not a message");
        };
        assert!(!automatic);
        assert!(
            text.ends_with(":\n\nB\n\nIn reply to: Worker update\nother: A or B?"),
            "{text}"
        );
        // The Intern hears the comment; where it went stays in the board's
        // delivery metadata, out of the visible summary.
        let event = store
            .events("release")
            .unwrap()
            .into_iter()
            .find(|e| e.id == "issue-answer")
            .unwrap();
        assert!(
            !event.summary.contains("answer:answer"),
            "{}",
            event.summary
        );
        let view = coordinator_view(&store.get("release").unwrap()).unwrap();
        let recent = view["issues"][0]["recentActivity"].as_array().unwrap();
        assert_eq!(recent.last().unwrap()["delivery"]["chatId"], "other");
        // A restart replays the receipt, never a second delivery.
        drop(store);
        let store = Interns::open(dir.path(), "local").unwrap();
        store.command(answer).unwrap();
        assert_eq!(answers(&store).len(), 1);
        // The worker's objective is untouched by an answer.
        assert_eq!(
            store.get("release").unwrap().workers[1].objective,
            worker().objective
        );
    }

    #[test]
    fn nested_reply_quotes_the_selected_report_for_both_recipients() {
        let (_dir, store) = store();
        board(&store);
        store.command(reply("first", "report-other")).unwrap();
        store
            .inner
            .db
            .lock()
            .unwrap()
            .execute(
                "UPDATE intern_outbox SET phase='sent' WHERE id='first:answer'",
                [],
            )
            .unwrap();
        store
            .link_answer("release", "other", "next", "first:answer")
            .unwrap();
        store
            .record_event(&InternEvent {
                id: "next".into(),
                intern_id: "release".into(),
                worker_chat_id: "other".into(),
                kind: "settled".into(),
                summary: "Which version?".into(),
                acknowledged: false,
            })
            .unwrap();
        store.command(reply("second", "next")).unwrap();
        assert_eq!(
            entry(&store, "second").reply_to.as_deref(),
            Some("report-other")
        );
        let (_, _, chat, action, _) = store
            .outbox()
            .unwrap()
            .into_iter()
            .find(|row| row.0 == "second:answer")
            .unwrap();
        assert_eq!(chat, "other");
        let InternAction::MessageWorker { text, .. } = action else {
            panic!()
        };
        let event = store
            .events("release")
            .unwrap()
            .into_iter()
            .find(|e| e.id == "issue-second")
            .unwrap();
        for body in [text, event.summary] {
            assert!(
                body.ends_with("In reply to: Worker update\nWhich version?"),
                "{body}"
            );
        }
    }

    #[test]
    fn closed_stopped_and_released_work_is_never_revived() {
        type Setup = fn(&Interns);
        let cases: [(&str, Setup, &str); 4] = [
            (
                "user stopped",
                |s| {
                    run(
                        s,
                        "stop",
                        InternAction::StopWorker {
                            chat_id: "other".into(),
                        },
                    );
                },
                "You stopped this thread",
            ),
            (
                "closed",
                |s| {
                    let mut details = issue(s).details;
                    details.status = InternIssueStatus::Done;
                    run(
                        s,
                        "close",
                        InternAction::EditIssue {
                            issue_id: "fix".into(),
                            details,
                        },
                    );
                },
                "closed",
            ),
            (
                "released",
                |s| {
                    run(
                        s,
                        "release",
                        InternAction::ReleaseWorker {
                            chat_id: "other".into(),
                        },
                    );
                },
                "no longer works",
            ),
            (
                "intern stopped",
                |s| {
                    run(
                        s,
                        "halt",
                        InternAction::SetStatus {
                            status: InternStatus::Stopped,
                        },
                    );
                },
                "Intern is stopped",
            ),
        ];
        for (case, setup, reason) in cases {
            let (_dir, store) = store();
            board(&store);
            setup(&store);
            store.command(reply("answer", "report-other")).unwrap();
            assert!(answers(&store).is_empty(), "{case}");
            let held = delivery(&store, "answer");
            assert_eq!(held.state, InternIssueDeliveryState::Held, "{case}");
            assert!(held.detail.unwrap().contains(reason), "{case}");
            let event = store
                .events("release")
                .unwrap()
                .into_iter()
                .find(|e| e.id == "issue-answer")
                .unwrap();
            assert!(!event.summary.contains("Not delivered"), "{case}");
        }
    }
}
