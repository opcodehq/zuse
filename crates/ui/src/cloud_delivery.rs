//! A message for a cloud computer is delivered across a runtime restart, a
//! gateway reconnect or a server deploy, once.
//!
//! ```text
//! Send ─▶ fixed cloudCommandId ─▶ controller ─▶ POST task-commands (server admits)
//!                                    │
//!          not admitted / no answer ─┤ (unreachable, 5xx, 502-504 deploy,
//!          wait 0.5 s, 1 s … 5 s     │  dropped reply, attempt past 20 s)
//!          same request, same id  ◀──┘
//!                                    ├─ admitted (or a replay of the admitted one) ─▶ sent
//!                                    ├─ refused with a reason ─▶ shown now
//!                                    └─ still nothing after DEADLINE ─▶ shown, draft kept
//! ```
//!
//! Admission is one server transaction, idempotent by command id: a replay
//! of an admitted command returns its stored acceptance, never a second
//! message. So a reply that may have been lost is resolved by sending the
//! same command id again, which is safe, and never by a new one. The plain
//! cloud chat's outbox (`composer/cloud/outbox.rs`) works the same way.
use serde_json::Value;
use std::future::Future;
use std::time::{Duration, Instant};
use zuse_rpc::RpcError;

/// How long a message keeps being sent again before it shows as not sent.
pub(crate) const DEADLINE: Duration = Duration::from_secs(60);
/// An attempt with no answer by then counts as unanswered and goes again.
pub(crate) const ATTEMPT_LIMIT: Duration = Duration::from_secs(20);
/// Shown after [`DEADLINE`]: the last attempts got no answer, so the message
/// may have been taken. A new Send would be a new message.
pub(crate) const NOT_CONFIRMED: &str = "Your cloud computer didn't confirm this message within a minute. Your draft is preserved; check the chat before sending it again.";

/// Whether a failed attempt left nothing newly admitted, or got no answer, so
/// the same request may go again: the connection was down or closed, or the
/// engine says the server was not reached or failed before answering.
/// A computer that has not registered the conversation yet admitted nothing
/// either: a brand-new computer registers an Intern's conversation when it
/// first publishes the Intern, which can land a moment after its first
/// question shows.
pub(crate) fn retryable(error: &RpcError) -> bool {
    match error {
        RpcError::Transport(_) | RpcError::Closed => true,
        RpcError::Capability(code)
            if code == zuse_protocol::cloud_task_commands::TASK_UNREACHABLE =>
        {
            true
        }
        error => error.to_string().contains(SESSION_NOT_REGISTERED),
    }
}

/// The server's refusal while the computer has not registered the
/// conversation a command names.
const SESSION_NOT_REGISTERED: &str = "cloud_task_session_not_registered";

/// The wait before automatic attempt `n` (1-based): 0.5 s, 1 s, 2 s, 4 s,
/// then 5 s. A runtime restart or deploy is back in seconds.
fn backoff(n: u32) -> Duration {
    (Duration::from_millis(500) * (1u32 << n.saturating_sub(1).min(4))).min(Duration::from_secs(5))
}

/// Run `attempt` until it is answered: retried while [`retryable`], each try
/// bounded by [`ATTEMPT_LIMIT`], all within [`DEADLINE`]. `attempt` must
/// send the same request (same command id) every time.
pub(crate) async fn deliver<A, AF, S, SF>(
    mut attempt: A,
    sleep: S,
    now: impl Fn() -> Instant,
) -> Result<Value, RpcError>
where
    A: FnMut() -> AF,
    AF: Future<Output = Result<Value, RpcError>>,
    S: Fn(Duration) -> SF,
    SF: Future<Output = ()>,
{
    let started = now();
    let mut tries = 0;
    loop {
        let call = Box::pin(attempt());
        let limit = Box::pin(sleep(ATTEMPT_LIMIT));
        let result = match futures::future::select(call, limit).await {
            futures::future::Either::Left((result, _)) => result,
            futures::future::Either::Right(_) => Err(RpcError::Transport(
                "The cloud service didn't answer in time.".into(),
            )),
        };
        match result {
            Err(error) if retryable(&error) => {
                tries += 1;
                let wait = backoff(tries);
                if now().duration_since(started) + wait >= DEADLINE {
                    tracing::warn!(%error, tries, "cloud message not confirmed before its deadline");
                    return Err(RpcError::Failed(NOT_CONFIRMED.into()));
                }
                tracing::info!(%error, tries, "cloud message not admitted yet; sending it again");
                sleep(wait).await;
            }
            other => return other,
        }
    }
}

