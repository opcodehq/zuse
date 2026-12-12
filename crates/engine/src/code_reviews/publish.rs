//! Posting a finished Zuse Review as the Zuse GitHub App, and every way that can fail.
//!
//! A verified [`ReviewPlan`] goes to Zuse Cloud (`POST /v1/cloud/github/reviews`) on the
//! device's Cloud sign-in; Cloud posts it with an installation token and answers
//! `{url, check, existing}`. This module owns the sign-in requirement, the org-scoped
//! request, what each Cloud refusal means, the check on the returned link and the sentence
//! the run shows when nothing was posted ([`NotPosted`]).
use crate::cloud::{CloudApi, CloudHttpFailure, CloudUnreachable, identity::CloudIdentity};
use std::sync::Arc;
use zuse_protocol::code_review::plan::ReviewPlan;

/// Posts a verified review plan as the Zuse GitHub App and answers with the review's URL.
/// Production uses [`through_cloud`]; tests substitute their own.
pub type Publisher = Arc<
    dyn Fn(ReviewPlan) -> futures::future::BoxFuture<'static, Result<String, NotPosted>>
        + Send
        + Sync,
>;

/// Longest review link a run keeps.
const URL_LIMIT: usize = 300;
const REVIEWS: [&str; 4] = ["v1", "cloud", "github", "reviews"];

/// Why a complete review isn't on GitHub. Displays as the one sentence the run shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotPosted {
    /// The reviewer finished the review but exited without preparing it; its own reason.
    Unprepared(Option<String>),
    /// The reviewer exited cleanly but its plan was missing or broke the contract.
    NoPlan,
    /// This device isn't signed in to Zuse Cloud.
    SignedOut,
    /// The Cloud session couldn't be refreshed.
    SessionExpired,
    /// Zuse Cloud couldn't be reached.
    Unreachable,
    /// The App can't reach the repository through the owner's installation.
    NotInstalled,
    /// The user's GitHub connection needs connecting again.
    GitHubDisconnected,
    /// The user lacks push access, which having the App speak requires.
    WriteAccessRequired,
    /// The installation lacks pull request access.
    PermissionMissing,
    PullRequestClosed,
    /// New commits landed after the reviewed head.
    PullRequestMoved,
    /// GitHub refused the review's comments.
    GitHubRejected,
    /// Cloud refused the plan's shape: the reviewer is older or newer than Cloud accepts.
    OutdatedReviewer,
    /// This Cloud doesn't post as the App (disabled, or no such endpoint).
    Unavailable,
    /// Cloud answered without a review link Zuse can show.
    NoReviewUrl,
    /// Any other failure.
    Failed,
}

impl NotPosted {
    /// What Cloud's refusal (HTTP status and its `error` code) means for this review.
    pub fn from_cloud(status: u16, code: Option<&str>) -> Self {
        match code {
            Some(
                "github_repository_access_denied"
                | "github_repository_not_selected"
                | "github_installation_changed"
                | "github_installation_required",
            ) => Self::NotInstalled,
            Some(
                "github_reconnect_required"
                | "github_user_reconnect_required"
                | "github_user_connection_required",
            ) => Self::GitHubDisconnected,
            Some("github_repository_write_required") => Self::WriteAccessRequired,
            Some("github_review_permission_missing") => Self::PermissionMissing,
            Some("github_pull_request_closed") => Self::PullRequestClosed,
            Some("github_pull_request_moved") => Self::PullRequestMoved,
            Some("github_review_rejected") => Self::GitHubRejected,
            Some("invalid_code_review") => Self::OutdatedReviewer,
            Some("github_native_disabled") => Self::Unavailable,
            _ if status == 404 => Self::Unavailable,
            _ => Self::Failed,
        }
    }
    /// A failed Cloud call: a refusal by its code, a request that never arrived, or else
    /// a generic failure.
    fn from_error(error: &anyhow::Error) -> Self {
        if let Some(failure) = error.downcast_ref::<CloudHttpFailure>() {
            Self::from_cloud(failure.status(), failure.code())
        } else if error.downcast_ref::<CloudUnreachable>().is_some() {
            Self::Unreachable
        } else {
            Self::Failed
        }
    }
}

