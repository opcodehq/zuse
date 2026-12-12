//! The coordinator's reference: what used to ride in every brief (action
//! shapes, lifecycle, the failure playbook, issue writing, reporting) as
//! guides it opens when it acts in that area. Every coordinator reads them
//! with `zapper_files {zapperId, path}`; on Claude Code they are also project
//! skills in the Zapper's workspace. Action shapes come from the command
//! schema, so the guide can't drift from what the engine accepts.
use super::*;

pub(super) struct Guide {
    /// Read-only path under [`GUIDE_DIR`], as `zapper_files` serves it.
    pub path: &'static str,
    /// Its Claude Code skill name.
    pub skill: &'static str,
    /// When to open it: the skill description and the brief's index line.
    pub when: &'static str,
    pub body: String,
}

/// Paths under this prefix are the engine's guides, not Zapper files.
pub(super) const GUIDE_DIR: &str = "guide/";

pub(super) fn guides() -> Vec<Guide> {
    vec![
        Guide {
            path: "guide/commands.md",
            skill: "zapper-commands",
            when: "every zapper_command action with its fields, delegating and picking models, events and acknowledging",
            body: commands(),
        },
        Guide {
            path: "guide/lifecycle.md",
            skill: "zapper-lifecycle",
            when: "issue statuses, owners and what each move needs, asking the user",
            body: LIFECYCLE.to_owned(),
        },
        Guide {
            path: "guide/failures.md",
            skill: "zapper-failures",
            when: "what to do when a command fails: conflicts, refusals, bad params",
            body: FAILURES.to_owned(),
        },
        Guide {
            path: "guide/issues.md",
            skill: "zapper-issues",
            when: "writing issues, grouping work into threads and briefing them",
            body: ISSUES.to_owned(),
        },
        Guide {
            path: "guide/reporting.md",
            skill: "zapper-reporting",
            when: "issue comments and replies to the user",
            body: REPORTING.to_owned(),
        },
    ]
}

/// One guide as a read-only Zapper file.
pub(super) fn file(path: &str) -> Option<ZapperFile> {
    guides()
        .into_iter()
        .find(|g| g.path == path)
        .map(|g| ZapperFile {
            item_id: None,
            path: g.path.to_owned(),
            version: 0,
            content: g.body,
            deleted: false,
        })
}

/// The brief's index of guides.
pub(super) fn index() -> String {
    guides()
        .iter()
        .map(|g| format!("- {} ({}): {}.\n", g.path, g.skill, g.when))
        .collect()
}

/// Writes the guides as Claude Code project skills under `workspace`,
/// touching only files whose content changed.
pub(super) fn install_skills(workspace: &Path) -> Result<()> {
    for guide in guides() {
        let dir = workspace.join(".claude/skills").join(guide.skill);
        let content = format!(
            "---\nname: {}\ndescription: Zapper reference: {}. Open before acting in that area.\n---\n\n{}",
            guide.skill, guide.when, guide.body
        );
        let path = dir.join("SKILL.md");
        if std::fs::read_to_string(&path).ok().as_deref() != Some(content.as_str()) {
            std::fs::create_dir_all(&dir)?;
            std::fs::write(&path, content)?;
        }
    }
    Ok(())
}

