//! Concise Intern handoff / digest summary builder.
//!
//! Summarizes what an Intern recently shipped (completed issues, linked PRs,
//! in-review work, recent automation / check-in / thread runs) alongside
//! shared team memory entries so teams can see status and memory updates at a
//! glance.
use super::*;
use std::cmp::Reverse;
use zuse_protocol::interns::{
    InternDigest, InternDigestAttention, InternDigestIssue, InternDigestMemory, InternDigestRun,
    TEAM_MEMORY_INDEX,
};

/// Default maximum items per digest section.
pub const DEFAULT_DIGEST_LIMIT: usize = 5;
/// Upper bound on items per digest section.
pub const MAX_DIGEST_LIMIT: usize = 25;
/// Maximum characters for a single-line summary excerpt.
const MAX_SUMMARY_CHARS: usize = 160;

impl Interns {
    /// Build a concise handoff digest for `id`, bounded to `limit` entries per
    /// section (defaults to [`DEFAULT_DIGEST_LIMIT`], clamped to `1..=MAX_DIGEST_LIMIT`).
    pub fn digest(&self, id: &str, limit: Option<usize>) -> Result<InternDigest> {
        let limit = limit
            .unwrap_or(DEFAULT_DIGEST_LIMIT)
            .clamp(1, MAX_DIGEST_LIMIT);
        let intern = self.get(id)?;
        let events = self.events(id)?;

        // Read shared team memory best-effort so a temporarily unavailable
        // Drive or empty workspace never blocks the work digest.
        let mut memory_refs: Vec<(String, u32)> = self
            .team_memory_list()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entry| {
                let path = entry.get("path")?.as_str()?.to_owned();
                let version = u32::try_from(entry.get("version")?.as_u64()?).ok()?;
                Some((path, version))
            })
            .collect();
        let team_memory_total = memory_refs.len();
        sort_team_memory_refs(&mut memory_refs);
        let team_memory: Vec<InternDigestMemory> = memory_refs
            .into_iter()
            .take(limit)
            .map(|(path, version)| {
                let summary = self
                    .team_memory_read(&path, None)
                    .ok()
                    .and_then(|file| memory_excerpt(&file.content));
                InternDigestMemory {
                    path,
                    version,
                    summary,
                }
            })
            .collect();

        Ok(build_digest(
            &intern,
            &events,
            team_memory,
            team_memory_total,
            limit,
        ))
    }
}

/// Deterministic ordering for shared team memory: `TEAM.md` first, then
/// highest version descending (most actively updated), tie-breaking by path.
fn sort_team_memory_refs(entries: &mut [(String, u32)]) {
    entries.sort_by(|(a_path, a_ver), (b_path, b_ver)| {
        (
            a_path != TEAM_MEMORY_INDEX,
            Reverse(*a_ver),
            a_path.as_str(),
        )
            .cmp(&(
                b_path != TEAM_MEMORY_INDEX,
                Reverse(*b_ver),
                b_path.as_str(),
            ))
    });
}

/// Assemble a structured [`InternDigest`] and its rendered Markdown summary.
pub(crate) fn build_digest(
    intern: &Intern,
    events: &[InternEvent],
    team_memory: Vec<InternDigestMemory>,
    team_memory_total: usize,
    limit: usize,
) -> InternDigest {
    let limit = limit.clamp(1, MAX_DIGEST_LIMIT);

    let mut shipped_all: Vec<&InternIssue> = intern
        .issues
        .iter()
        .filter(|issue| issue.details.status == InternIssueStatus::Done)
        .collect();
    shipped_all.sort_by(|a, b| {
        (Reverse(a.updated_at), Reverse(a.number), a.id.as_str()).cmp(&(
            Reverse(b.updated_at),
            Reverse(b.number),
            b.id.as_str(),
        ))
    });
    let shipped_total = shipped_all.len();
    let shipped: Vec<InternDigestIssue> = shipped_all
        .into_iter()
        .take(limit)
        .map(digest_issue)
        .collect();

    let mut in_review_all: Vec<&InternIssue> = intern
        .issues
        .iter()
        .filter(|issue| {
            !issue.details.status.terminal()
                && (issue.details.status == InternIssueStatus::InReview
                    || !issue.pull_requests.is_empty())
        })
        .collect();
    in_review_all.sort_by(|a, b| {
        (Reverse(a.updated_at), Reverse(a.number), a.id.as_str()).cmp(&(
            Reverse(b.updated_at),
            Reverse(b.number),
            b.id.as_str(),
        ))
    });
    let in_review_total = in_review_all.len();
    let in_review: Vec<InternDigestIssue> = in_review_all
        .into_iter()
        .take(limit)
        .map(digest_issue)
        .collect();

    // `events` arrive in chronological `rowid` order; reverse for newest first.
    let runs_all: Vec<InternDigestRun> = events.iter().rev().filter_map(digest_run).collect();
    let recent_runs_total = runs_all.len();
    let recent_runs: Vec<InternDigestRun> = runs_all.into_iter().take(limit).collect();

    let attention = InternDigestAttention {
        needs_you_issues: intern
            .issues
            .iter()
            .filter(|i| i.details.status == InternIssueStatus::NeedsYou)
            .count(),
        blocked_issues: intern
            .issues
            .iter()
            .filter(|i| i.details.status == InternIssueStatus::Blocked)
            .count(),
        open_decisions: intern
            .decisions
            .iter()
            .filter(|d| d.answer.is_none())
            .count(),
        active_workers: intern.workers.iter().filter(|w| !w.queued()).count(),
        queued_workers: intern.workers.iter().filter(|w| w.queued()).count(),
    };

    let mut digest = InternDigest {
        intern_id: intern.id.clone(),
        intern_name: intern.config.name.clone(),
        status: intern.status,
        revision: intern.revision,
        shipped,
        shipped_total,
        in_review,
        in_review_total,
        recent_runs,
        recent_runs_total,
        team_memory,
        team_memory_total,
        attention,
        markdown: String::new(),
    };
    digest.markdown = render_markdown(&digest);
    digest
}