impl std::fmt::Display for NotPosted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reviewed, but couldn't post to GitHub: ")?;
        f.write_str(match self {
            Self::Unprepared(reason) => return f.write_str(reason.as_deref().unwrap_or("unknown error")),
            Self::NoPlan => {
                "the reviewer didn't hand over a review to post. Update Zuse Review and try again."
            }
            Self::SignedOut => "sign in to Zuse Cloud so the Zuse GitHub app can post it.",
            Self::SessionExpired => {
                "couldn't refresh your Cloud session. Check your connection or reconnect in Settings → General."
            }
            Self::Unreachable => "Zuse Cloud couldn't be reached. Try again.",
            Self::NotInstalled => {
                "the Zuse GitHub app isn't installed on this repository. Add it to the app's installation, then review again."
            }
            Self::GitHubDisconnected => {
                "connect GitHub in Settings → Cloud so the Zuse GitHub app can post reviews."
            }
            Self::WriteAccessRequired => {
                "you need write access to this repository for the Zuse GitHub app to post a review."
            }
            Self::PermissionMissing => {
                "the Zuse GitHub app doesn't have pull request access on this repository."
            }
            Self::PullRequestClosed => "the pull request was closed during the review.",
            Self::PullRequestMoved => {
                "new commits were pushed during the review. Review again to cover them."
            }
            Self::GitHubRejected => {
                "GitHub rejected the review's comments. Review again on the latest commit."
            }
            Self::OutdatedReviewer => {
                "this version of Zuse Review can't post through Zuse Cloud. Update it and try again."
            }
            Self::Unavailable => {
                "posting as the Zuse GitHub app isn't available on this cloud service yet."
            }
            Self::NoReviewUrl => "Zuse Cloud didn't return the posted review.",
            Self::Failed => "Zuse Cloud couldn't post the review right now. Try again.",
        })
    }
}

/// A review link the run may keep and show: a plain `https://github.com/` URL, bounded.
pub(crate) fn review_url(text: &str) -> Option<String> {
    zuse_protocol::github::https_url(text)
        .map(String::from)
        .filter(|url| url.len() <= URL_LIMIT)
}

/// The production publisher: posts through Zuse Cloud on `identity`, read when posting (a
/// review can take many minutes). `None` means the device has no Cloud sign-in.
pub fn through_cloud(identity: Option<CloudIdentity>) -> Publisher {
    Arc::new(move |plan| {
        let identity = identity.clone();
        Box::pin(async move {
            let identity = identity.ok_or(NotPosted::SignedOut)?;
            let api = CloudApi::shared().map_err(|_| NotPosted::Failed)?;
            post(&api, &identity, &plan).await
        })
    })
}

