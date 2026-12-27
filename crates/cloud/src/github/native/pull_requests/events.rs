//! Pull request webhook payloads → what to record. Pure; no database.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zuse_protocol::pull_request_links::PullRequestEventKind;

/// Longest comment, review or check summary kept for the chat.
pub(crate) const BODY_LIMIT: usize = 4000;

/// Which owned pull requests an event is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    Number(i64),
    /// Check results name their pull requests only for same-repository
    /// branches; otherwise they are matched by head commit.
    Checks {
        numbers: Vec<i64>,
        head_sha: String,
    },
}

/// New values for the owner row's copy of the pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Update {
    pub title: Option<String>,
    pub state: Option<&'static str>,
    pub draft: Option<bool>,
    pub head_ref: Option<String>,
    pub head_sha: Option<String>,
    pub base_ref: Option<String>,
}

/// Something to tell the owning chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Draft {
    pub kind: PullRequestEventKind,
    /// Unique per event across deliveries (GitHub's comment, review or check id).
    pub event_id: String,
    pub url: String,
    pub author: Option<String>,
    pub author_id: Option<i64>,
    pub bot: bool,
    pub body: String,
    pub location: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Classified {
    pub installation_id: i64,
    pub repository_id: i64,
    pub target: Target,
    pub update: Update,
    pub draft: Option<Draft>,
}

/// GitHub event names this handles; every other event is left alone.
pub(crate) fn handles(event: &str) -> bool {
    matches!(
        event,
        "pull_request"
            | "push"
            | "issue_comment"
            | "pull_request_review"
            | "pull_request_review_comment"
            | "check_run"
            | "check_suite"
    )
}

