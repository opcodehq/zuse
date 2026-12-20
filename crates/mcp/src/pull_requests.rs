//! Structured GitHub pull-request MCP tools backed by the engine's cached,
//! quota-aware, ETag-revalidated, GitHub-App-authenticated client.
//!
//! Agents can use these tools instead of shelling out to raw `gh` commands so
//! reads share the engine's cache/ETag/quota budget and writes get GitHub App
//! attribution when connected.

use anyhow::{Context, bail};
use serde_json::{Value, json};
use zuse_rpc::methods;

use crate::tools::ToolDef;
use crate::zuse::Zuse;

pub const NAMES: &[&str] = &["pr_list", "pr_read", "pr_diff", "pr_comment", "pr_update"];

pub fn definitions() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "pr_list",
            description: "List GitHub pull requests for a repository using Zuse's cached, quota-aware GitHub client (prefer over `gh pr list`).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repository": {
                        "type": "string",
                        "description": "Repository in `owner/repo` format."
                    },
                    "filter": {
                        "type": "string",
                        "enum": ["all", "authored", "reviewing", "merged", "allStates"],
                        "description": "Filter mode (default: `all` open PRs)."
                    },
                    "after": {
                        "type": "string",
                        "description": "Optional pagination cursor from a previous `pr_list` call."
                    },
                    "refresh": {
                        "type": "boolean",
                        "description": "Force a fresh read from GitHub instead of serving cached results."
                    }
                },
                "required": ["repository"]
            }),
        },
        ToolDef {
            name: "pr_read",
            description: "Read a GitHub pull request's details, CI checks, comments, reviews, and stack using Zuse's cached, quota-aware GitHub client (prefer over `gh pr view`).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "Pull request URL (`https://github.com/owner/repo/pull/123`)."
                    },
                    "summary": {
                        "type": "boolean",
                        "description": "Return the compact summary view without inline review threads (default: false)."
                    },
                    "refresh": {
                        "type": "boolean",
                        "description": "Force a fresh read from GitHub."
                    }
                },
                "required": ["url"]
            }),
        },
        ToolDef {
            name: "pr_diff",
            description: "Read the unified diff of a GitHub pull request (ETag-cached; prefer over `gh pr diff`).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "Pull request URL (`https://github.com/owner/repo/pull/123`)."
                    },
                    "refresh": {
                        "type": "boolean",
                        "description": "Force a fresh diff read."
                    }
                },
                "required": ["url"]
            }),
        },
        ToolDef {
            name: "pr_comment",
            description: "Post a comment on a GitHub pull request through Zuse's GitHub client (uses the connected GitHub App when available).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "Pull request URL (`https://github.com/owner/repo/pull/123`)."
                    },
                    "body": {
                        "type": "string",
                        "description": "Markdown comment body (1-60000 bytes)."
                    }
                },
                "required": ["url", "body"]
            }),
        },
        ToolDef {
            name: "pr_update",
            description: "Update a GitHub pull request (edit title/body, add reviewers, mark ready/draft, close/reopen, merge, or toggle auto-merge).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "Pull request URL (`https://github.com/owner/repo/pull/123`)."
                    },
                    "update": {
                        "type": "object",
                        "description": "Tagged update object: `{kind: 'edit', title, body}` | `{kind: 'addReviewers', reviewers}` | `{kind: 'merge', method: 'squash'|'merge'|'rebase'}` | `{kind: 'enableAutoMerge', method}` | `{kind: 'disableAutoMerge'}` | `{kind: 'markReady'}` | `{kind: 'markDraft'}` | `{kind: 'close'}` | `{kind: 'reopen'}`."
                    },
                    "headRefOid": {
                        "type": "string",
                        "description": "Optional head commit SHA guard for merges."
                    }
                },
                "required": ["url", "update"]
            }),
        },
    ]
}

pub async fn call(zuse: &Zuse, name: &str, args: Value) -> anyhow::Result<Value> {
    match name {
        "pr_list" => {
            let repository = args["repository"].as_str().context("missing repository")?;
            let filter = args["filter"].as_str().unwrap_or("all");
            let refresh = args["refresh"].as_bool().unwrap_or(false);
            let mut params = json!({
                "repository": repository,
                "filter": filter,
                "refresh": refresh,
                "cached": !refresh,
            });
            if let Some(after) = args["after"].as_str() {
                params["after"] = Value::String(after.to_owned());
            }
            zuse.call(methods::LIST_CHANGE_REQUEST_PAGE, params).await
        }
        "pr_read" => {
            let url = args["url"].as_str().context("missing url")?;
            let summary = args["summary"].as_bool().unwrap_or(false);
            let refresh = args["refresh"].as_bool().unwrap_or(false);
            zuse.call(
                methods::GET_CHANGE_REQUEST,
                json!({
                    "url": url,
                    "summary": summary,
                    "refresh": refresh,
                }),
            )
            .await
        }
        "pr_diff" => {
            let url = args["url"].as_str().context("missing url")?;
            let refresh = args["refresh"].as_bool().unwrap_or(false);
            zuse.call(
                methods::GET_CHANGE_REQUEST_DIFF,
                json!({
                    "url": url,
                    "refresh": refresh,
                }),
            )
            .await
        }
        "pr_comment" => {
            let url = args["url"].as_str().context("missing url")?;
            let body = args["body"].as_str().context("missing body")?;
            zuse.call_once(
                methods::POST_CHANGE_REQUEST_COMMENT,
                json!({
                    "url": url,
                    "body": body,
                }),
            )
            .await
        }
        "pr_update" => {
            let url = args["url"].as_str().context("missing url")?;
            let update = args.get("update").cloned().context("missing update")?;
            let mut params = json!({
                "url": url,
                "update": update,
            });
            if let Some(oid) = args["headRefOid"].as_str() {
                params["headRefOid"] = Value::String(oid.to_owned());
            }
            let result = zuse
                .call_once(methods::UPDATE_CHANGE_REQUEST, params)
                .await?;
            if let Some(refusal) = result["refusal"].as_str().filter(|s| !s.is_empty()) {
                bail!("{refusal}");
            }
            Ok(result)
        }
        other => bail!("unknown PR tool: {other}"),
    }
}