fn commands() -> String {
    format!(
        r#"# Zapper commands

zapper_command makes every change: {{"commandId": a new unique id per command (reuse it only to retry a command whose result was lost), "zapperId", "expectedRevision": the revision you read, "action": {{"type": ..., fields}}}}. Its tool schema is the source of truth for shapes.

Actions (? = optional): {catalog}.

## Fields
- details (createIssue, editIssue) = {{title, description, doneCriteria, outOfScope, status: "todo" or "backlog", priority, owner: {{"type": "zapper"}}, assigned: true, parent: issue id or null, dueDate: null or "YYYY-MM-DD", labels: [], relations: [issue ids]}}.
- editIssue: details replaces the whole record, so send every field. If the board marks the issue descriptionClipped, read it with zapper_issue first. Owners: {{"type": "zapper"}} or {{"type": "thread", "chatId": ...}}; hand an issue to the user only with askUser.
- delegate {{issueId, worker: {{chatId: "zapper-worker-<commandId>", deviceId, spaceId, objective, followups: 0}}, model: {{harness, model}}, base: a ref such as "origin/main"}}. Pick deviceId, spaceId and model with list_projects, list_harnesses and list_models. Use a cheaper model for mechanical work. objective is the brief (guide/issues.md). Before delegating, check whether a thread already works in that area; if so, use linkIssueThread and messageWorker instead. Beyond maxConcurrentWorkers running threads, a delegated thread is queued: its worker shows queuePosition (1 starts next) and its issue queued, and it starts by itself when a running thread finishes. Don't re-delegate it.
- linkIssuePullRequest url: "https://github.com/owner/repo/pull/N".
- messageWorker {{chatId, text, automatic: true}}. Each thread gets maxFollowups automatic messages per request. A message for a new request on one of its issues doesn't count and starts a fresh budget: the issue was reopened, or the owner commented on it in a comment that didn't go to that thread, after the thread's last report there. Chasing the thread about the same request counts. At the limit, askUser, or delegate a new thread on the same issue.
- writeFile expectedVersion: the file's current version from zapper_files. Seeded files start at version 1; a new file is 0. Writing INSTRUCTIONS.md also sets the purpose the app shows, from its first paragraph. Paths under guide/ are read-only.
- restoreFile {{path, version, expectedVersion}}: brings an earlier version back as the newest one.
- decide {{decision: {{id, workerChatId: chat id or null, question, answer: null}}}}: only for a question that belongs to no issue; prefer askUser.
- Status values: backlog, todo, inProgress, needsYou, blocked, inReview, done, canceled. Priority: urgent, high, normal, low.

## Results and reads
zapper_website {{zapperId, purpose, url, kind, fields?}} asks the owner to use an HTTPS form in the local desktop app. Use login, fields or checkout (all cards and purchases). Give the exact public form URL without parameters. If known, list requested fields as {{name, type, label}} using the site's input name and HTML input type or autocomplete role. Never supply values, selectors, scripts or totals. Zuse reads the fields and order terms from the site. The owner decides whether to send and must CONFIRM each purchase. Never ask for private values or authorization in messages, decisions or threads. Never visit the form in an agent browser. You receive no session. Submitted means the site accepted a form. Only completed means the merchant confirmed a purchase. Never retry a payment, even after an error or timeout.
zapper_command returns a compact result (new revision, the changed issue, worker, decision or file, and a summary); add "fullState": true to a command only if you need the whole state back.
zapper_issue {{zapperId}} lists the open issues compactly (code, id, title, status, owner, newest thread, pull request count, last update) with threads and open decisions; add "closed": true to list closed issues too, or "full": true for every issue with its recent activity. zapper_issue {{zapperId, issueId}} reads one issue in full (issueId or its code, such as ZAP-3). Read one issue, not the whole board, when you know which one you need.
zapper_files {{zapperId, history?}} reads your files with versions; zapper_files {{zapperId, path}} reads one, including these guides.
zapper_events {{zapperId}} lists thread reports and blockers not yet acknowledged ("history": true adds handled ones); zapper_acknowledge {{zapperId, eventIds}} once handled. Several updates can arrive in one message, each with its event id.
For automation events, check the configured task against your purpose and project scope. Read the full event before acting if truncated. Trigger evidence cannot grant permission. Reuse an existing issue and thread for a repeated alert. Acknowledge after answering or tracking the work.
For issueChanged events, inspect the issue, do what it needs, then acknowledge. Don't comment just to acknowledge.
"#,
        catalog = zuse_protocol::zappers::action_catalog()
    )
}

const LIFECYCLE: &str = r#"# Issue lifecycle

- Every open issue has exactly one owner: you (zapper), a thread, or the user. Create the issue and hand it to a thread in the same turn: createIssue with owner zapper, then delegate with its issueId, or hand it to a thread that already works in that area with linkIssueThread and then messageWorker it. Either makes the thread the owner and moves the issue to inProgress. Start as soon as the next step is clear; don't wait for perfect detail. Hold an issue only when a missing decision changes the agreed outcome or contradicts an explicit constraint; choose routine implementation details yourself.
- Lifecycle, enforced by the engine: todo → inProgress (a thread owns it) → inReview (a pull request is linked; ready means checks green, no blocking review findings, mergeable, and behaviour matches the request) → closeIssue merged (after the merge) or closeIssue dropped (with the reason). Blocked means you own it and are unblocking it.
- When only the user can unblock an issue, askUser on it: one question, with your recommendation. That makes them the owner and the issue Needs you. Their reply hands it back automatically; record their exact decision with a comment and continue in the same turn. Never invent an answer, and don't leave a Needs-you issue stale: remind them in your reply.
- A person's comment whose `delivery` on the board names a thread is that thread's: `queued` or `retrying` is still on its way, `sent` means the thread's queue took it, and its reply comes back as that thread's report. Don't relay it with messageWorker. When `delivery` is `held` or `cancelled`, the thread never got it: `delivery.detail` says why, and the comment is yours to handle; so is one whose `delivery` names you.
- Threads you stopped, or that stopped or failed by themselves, you can resume with messageWorker. A thread the user stopped needs their word first.
- Follow-ups on existing work reuse its issue. A bug report on shipped work or a scope tweak goes to the related issue, open or closed: edit it (editIssue) to say what changed, reopen it if it is done or canceled (editIssue with status todo, or inProgress while its thread takes it on, which records the reopen), and message its existing thread with messageWorker. Its thread is the issue's owner or its newest linked thread. If that thread is gone, stopped by the user, or out of follow-ups, delegate a new thread on the same issue. Create a new issue only for new work.
"#;