pub(crate) fn classify(event: &str, value: &Value) -> Option<Classified> {
    let installation_id = positive(&value["installation"]["id"])?;
    let repository_id = positive(&value["repository"]["id"])?;
    let action = value["action"].as_str().unwrap_or("");
    let sender = &value["sender"];
    let (target, update, draft) = match event {
        "pull_request" => {
            let pr = &value["pull_request"];
            let number = positive(&pr["number"])?;
            let update = pull_request_update(pr);
            let kind = match action {
                "closed" if pr["merged"] == true => Some(PullRequestEventKind::Merged),
                "closed" => Some(PullRequestEventKind::Closed),
                "reopened" => Some(PullRequestEventKind::Reopened),
                "opened" | "edited" | "synchronize" | "ready_for_review" | "converted_to_draft" => {
                    None
                }
                _ => return None,
            };
            let draft = kind.map(|kind| Draft {
                kind,
                event_id: format!(
                    "pr:{number}:{action}:{}",
                    pr["updated_at"].as_str().unwrap_or("")
                ),
                url: url(&pr["html_url"]),
                author: login(sender),
                author_id: positive(&sender["id"]),
                bot: bot(sender),
                body: String::new(),
                location: None,
            });
            (Target::Number(number), update, draft)
        }
        "issue_comment" => {
            let issue = &value["issue"];
            // Issue comments on plain issues carry no `pull_request` object.
            if action != "created" || !issue["pull_request"].is_object() {
                return None;
            }
            let comment = &value["comment"];
            let user = &comment["user"];
            (
                Target::Number(positive(&issue["number"])?),
                Update::default(),
                Some(Draft {
                    kind: PullRequestEventKind::Comment,
                    event_id: format!("comment:{}", positive(&comment["id"])?),
                    url: url(&comment["html_url"]),
                    author: login(user),
                    author_id: positive(&user["id"]),
                    bot: bot(user),
                    body: bounded(comment["body"].as_str().unwrap_or("")),
                    location: None,
                }),
            )
        }
        "pull_request_review" => {
            let review = &value["review"];
            let state = review["state"].as_str().unwrap_or("").to_ascii_lowercase();
            let body = bounded(review["body"].as_str().unwrap_or(""));
            // A plain "commented" review with no body only wraps inline
            // comments, which arrive as their own events.
            if action != "submitted" || (state == "commented" && body.trim().is_empty()) {
                return None;
            }
            let verdict = match state.as_str() {
                "approved" => "Approved",
                "changes_requested" => "Requested changes",
                _ => "Commented",
            };
            let user = &review["user"];
            (
                Target::Number(positive(&value["pull_request"]["number"])?),
                Update::default(),
                Some(Draft {
                    kind: PullRequestEventKind::Review,
                    event_id: format!("review:{}", positive(&review["id"])?),
                    url: url(&review["html_url"]),
                    author: login(user),
                    author_id: positive(&user["id"]),
                    bot: bot(user),
                    body: if body.trim().is_empty() {
                        verdict.into()
                    } else {
                        format!("{verdict}: {body}")
                    },
                    location: None,
                }),
            )
        }
        "pull_request_review_comment" => {
            if action != "created" {
                return None;
            }
            let comment = &value["comment"];
            let user = &comment["user"];
            let path = comment["path"].as_str().filter(|p| !p.is_empty());
            let line = comment["line"]
                .as_u64()
                .or_else(|| comment["original_line"].as_u64());
            (
                Target::Number(positive(&value["pull_request"]["number"])?),
                Update::default(),
                Some(Draft {
                    kind: PullRequestEventKind::ReviewComment,
                    event_id: format!("review-comment:{}", positive(&comment["id"])?),
                    url: url(&comment["html_url"]),
                    author: login(user),
                    author_id: positive(&user["id"]),
                    bot: bot(user),
                    body: bounded(comment["body"].as_str().unwrap_or("")),
                    location: path.map(|path| match line {
                        Some(line) => format!("{}:{line}", clip(path, 300)),
                        None => clip(path, 300),
                    }),
                }),
            )
        }
        "check_run" => {
            let run = &value["check_run"];
            if action != "completed" || !failed(run["conclusion"].as_str()) {
                return None;
            }
            let name = clip(run["name"].as_str().unwrap_or("A check"), 200);
            let title = run["output"]["title"].as_str().unwrap_or("").trim();
            let summary = run["output"]["summary"].as_str().unwrap_or("").trim();
            let mut body = format!(
                "{name} {}",
                match run["conclusion"].as_str() {
                    Some("timed_out") => "timed out",
                    Some("action_required") => "needs action",
                    _ => "failed",
                }
            );
            for part in [title, summary] {
                if !part.is_empty() {
                    body.push_str("\n\n");
                    body.push_str(part);
                }
            }
            let app = &run["app"];
            (
                checks_target(
                    &run["pull_requests"],
                    run["head_sha"].as_str(),
                    repository_id,
                )?,
                Update::default(),
                Some(Draft {
                    kind: PullRequestEventKind::ChecksFailed,
                    event_id: format!("check-run:{}", positive(&run["id"])?),
                    url: url(run
                        .get("details_url")
                        .filter(|v| v.is_string())
                        .unwrap_or(&run["html_url"])),
                    author: app["name"].as_str().map(|n| clip(n, 100)),
                    author_id: None,
                    bot: false,
                    body: bounded(&body),
                    location: None,
                }),
            )
        }
        "check_suite" => {
            let suite = &value["check_suite"];
            if action != "completed" || suite["conclusion"].as_str() != Some("success") {
                return None;
            }
            let head = suite["head_sha"].as_str()?;
            (
                checks_target(&suite["pull_requests"], Some(head), repository_id)?,
                Update::default(),
                Some(Draft {
                    kind: PullRequestEventKind::ChecksPassed,
                    event_id: format!("check-suite:{}", positive(&suite["id"])?),
                    url: String::new(),
                    author: suite["app"]["name"].as_str().map(|n| clip(n, 100)),
                    author_id: None,
                    bot: false,
                    body: "Checks passed".into(),
                    location: None,
                }),
            )
        }
        _ => return None,
    };
    Some(Classified {
        installation_id,
        repository_id,
        target,
        update,
        draft,
    })
}

fn pull_request_update(pr: &Value) -> Update {
    Update {
        title: pr["title"].as_str().map(|t| clip(t, 500)),
        state: Some(state(pr)),
        draft: pr["draft"].as_bool(),
        head_ref: pr["head"]["ref"]
            .as_str()
            .filter(|r| r.len() <= 255)
            .map(str::to_owned),
        head_sha: pr["head"]["sha"]
            .as_str()
            .filter(|s| sha_ok(s))
            .map(str::to_owned),
        base_ref: pr["base"]["ref"]
            .as_str()
            .filter(|r| r.len() <= 255)
            .map(str::to_owned),
    }
}