/// Posts `plan` to `api` on `identity`'s sign-in, scoped to its organization like the
/// account feed, and returns the posted review's link.
async fn post(
    api: &CloudApi,
    identity: &CloudIdentity,
    plan: &ReviewPlan,
) -> Result<String, NotPosted> {
    if !api.signed_in(identity) {
        return Err(NotPosted::SignedOut);
    }
    let token = identity
        .access_token()
        .await
        .map_err(|_| NotPosted::SessionExpired)?;
    let organization = identity.state().org_id().map(str::to_owned);
    let body = serde_json::to_value(plan).map_err(|_| NotPosted::Failed)?;
    let answer = api
        .request_unmapped(
            &token,
            &REVIEWS,
            Some(body),
            organization.as_deref(),
            reqwest::Method::POST,
        )
        .await
        .map_err(|error| NotPosted::from_error(&error))?;
    answer["url"]
        .as_str()
        .and_then(review_url)
        .ok_or(NotPosted::NoReviewUrl)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    fn plan() -> ReviewPlan {
        serde_json::from_str(include_str!(
            "../../../protocol/tests/fixtures/review-plan-v1.json"
        ))
        .unwrap()
    }

    #[test]
    fn each_cloud_refusal_reads_as_one_sentence() {
        let installed = "Reviewed, but couldn't post to GitHub: the Zuse GitHub app isn't installed on this repository. Add it to the app's installation, then review again.";
        let reconnect = "Reviewed, but couldn't post to GitHub: connect GitHub in Settings → Cloud so the Zuse GitHub app can post reviews.";
        let unavailable = "Reviewed, but couldn't post to GitHub: posting as the Zuse GitHub app isn't available on this cloud service yet.";
        let failed = "Reviewed, but couldn't post to GitHub: Zuse Cloud couldn't post the review right now. Try again.";
        for (status, code, sentence) in [
            (403, Some("github_repository_access_denied"), installed),
            (403, Some("github_repository_not_selected"), installed),
            (409, Some("github_installation_changed"), installed),
            (403, Some("github_installation_required"), installed),
            (401, Some("github_reconnect_required"), reconnect),
            (401, Some("github_user_reconnect_required"), reconnect),
            (403, Some("github_user_connection_required"), reconnect),
            (
                403,
                Some("github_repository_write_required"),
                "Reviewed, but couldn't post to GitHub: you need write access to this repository for the Zuse GitHub app to post a review.",
            ),
            (
                403,
                Some("github_review_permission_missing"),
                "Reviewed, but couldn't post to GitHub: the Zuse GitHub app doesn't have pull request access on this repository.",
            ),
            (
                409,
                Some("github_pull_request_closed"),
                "Reviewed, but couldn't post to GitHub: the pull request was closed during the review.",
            ),
            (
                409,
                Some("github_pull_request_moved"),
                "Reviewed, but couldn't post to GitHub: new commits were pushed during the review. Review again to cover them.",
            ),
            (
                422,
                Some("github_review_rejected"),
                "Reviewed, but couldn't post to GitHub: GitHub rejected the review's comments. Review again on the latest commit.",
            ),
            (
                400,
                Some("invalid_code_review"),
                "Reviewed, but couldn't post to GitHub: this version of Zuse Review can't post through Zuse Cloud. Update it and try again.",
            ),
            (503, Some("github_native_disabled"), unavailable),
            // A Cloud without the endpoint, with or without a code it doesn't explain.
            (404, None, unavailable),
            (404, Some("not_found"), unavailable),
            (500, Some("something_new"), failed),
            (502, None, failed),
        ] {
            assert_eq!(
                NotPosted::from_cloud(status, code).to_string(),
                sentence,
                "{status} {code:?}"
            );
        }
    }

    #[test]
    fn failures_before_cloud_answers_read_as_sentences() {
        for (failure, sentence) in [
            (
                NotPosted::SignedOut,
                "Reviewed, but couldn't post to GitHub: sign in to Zuse Cloud so the Zuse GitHub app can post it.",
            ),
            (
                NotPosted::SessionExpired,
                "Reviewed, but couldn't post to GitHub: couldn't refresh your Cloud session. Check your connection or reconnect in Settings → General.",
            ),
            (
                NotPosted::NoReviewUrl,
                "Reviewed, but couldn't post to GitHub: Zuse Cloud didn't return the posted review.",
            ),
            (
                NotPosted::NoPlan,
                "Reviewed, but couldn't post to GitHub: the reviewer didn't hand over a review to post. Update Zuse Review and try again.",
            ),
            (
                NotPosted::Unprepared(Some("GitHub request failed (HTTP 403)".into())),
                "Reviewed, but couldn't post to GitHub: GitHub request failed (HTTP 403)",
            ),
            (
                NotPosted::Unprepared(None),
                "Reviewed, but couldn't post to GitHub: unknown error",
            ),
        ] {
            assert_eq!(failure.to_string(), sentence);
        }
        // Not a Cloud answer at all.
        assert_eq!(
            NotPosted::from_error(&anyhow::anyhow!("Cloud response is too large.")),
            NotPosted::Failed
        );
    }

    #[test]
    fn only_plain_bounded_github_links_are_kept() {
        assert_eq!(
            review_url("https://github.com/o/r/pull/7#pullrequestreview-1").as_deref(),
            Some("https://github.com/o/r/pull/7#pullrequestreview-1")
        );
        let long = format!("https://github.com/o/r/pull/7#{}", "a".repeat(300));
        for rejected in [
            "https://evil.test/o/r/pull/7",
            "http://github.com/o/r/pull/7",
            "https://github.com.evil.test/o/r",
            "https://github.com/o/r/pull/7 ",
            "https://github.com/o/r/pull/7\n",
            "https://github.com/o r",
            "https://user:token@github.com/o/r/pull/7",
            "https://token@github.com/o/r/pull/7",
            long.as_str(),
        ] {
            assert_eq!(review_url(rejected), None, "{rejected:?}");
        }
    }

    #[tokio::test]
    async fn without_a_cloud_sign_in_nothing_is_sent() {
        assert_eq!(through_cloud(None)(plan()).await, Err(NotPosted::SignedOut));
        // A local profile isn't a sign-in on a real Cloud; this origin is never contacted
        // (a request would fail as unreachable or a refusal, not as signed out).
        let dir = tempfile::tempdir().unwrap();
        let local = CloudIdentity::new(crate::auth::AuthConfig::new(
            "http://127.0.0.1:1",
            dir.path(),
        ));
        let api = CloudApi::new("https://cloud.invalid").unwrap();
        assert_eq!(post(&api, &local, &plan()).await, Err(NotPosted::SignedOut));
    }

    /// A signed-in identity and a one-request Cloud answering `status` with `body`; the
    /// task yields the request it received.
    async fn cloud(
        dir: &std::path::Path,
        status: &'static str,
        body: &'static str,
    ) -> (
        CloudApi,
        CloudIdentity,
        tokio::task::JoinHandle<(String, Value)>,
    ) {
        let account = crate::account::Account::fixture_signed_in(
            dir,
            crate::account::API_URL.into(),
            "reviewer",
        );
        let identity = CloudIdentity::new(crate::auth::AuthConfig::new("http://127.0.0.1:1", dir))
            .with_account(Some(account));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = CloudApi::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let (head, request) = loop {
                let mut buf = [0; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&bytes).into_owned();
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if rest.len() >= length {
                        break (head.to_owned(), serde_json::from_str(rest).unwrap());
                    }
                }
            };
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            (head, request)
        });
        (api, identity, server)
    }

    #[tokio::test]
    async fn the_plan_is_posted_to_cloud_and_its_link_returned() {
        let dir = tempfile::tempdir().unwrap();
        let (api, identity, server) = cloud(
            dir.path(),
            "200 OK",
            r#"{"url":"https://github.com/o/r/pull/7#pullrequestreview-9","check":null,"existing":false}"#,
        )
        .await;
        assert_eq!(
            post(&api, &identity, &plan()).await.as_deref(),
            Ok("https://github.com/o/r/pull/7#pullrequestreview-9")
        );
        let (head, body) = server.await.unwrap();
        assert!(head.starts_with("POST /v1/cloud/github/reviews "), "{head}");
        assert!(
            head.to_ascii_lowercase()
                .contains("authorization: bearer fixture.")
        );
        assert_eq!(body, serde_json::to_value(plan()).unwrap());
    }

    #[tokio::test]
    async fn cloud_refusals_and_bad_links_are_typed() {
        for (status, body, expected) in [
            (
                "403 Forbidden",
                r#"{"error":"github_installation_required"}"#,
                NotPosted::NotInstalled,
            ),
            (
                "409 Conflict",
                r#"{"error":"github_pull_request_moved"}"#,
                NotPosted::PullRequestMoved,
            ),
            ("404 Not Found", "", NotPosted::Unavailable),
            (
                "500 Internal Server Error",
                r#"{"error":"internal"}"#,
                NotPosted::Failed,
            ),
            (
                "200 OK",
                r#"{"url":"https://evil.test/o/r/pull/7","existing":false}"#,
                NotPosted::NoReviewUrl,
            ),
            ("200 OK", r#"{"existing":true}"#, NotPosted::NoReviewUrl),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (api, identity, server) = cloud(dir.path(), status, body).await;
            assert_eq!(
                post(&api, &identity, &plan()).await,
                Err(expected),
                "{status} {body}"
            );
            server.await.unwrap();
        }
        // Nothing listens here: the request never arrives.
        let dir = tempfile::tempdir().unwrap();
        let (_, identity, _server) = cloud(dir.path(), "200 OK", "{}").await;
        let api = CloudApi::new("http://127.0.0.1:9").unwrap();
        assert_eq!(
            post(&api, &identity, &plan()).await,
            Err(NotPosted::Unreachable)
        );
    }
}