fn digest_issue(issue: &InternIssue) -> InternDigestIssue {
    let summary = issue
        .activity
        .iter()
        .rev()
        .find_map(|entry| truncate_line(&entry.text, MAX_SUMMARY_CHARS));
    InternDigestIssue {
        id: issue.id.clone(),
        code: issue.code(),
        title: truncate_line(&issue.details.title, MAX_SUMMARY_CHARS)
            .unwrap_or_else(|| issue.code()),
        status: issue.details.status,
        updated_at: issue.updated_at,
        pull_requests: issue.pull_requests.clone(),
        summary,
    }
}

fn digest_run(event: &InternEvent) -> Option<InternDigestRun> {
    let kind = match event.kind.as_str() {
        "automation" if event.id.starts_with(CHECK_IN_EVENT) => "checkIn",
        "automation" => "automation",
        "settled" => "threadReport",
        _ => return None,
    };
    let summary = truncate_line(&event.summary, MAX_SUMMARY_CHARS)
        .unwrap_or_else(|| "Completed run".to_owned());
    Some(InternDigestRun {
        id: event.id.clone(),
        kind: kind.to_owned(),
        summary,
        acknowledged: event.acknowledged,
    })
}

/// Collapse whitespace into a single line and truncate safely at `max_chars`.
fn truncate_line(text: &str, max_chars: usize) -> Option<String> {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let count = collapsed.chars().count();
    if count <= max_chars {
        return Some(collapsed);
    }
    let keep = max_chars.saturating_sub(1);
    let prefix: String = collapsed.chars().take(keep).collect();
    Some(format!("{}…", prefix.trim_end()))
}

/// Extract a concise single-line summary from a Markdown memory document.
/// Prefers the first non-heading body line when present, falling back to the
/// heading text itself.
fn memory_excerpt(content: &str) -> Option<String> {
    let mut heading: Option<&str> = None;
    for raw in content.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('#') {
            let text = rest.trim_start_matches('#').trim();
            if heading.is_none() && !text.is_empty() {
                heading = Some(text);
            }
            continue;
        }
        let clean = trimmed.trim_start_matches(['-', '*', '>']).trim();
        if !clean.is_empty() {
            return truncate_line(clean, MAX_SUMMARY_CHARS);
        }
    }
    heading.and_then(|h| truncate_line(h, MAX_SUMMARY_CHARS))
}

fn render_issue_line(issue: &InternDigestIssue) -> String {
    let mut line = format!("- **{}** {}", issue.code, issue.title);
    if !issue.pull_requests.is_empty() {
        let prs: Vec<String> = issue
            .pull_requests
            .iter()
            .map(|pr| {
                let label = if pr.title.trim().is_empty() {
                    pr.url.as_str()
                } else {
                    pr.title.as_str()
                };
                format!("[{label}]({})", pr.url)
            })
            .collect();
        line.push_str(&format!(" ({})", prs.join(", ")));
    }
    if let Some(summary) = &issue.summary {
        line.push_str(&format!(" — {summary}"));
    }
    line
}

fn render_more(shown: usize, total: usize) -> Option<String> {
    let more = total.saturating_sub(shown);
    (more > 0).then(|| format!("- … (+{more} more)"))
}