/// `open`, `closed` or `merged` from a REST pull request object.
pub(crate) fn state(pr: &Value) -> &'static str {
    if pr["merged"] == true || pr["merged_at"].is_string() {
        "merged"
    } else if pr["state"] == "closed" {
        "closed"
    } else {
        "open"
    }
}

fn checks_target(pull_requests: &Value, head: Option<&str>, repository_id: i64) -> Option<Target> {
    let head_sha = head.filter(|s| sha_ok(s))?.to_owned();
    // A check on a fork's commit can list pull requests of other repositories.
    let numbers = pull_requests
        .as_array()
        .into_iter()
        .flatten()
        .filter(|pr| positive(&pr["base"]["repo"]["id"]).is_none_or(|id| id == repository_id))
        .filter_map(|pr| positive(&pr["number"]))
        .take(20)
        .collect();
    Some(Target::Checks { numbers, head_sha })
}

fn failed(conclusion: Option<&str>) -> bool {
    matches!(
        conclusion,
        Some("failure" | "timed_out" | "action_required" | "startup_failure")
    )
}

pub(crate) fn positive(value: &Value) -> Option<i64> {
    value.as_i64().filter(|n| *n > 0)
}

pub(crate) fn login(user: &Value) -> Option<String> {
    user["login"]
        .as_str()
        .filter(|l| !l.is_empty() && l.len() <= 100)
        .map(str::to_owned)
}

pub(crate) fn bot(user: &Value) -> bool {
    user["type"] == "Bot" || user["login"].as_str().is_some_and(|l| l.ends_with("[bot]"))
}

pub(crate) fn url(value: &Value) -> String {
    value
        .as_str()
        .filter(|u| u.starts_with("https://") && u.len() <= 512)
        .unwrap_or("")
        .to_owned()
}

fn sha_ok(sha: &str) -> bool {
    (7..=64).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn clip(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

pub(crate) fn bounded(text: &str) -> String {
    clip(text.trim(), BODY_LIMIT)
}

/// The names Zuse answers to on GitHub. `@zusehq` is the App's own name and
/// the one to document; `@zuse` is another person's account, kept for people
/// who already use it.
const HANDLES: [&str; 2] = ["@zusehq", "@zuse"];
/// Works only at the start of a line, so paths and URLs never match.
const COMMAND: &str = "/zuse";

/// Marks a review bot's own status comment. It is posted as a placeholder and
/// edited in place; the findings arrive as reviews and review comments.
const STATUS_COMMENT: &str = "auto-generated comment: summarize by";

/// Whether a bot's conversation comment only reports its own progress.
pub(crate) fn status_comment(draft: &Draft) -> bool {
    draft.bot && draft.kind == PullRequestEventKind::Comment && draft.body.contains(STATUS_COMMENT)
}

/// Whether a comment asks Zuse for something: `@zusehq` or `@zuse` anywhere,
/// or a line starting with `/zuse`.
pub(crate) fn mentions_zuse(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    let named = HANDLES.iter().any(|handle| {
        lower.match_indices(handle).any(|(at, _)| {
            let before = lower[..at].chars().next_back();
            let after = lower[at + handle.len()..].chars().next();
            before.is_none_or(|c| !c.is_ascii_alphanumeric())
                // `@zuse/ui` is an npm package.
                && after.is_none_or(|c| !(c.is_ascii_alphanumeric() || "-_/".contains(c)))
        })
    });
    named
        || lower.lines().any(|line| {
            line.trim_start().strip_prefix(COMMAND).is_some_and(|rest| {
                rest.chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || ",:".contains(c))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_to_its_handles_and_command_only() {
        for body in [
            "@zusehq can you take this?",
            "cc @ZuseHQ.",
            "@zusehq[bot] try again",
            "@zuse fix this",
            "/zuse fix this",
            "Looks broken.\r\n  /Zuse fix it",
            "/zuse",
        ] {
            assert!(mentions_zuse(body), "{body}");
        }
        for body in [
            "thanks zuse",
            "cc @zuse-bot",
            "@zusehq-fan hello",
            "mail support@zuse.sh",
            "bump @zuse/ui to 2.0",
            "see https://github.com/opcodehq/zuse for more",
            "run it from /zuse",
            "/zuse/config.toml is missing",
            "/zusehq fix",
            "> /zuse fix this",
        ] {
            assert!(!mentions_zuse(body), "{body}");
        }
    }
}