/// Send `method` (a command the server admits) for a cloud computer's chat,
/// with one command id for every attempt.
pub(crate) async fn send(
    target: &crate::state::CloudTarget,
    executor: &gpui::BackgroundExecutor,
    method: &str,
    mut params: Value,
) -> Result<Value, RpcError> {
    if params["cloudCommandId"].as_str().is_none_or(str::is_empty) {
        params["cloudCommandId"] = uuid::Uuid::new_v4().to_string().into();
    }
    deliver(
        || target.command(method, params.clone()),
        |wait| executor.timer(wait),
        || executor.now(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use zuse_protocol::methods;

    /// The controller, answering `CloudRpc` as the engine does for a cloud
    /// computer: refused while the computer's runtime restarts or the server
    /// deploys, then admitted once per command id (a replay returns the
    /// stored acceptance).
    #[derive(Default)]
    struct Controller {
        /// Attempts answered "not reached" before the server is back.
        down: Mutex<usize>,
        /// Refuse every attempt with this capability code.
        refuse: Option<&'static str>,
        seen: Mutex<Vec<Value>>,
        admitted: Mutex<Vec<String>>,
    }
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Controller {
        async fn handle(
            &self,
            method: &str,
            params: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            use futures::StreamExt;
            assert_eq!(method, methods::CLOUD_RPC);
            self.seen.lock().unwrap().push(params.clone());
            if let Some(code) = self.refuse {
                return Err(RpcError::Capability(code.into()));
            }
            {
                let mut down = self.down.lock().unwrap();
                if *down > 0 {
                    *down -= 1;
                    return Err(RpcError::Capability(
                        zuse_protocol::cloud_task_commands::TASK_UNREACHABLE.into(),
                    ));
                }
            }
            let command = params["params"]["cloudCommandId"]
                .as_str()
                .unwrap()
                .to_owned();
            let mut admitted = self.admitted.lock().unwrap();
            if !admitted.contains(&command) {
                admitted.push(command.clone());
            }
            let id = params["requestId"].clone();
            Ok(zuse_rpc::RpcReply::Stream(
                futures::stream::once(async move {
                    json!({"id":id,"ok":{"commandId":command,"queued":true}})
                })
                .boxed(),
            ))
        }
    }

    fn target(controller: Arc<Controller>) -> crate::state::CloudTarget {
        crate::state::CloudTarget {
            controller: crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
                controller,
            )),
            subject: "owner".into(),
            organization: None,
            workspace: "workspace".into(),
            initial_session: "chat".into(),
        }
    }

    async fn send_paused(target: &crate::state::CloudTarget) -> Result<Value, RpcError> {
        let params = json!({"chatId":"chat","command":{"kind":"run"}});
        let params = {
            let mut params = params;
            params["cloudCommandId"] = "command-1".into();
            params
        };
        deliver(
            || target.command(methods::QUEUE_COMMAND, params.clone()),
            tokio::time::sleep,
            || tokio::time::Instant::now().into_std(),
        )
        .await
    }

    #[tokio::test(start_paused = true)]
    async fn a_send_during_a_runtime_restart_is_delivered_once_after_it_returns() {
        let controller = Arc::new(Controller {
            down: Mutex::new(3),
            ..Default::default()
        });
        let reply = send_paused(&target(controller.clone())).await.unwrap();
        assert_eq!(reply["commandId"], "command-1");
        let seen = controller.seen.lock().unwrap();
        assert_eq!(
            seen.len(),
            4,
            "three refused attempts, then the admitted one"
        );
        assert!(
            seen.iter()
                .all(|params| params["params"]["cloudCommandId"] == "command-1"
                    && params["logicalCommandId"] == "command-1"
                    && params["method"] == methods::QUEUE_COMMAND
                    && params["workspaceId"] == "workspace"),
            "every attempt is the same command"
        );
        assert_eq!(
            *controller.admitted.lock().unwrap(),
            vec!["command-1".to_owned()]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_with_a_reason_shows_at_once() {
        let controller = Arc::new(Controller {
            refuse: Some("cloud_task_rejected:This computer doesn't have that model."),
            ..Default::default()
        });
        let started = tokio::time::Instant::now();
        let error = send_paused(&target(controller.clone())).await.unwrap_err();
        assert!(
            matches!(&error, RpcError::Capability(code) if code.starts_with("cloud_task_rejected:"))
        );
        assert_eq!(controller.seen.lock().unwrap().len(), 1, "never sent again");
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_still_unconfirmed_after_the_deadline_shows_as_not_sent() {
        let controller = Arc::new(Controller {
            down: Mutex::new(usize::MAX),
            ..Default::default()
        });
        let started = tokio::time::Instant::now();
        let error = send_paused(&target(controller.clone())).await.unwrap_err();
        assert!(matches!(&error, RpcError::Failed(message) if message == NOT_CONFIRMED));
        assert!(
            started.elapsed() <= DEADLINE && started.elapsed() >= DEADLINE - Duration::from_secs(5)
        );
        assert!(controller.admitted.lock().unwrap().is_empty());
        assert!(controller.seen.lock().unwrap().len() > 3);
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_attempt_goes_again_under_the_same_id() {
        let calls = Arc::new(Mutex::new(0));
        let counter = calls.clone();
        let reply = deliver(
            move || {
                let counter = counter.clone();
                async move {
                    let n = {
                        let mut calls = counter.lock().unwrap();
                        *calls += 1;
                        *calls
                    };
                    if n == 1 {
                        // Lost: the reply never comes.
                        futures::future::pending::<()>().await;
                    }
                    Ok(json!({"commandId":"command-1"}))
                }
            },
            tokio::time::sleep,
            || tokio::time::Instant::now().into_std(),
        )
        .await
        .unwrap();
        assert_eq!(reply["commandId"], "command-1");
        assert_eq!(*calls.lock().unwrap(), 2);
    }
    /// Gate run 51002144051 (2026-12-22): a team Intern's first question
    /// was answered 0.6 s after it showed, before the new computer had
    /// registered the Intern's conversation, and the server's
    /// `cloud_task_session_not_registered` refusal ended the answer. The
    /// same command goes again until the conversation is registered.
    #[tokio::test(start_paused = true)]
    async fn a_command_for_a_conversation_not_registered_yet_goes_again_under_the_same_id() {
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = calls.clone();
        let reply = deliver(
            move || {
                let seen = seen.clone();
                async move {
                    let n = {
                        let mut seen = seen.lock().unwrap();
                        seen.push("command-1".into());
                        seen.len()
                    };
                    if n <= 2 {
                        return Err(RpcError::Failed(
                            "Cloud couldn't do this right now (cloud_task_session_not_registered). Try again.".into(),
                        ));
                    }
                    Ok(json!({"commandId":"command-1"}))
                }
            },
            tokio::time::sleep,
            || tokio::time::Instant::now().into_std(),
        )
        .await
        .unwrap();
        assert_eq!(reply["commandId"], "command-1");
        assert_eq!(calls.lock().unwrap().len(), 3);
    }
}