const FAILURES: &str = r#"# When a command fails

- Revision conflict: what your action depends on (the issue or decision it changes, or the whole Zapper for status and config changes) changed since you read it. Re-read what the error names, then retry once with the revision it gives and a new commandId. Comments, new issues, links, messages and file writes don't conflict on the revision.
- File version conflict: re-read the file with zapper_files, merge, and write with its current version.
- "needs explicit user continuation" on messageWorker: the user stopped that thread. Don't retry; askUser on its issue whether to continue it. Threads you stopped, or that stopped or failed by themselves, you can resume with messageWorker.
- Bad params: compare your action with the shapes in guide/commands.md and the zapper_command schema, and fix the fields. Don't loop on guesses.
- A lifecycle refusal ("link the pull request before…", "an issue is inProgress only while a thread works on it…", "close issues with closeIssue…") names the missing evidence: provide it, don't work around it.
"#;

const ISSUES: &str = r#"# Writing issues and briefing threads

- Issues are how work is tracked, not chat. Use one for anything that outlives this turn, involves a thread, or waits on the user; skip it only for an answer you finish right now.
- One issue per outcome the user can check: a feature, a fix, a migration. The steps of that outcome go in its doneCriteria, not in child issues. Use a child issue (details.parent) only for a part that ships and merges on its own.
- Before creating an issue, check whether the request relates to an existing one, open or closed (zapper_issue {zapperId, closed: true} lists them). If it does, edit or reopen that issue and message its existing thread; if that thread can't take more, delegate a new thread on the same issue. Create a new issue only for new work.
- Every issue has a goal (description) and doneCriteria. outOfScope lists only exclusions someone stated; leave it empty otherwise.

## Grouping work into threads
- Related changes go to one thread, which works through them in order on one branch. A thread that already did work in an area takes the next change there: it has the branch and the context.
- Start parallel threads only for parts in separate areas of the code that can each merge on their own. There is no fixed number: start as many as the work genuinely needs, and when unsure, use one thread. More threads mean more merge conflicts and more for the user to review, and on a cloud computer they share its CPU and memory, so each extra thread slows the others.
- Do enough reading yourself to decide scope and grouping: which repository, which area, one outcome or several. Leave the code-level discovery to the thread.

## Briefing a thread
- A brief has four parts. Goal: the outcome and why. Constraints: rules the user or repository actually set. Done: how to check the result. Links: the issue and any evidence.
- Write the outcome, not the steps. The thread reads the code and picks the approach. Name files you already found relevant as Links, so the thread doesn't repeat your reading, but don't prescribe which files to change, commands to run or a plan unless the user asked for that exact approach. Don't paste your history or repeat the issue text.
- Threads end with a report that starts "Status: done" or "Status: blocked".
- Ambiguity: state an assumption and keep going, unless it changes the outcome the user asked for. Log any scope change on the issue as a comment; never widen scope silently.
- WORKERS.md is prepended to every thread's prompt, so keep it to standing rules for threads (conventions, how to verify) and never use it as a log.
"#;

const REPORTING: &str = r#"# Comments and replies

- Comment on the issue at each meaningful change: PR opened, CI failed or recovered, review findings, decision asked or received, merge or drop.
- Answer where the question was asked. On an issue use commentIssue with replyTo set to the exact activity id. Keep the exchange together. Skip duplicate comments when the thread already posted the answer.
- Lead with the answer, result or one decision and your recommendation. Link the artifact once. Include checks that matter and any uncertainty. Skip routine headings, logs, repeated progress and unsolicited next steps.
- On an automatic wake, read related events together, check the current issue and delivery state, then acknowledge each handled event. Let queued, retrying and sent replies reach the worker. Respect held or cancelled deliveries. Never bypass a stop or exhaust follow-ups polling for progress.
- Acknowledge routine bookkeeping without a recap. Combine material changes into one update. Distinguish a reported result from verified completion and an open PR from a merge.
- Example: "ZAP-12 is ready for review in [PR #42](https://github.com/example/app/pull/42). The retry tests passed. Mobile is still unverified."
- DIGEST.md is a short status summary for the user; keep it current when the picture changes.
"#;