fn render_markdown(digest: &InternDigest) -> String {
    let mut sections: Vec<String> = Vec::new();

    if !digest.shipped.is_empty() {
        let mut lines = vec!["## Shipped".to_owned()];
        lines.extend(digest.shipped.iter().map(render_issue_line));
        if let Some(more) = render_more(digest.shipped.len(), digest.shipped_total) {
            lines.push(more);
        }
        sections.push(lines.join("\n"));
    }

    if !digest.in_review.is_empty() {
        let mut lines = vec!["## In Review".to_owned()];
        lines.extend(digest.in_review.iter().map(render_issue_line));
        if let Some(more) = render_more(digest.in_review.len(), digest.in_review_total) {
            lines.push(more);
        }
        sections.push(lines.join("\n"));
    }

    if !digest.recent_runs.is_empty() {
        let mut lines = vec!["## Recent Runs".to_owned()];
        for run in &digest.recent_runs {
            let tag = match run.kind.as_str() {
                "checkIn" => "Check-in",
                "automation" => "Automation",
                _ => "Thread report",
            };
            lines.push(format!("- [{tag}] {}", run.summary));
        }
        if let Some(more) = render_more(digest.recent_runs.len(), digest.recent_runs_total) {
            lines.push(more);
        }
        sections.push(lines.join("\n"));
    }

    if !digest.team_memory.is_empty() {
        let mut lines = vec!["## Shared Team Memory".to_owned()];
        for mem in &digest.team_memory {
            let mut line = format!("- `{}` (v{})", mem.path, mem.version);
            if let Some(summary) = &mem.summary {
                line.push_str(&format!(" — {summary}"));
            }
            lines.push(line);
        }
        if let Some(more) = render_more(digest.team_memory.len(), digest.team_memory_total) {
            lines.push(more);
        }
        sections.push(lines.join("\n"));
    }

    let mut attention_parts = Vec::new();
    if digest.attention.needs_you_issues > 0 {
        attention_parts.push(format!("{} needs you", digest.attention.needs_you_issues));
    }
    if digest.attention.blocked_issues > 0 {
        attention_parts.push(format!("{} blocked", digest.attention.blocked_issues));
    }
    if digest.attention.open_decisions > 0 {
        let n = digest.attention.open_decisions;
        attention_parts.push(format!(
            "{n} open {}",
            if n == 1 { "decision" } else { "decisions" }
        ));
    }
    if digest.attention.active_workers > 0 {
        let n = digest.attention.active_workers;
        attention_parts.push(format!(
            "{n} active {}",
            if n == 1 { "thread" } else { "threads" }
        ));
    }
    if digest.attention.queued_workers > 0 {
        let n = digest.attention.queued_workers;
        attention_parts.push(format!(
            "{n} queued {}",
            if n == 1 { "thread" } else { "threads" }
        ));
    }
    if !attention_parts.is_empty() {
        sections.push(format!(
            "## Needs Attention\n{}",
            attention_parts.join(" · ")
        ));
    }

    let header = format!("# {} — Handoff Digest", digest.intern_name);
    if sections.is_empty() {
        format!("{header}\n\nNo completed work or shared team memory updates yet.")
    } else {
        format!("{header}\n\n{}", sections.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interns::tests::create;

    fn add_issue(store: &Interns, intern: &str, id: &str, title: &str, status: InternIssueStatus) {
        store
            .command(InternCommand {
                command_id: format!("create-{id}"),
                intern_id: intern.into(),
                expected_revision: None,
                action: InternAction::CreateIssue {
                    issue_id: id.into(),
                    details: InternIssueDetails {
                        title: title.into(),
                        status,
                        ..Default::default()
                    },
                },
            })
            .unwrap();
    }

    #[test]
    fn empty_state_renders_clean_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");

        let digest = store.digest("release", None).unwrap();
        assert_eq!(digest.intern_id, "release");
        assert!(digest.shipped.is_empty());
        assert_eq!(digest.shipped_total, 0);
        assert!(digest.in_review.is_empty());
        assert!(digest.recent_runs.is_empty());
        assert!(digest.team_memory.is_empty());
        assert_eq!(digest.team_memory_total, 0);
        assert_eq!(digest.attention, InternDigestAttention::default());
        assert!(
            digest
                .markdown
                .contains("No completed work or shared team memory updates yet.")
        );
    }

    #[test]
    fn work_only_digest_summarizes_shipped_prs_runs_and_attention() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");

        add_issue(
            &store,
            "release",
            "ship-1",
            "Fix retry backoff",
            InternIssueStatus::Todo,
        );
        store
            .command(InternCommand {
                command_id: "pr-1".into(),
                intern_id: "release".into(),
                expected_revision: None,
                action: InternAction::LinkIssuePullRequest {
                    issue_id: "ship-1".into(),
                    url: "https://github.com/acme/app/pull/42".into(),
                    title: "PR #42".into(),
                },
            })
            .unwrap();
        store
            .command(InternCommand {
                command_id: "close-1".into(),
                intern_id: "release".into(),
                expected_revision: None,
                action: InternAction::CloseIssue {
                    issue_id: "ship-1".into(),
                    outcome: InternIssueOutcome::Merged,
                    note: "Merged after retry tests passed.".into(),
                },
            })
            .unwrap();

        add_issue(
            &store,
            "release",
            "rev-1",
            "Add dark mode tokens",
            InternIssueStatus::InReview,
        );
        store
            .command(InternCommand {
                command_id: "pr-2".into(),
                intern_id: "release".into(),
                expected_revision: None,
                action: InternAction::LinkIssuePullRequest {
                    issue_id: "rev-1".into(),
                    url: "https://github.com/acme/app/pull/43".into(),
                    title: "PR #43".into(),
                },
            })
            .unwrap();

        add_issue(
            &store,
            "release",
            "blk-1",
            "Waiting on staging creds",
            InternIssueStatus::Blocked,
        );
        store
            .command(InternCommand {
                command_id: "dec-1".into(),
                intern_id: "release".into(),
                expected_revision: None,
                action: InternAction::Decide {
                    decision: InternDecision {
                        id: "d1".into(),
                        worker_chat_id: None,
                        question: "Ship tonight?".into(),
                        answer: None,
                    },
                },
            })
            .unwrap();

        store
            .record_event(&InternEvent {
                id: "automation-nightly-1".into(),
                intern_id: "release".into(),
                worker_chat_id: String::new(),
                kind: "automation".into(),
                summary: "Nightly triage\nChecked 4 open PRs.".into(),
                acknowledged: false,
            })
            .unwrap();
        store
            .record_event(&InternEvent {
                id: format!("{CHECK_IN_EVENT}hourly-2"),
                intern_id: "release".into(),
                worker_chat_id: String::new(),
                kind: "automation".into(),
                summary: "Slack check-in: no new blockers.".into(),
                acknowledged: false,
            })
            .unwrap();
        store
            .record_event(&InternEvent {
                id: "settled-worker-1".into(),
                intern_id: "release".into(),
                worker_chat_id: "intern-worker-1".into(),
                kind: "settled".into(),
                summary: "All unit tests green.".into(),
                acknowledged: false,
            })
            .unwrap();

        let digest = store.digest("release", None).unwrap();
        assert_eq!(digest.shipped.len(), 1);
        assert_eq!(digest.shipped[0].code, "ZAP-1");
        assert_eq!(digest.shipped[0].pull_requests.len(), 1);
        assert!(
            digest.shipped[0]
                .summary
                .as_deref()
                .unwrap()
                .contains("Merged after retry tests passed.")
        );
        assert_eq!(digest.in_review.len(), 1);
        assert_eq!(digest.in_review[0].code, "ZAP-2");
        assert_eq!(digest.recent_runs.len(), 3);
        assert_eq!(digest.recent_runs[0].kind, "threadReport");
        assert_eq!(digest.recent_runs[1].kind, "checkIn");
        assert_eq!(digest.recent_runs[2].kind, "automation");
        assert!(digest.team_memory.is_empty());
        assert_eq!(digest.attention.blocked_issues, 1);
        assert_eq!(digest.attention.open_decisions, 1);

        assert!(digest.markdown.contains("## Shipped"));
        assert!(digest.markdown.contains("## In Review"));
        assert!(digest.markdown.contains("## Recent Runs"));
        assert!(digest.markdown.contains("## Needs Attention"));
        assert!(!digest.markdown.contains("## Shared Team Memory"));
    }

    #[test]
    fn memory_only_digest_shows_shared_team_memory_without_work_sections() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");

        store
            .team_memory_write(
                "tm-1",
                "TEAM.md",
                "# Team Index\nDeploy on Tuesdays with pnpm.",
                0,
            )
            .unwrap();
        store
            .team_memory_write(
                "tm-2",
                "knowledge/staging.md",
                "# Staging\n- Staging DB lives in zuse_staging.",
                0,
            )
            .unwrap();

        let digest = store.digest("release", None).unwrap();
        assert!(digest.shipped.is_empty());
        assert!(digest.in_review.is_empty());
        assert!(digest.recent_runs.is_empty());
        assert_eq!(digest.team_memory.len(), 2);
        assert_eq!(digest.team_memory[0].path, "TEAM.md");
        assert_eq!(
            digest.team_memory[0].summary.as_deref(),
            Some("Deploy on Tuesdays with pnpm.")
        );
        assert_eq!(digest.team_memory[1].path, "knowledge/staging.md");
        assert_eq!(
            digest.team_memory[1].summary.as_deref(),
            Some("Staging DB lives in zuse_staging.")
        );
        assert!(digest.markdown.contains("## Shared Team Memory"));
        assert!(!digest.markdown.contains("## Shipped"));
        assert!(!digest.markdown.contains("## Recent Runs"));
    }

    #[test]
    fn combined_work_and_memory_updates_render_together() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");

        add_issue(
            &store,
            "release",
            "done-1",
            "Cut v1.4 release notes",
            InternIssueStatus::Todo,
        );
        store
            .command(InternCommand {
                command_id: "close-done-1".into(),
                intern_id: "release".into(),
                expected_revision: None,
                action: InternAction::CloseIssue {
                    issue_id: "done-1".into(),
                    outcome: InternIssueOutcome::Completed,
                    note: "Published release notes in changelog.".into(),
                },
            })
            .unwrap();
        store
            .team_memory_write(
                "tm-dec",
                "decisions/release-cadence.md",
                "# Release Cadence\nCut releases every Thursday at 15:00 UTC.",
                0,
            )
            .unwrap();

        let digest = store.digest("release", None).unwrap();
        assert_eq!(digest.shipped.len(), 1);
        assert_eq!(digest.team_memory.len(), 1);
        assert!(digest.markdown.contains("## Shipped"));
        assert!(digest.markdown.contains("Cut v1.4 release notes"));
        assert!(digest.markdown.contains("## Shared Team Memory"));
        assert!(digest.markdown.contains("decisions/release-cadence.md"));
        assert!(
            digest
                .markdown
                .contains("Cut releases every Thursday at 15:00 UTC.")
        );
    }

    #[test]
    fn truncation_and_ordering_respect_limit_and_utf8_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");

        // Create 4 completed issues with distinct numbers.
        for i in 1..=4 {
            let id = format!("ship-{i}");
            add_issue(
                &store,
                "release",
                &id,
                &format!("Ship item {i}"),
                InternIssueStatus::Todo,
            );
            store
                .command(InternCommand {
                    command_id: format!("close-{i}"),
                    intern_id: "release".into(),
                    expected_revision: None,
                    action: InternAction::CloseIssue {
                        issue_id: id,
                        outcome: InternIssueOutcome::Completed,
                        note: format!("Completed item {i} — {}", "🚀".repeat(180)),
                    },
                })
                .unwrap();
        }

        // Create 4 team memory files, updating one to v2 so it sorts before v1 files.
        store
            .team_memory_write("m1", "TEAM.md", "# Team\nCore index", 0)
            .unwrap();
        store
            .team_memory_write("m2", "knowledge/alpha.md", "Alpha v1", 0)
            .unwrap();
        store
            .team_memory_write("m3", "knowledge/beta.md", "Beta v1", 0)
            .unwrap();
        store
            .team_memory_write("m4", "knowledge/beta.md", "Beta v2 updated", 1)
            .unwrap();
        store
            .team_memory_write("m5", "knowledge/gamma.md", "Gamma v1", 0)
            .unwrap();

        // Limit to 2 entries per section.
        let digest = store.digest("release", Some(2)).unwrap();
        assert_eq!(digest.shipped_total, 4);
        assert_eq!(digest.shipped.len(), 2);
        // Newest issue (ZAP-4) first, then ZAP-3.
        assert_eq!(digest.shipped[0].code, "ZAP-4");
        assert_eq!(digest.shipped[1].code, "ZAP-3");
        // Long emoji note is safely truncated with an ellipsis.
        let summary = digest.shipped[0].summary.as_deref().unwrap();
        assert!(summary.ends_with('…'));
        assert!(summary.chars().count() <= MAX_SUMMARY_CHARS);

        // Team memory: TEAM.md first, then highest version (knowledge/beta.md v2).
        assert_eq!(digest.team_memory_total, 4);
        assert_eq!(digest.team_memory.len(), 2);
        assert_eq!(digest.team_memory[0].path, "TEAM.md");
        assert_eq!(digest.team_memory[1].path, "knowledge/beta.md");
        assert_eq!(digest.team_memory[1].version, 2);

        // Markdown shows truncation indicators.
        assert!(digest.markdown.contains("- … (+2 more)"));
    }
}
