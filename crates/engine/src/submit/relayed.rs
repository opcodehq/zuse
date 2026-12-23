//! A conversation on a cloud computer: the server takes the message, whether
//! or not the computer runs.
use super::{Act, Again, OutgoingState, PickSettings, Route, RouteError, SettingsView, Submission};
use crate::cloud::{self, CloudApi, identity::CloudIdentity};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::{future::Future, sync::Arc};
use zuse_protocol::{
    cloud_task_commands::{self as wire, Request},
    message_budget as budget,
    messages::{self, MessageReceipt, MessageRecord, MessageState, act_request},
    session_commands::SessionCommandPayload,
    submit::{CloudPlace, FileRef, Intent, Settings, Verb, engine_act, message_request},
};

mod older_server;

pub(crate) struct Relayed {
    /// The service this engine talks to; `None` until it is configured.
    api: Option<Arc<CloudApi>>,
    auth: CloudIdentity,
}
impl Relayed {
    pub(crate) fn new(api: Option<Arc<CloudApi>>, auth: CloudIdentity) -> Self {
        Self { api, auth }
    }
    fn place<'a>(
        &'a self,
        message: &'a zuse_protocol::submit::Conversation,
    ) -> Result<(&'a Arc<CloudApi>, &'a CloudPlace), RouteError> {
        let place = message.cloud.as_ref().ok_or_else(|| {
            RouteError::Refused("This conversation is not on a cloud computer.".into())
        })?;
        let api = self
            .api
            .as_ref()
            .ok_or(RouteError::NotYet("cloud not configured"))?;
        let state = self.auth.state();
        if self.auth.user_id().as_deref() != Some(&place.account_id)
            || state.org_id() != place.organization_id.as_deref()
        {
            return Err(RouteError::NotYet("another account or workspace is open"));
        }
        Ok((api, place))
    }
    async fn post(
        &self,
        api: &Arc<CloudApi>,
        place: &CloudPlace,
        request: &Request,
    ) -> Result<Value, Failure> {
        let mut params = json!({
            "workspaceId": place.workspace_id,
            "expectedAccountId": place.account_id,
            "expectedOrganizationId": place.organization_id,
            "request": request,
        });
        params[zuse_protocol::cloud_runtime_updates::QUEUE_WHILE_WAITING] = json!(true);
        api.handle(
            &self.auth,
            zuse_protocol::methods::CLOUD_TASK_COMMAND,
            params,
        )
        .await
        .map(|reply| reply["data"].clone())
        .map_err(Failure::of)
    }
}

impl Relayed {
    async fn history(
        &self,
        api: &Arc<CloudApi>,
        place: &CloudPlace,
        act: &Act,
    ) -> Result<Value, RouteError> {
        api.message_history(&self.auth, place, &act.conversation.chat_id)
            .await
            .map_err(|error| Failure::of(error).into())
    }
    /// What the server knows of a message.
    async fn known(
        &self,
        api: &Arc<CloudApi>,
        place: &CloudPlace,
        act: &Act,
    ) -> Result<Known, RouteError> {
        let mut history = self.history(api, place, act).await?;
        if history["messageRecordVersion"].as_u64().unwrap_or(0)
            < u64::from(messages::MESSAGE_RECORD_VERSION)
        {
            return Ok(Known::Older(history));
        }
        let records: Vec<MessageRecord> = serde_json::from_value(history["messages"].take())
            .map_err(|error| {
                tracing::warn!(%error, "message records could not be read");
                RouteError::NoAnswer("unreadable message records".into())
            })?;
        Ok(records
            .into_iter()
            .find(|record| record.message_id == act.message_id)
            .map_or(Known::Missing, |record| Known::Record(Box::new(record))))
    }
}
enum Known {
    Record(Box<MessageRecord>),
    Missing,
    /// A server from before message records, and the history it has instead.
    Older(Value),
}
/// Whether it ended without its answer, so it can be tried again.
fn ended_badly(record: &MessageRecord) -> bool {
    matches!(
        record.state,
        MessageState::Failed | MessageState::Interrupted
    )
}

/// Do `attempt` until it is answered, for as long as a message gets. Every
/// attempt must be the same request.
async fn insist<F>(attempt: impl Fn() -> F) -> Result<Value, RouteError>
where
    F: Future<Output = Result<Value, RouteError>>,
{
    let started = tokio::time::Instant::now();
    let mut retries = 0;
    loop {
        let answer = tokio::time::timeout(budget::ATTEMPT, attempt())
            .await
            .unwrap_or_else(|_| Err(RouteError::NoAnswer("no answer in time".into())));
        if matches!(answer, Ok(_) | Err(RouteError::Refused(_))) {
            return answer;
        }
        retries += 1;
        let wait = budget::backoff(retries);
        if started.elapsed() + wait >= budget::CONFIRM {
            return answer;
        }
        tokio::time::sleep(wait).await;
    }
}
/// A control's request. An answer wakes a computer that slept while its turn
/// waited for it; nothing else does.
fn control(act: &Act, command: &SessionCommandPayload) -> Request {
    Request {
        command_id: act.message_id.clone(),
        session_id: act.conversation.chat_id.clone(),
        wake: match command {
            SessionCommandPayload::RespondInput { .. } => wire::WakePolicy::ExplicitResume,
            _ => wire::WakePolicy::PreserveSleep,
        },
        action: wire::Action::Submit {
            message_id: act.message_id.clone(),
            payload: command.clone(),
            attachments: vec![],
            based_on: None,
        },
    }
}

/// What a failed request means for its message.
enum Failure {
    Route(RouteError),
    /// A server from before message records wants a lost message reviewed
    /// before it takes another.
    ReviewFirst,
    /// The server has something under this id already.
    AlreadyTaken,
}
impl Failure {
    fn of(error: anyhow::Error) -> Self {
        use cloud::MessageFailure::*;
        Self::Route(match cloud::message_failure(&error) {
            Refused(reason) => RouteError::Refused(reason),
            ComputerNotReady => RouteError::NotYet("its computer is not ready"),
            ReviewFirst => return Self::ReviewFirst,
            AlreadyTaken => return Self::AlreadyTaken,
            NoAnswer => RouteError::NoAnswer(format!("{error:#}")),
        })
    }
}
impl From<Failure> for RouteError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Route(error) => error,
            Failure::ReviewFirst => Self::NoAnswer("an earlier message is being reviewed".into()),
            Failure::AlreadyTaken => Self::Refused("This was already done.".into()),
        }
    }
}

fn accepted(reply: &Value, message: &Submission) -> OutgoingState {
    let text = |key: &str| reply[key].as_str().map(str::to_owned);
    // Without a receipt the server is older.
    let receipt: Option<MessageReceipt> =
        serde_json::from_value(reply["message"].clone()).unwrap_or_default();
    OutgoingState::Accepted {
        queue_id: text("queuedItemId")
            .or_else(|| (message.intent == Intent::Queue).then(|| message.id.clone())),
        revision: receipt
            .as_ref()
            .map(|receipt| receipt.revision)
            .or_else(|| reply["revision"].as_i64()),
        command_id: text("executionCommandId").or_else(|| text("commandId")),
        waiting_for: receipt
            .and_then(|receipt| receipt.held_reason)
            .or_else(|| text("waitingFor")),
    }
}

#[async_trait]
impl Route for Relayed {
    async fn submit(&self, message: &Submission) -> Result<OutgoingState, RouteError> {
        let (api, place) = self.place(&message.conversation)?;
        let version = api
            .message_record_version(&self.auth, place)
            .await
            .map_err(|error| RouteError::from(Failure::of(error)))?;
        let reply = if version >= wire::MESSAGE_RECORD_VERSION {
            self.post(api, place, &message_request(message)).await
        } else {
            older_server::submit(self, api, place, message).await
        };
        match reply {
            Ok(reply) => Ok(accepted(&reply, message)),
            // The id is this message's alone, so what the server has under it
            // is an earlier attempt, in the shape an older or newer server
            // took it in.
            Err(Failure::AlreadyTaken) => {
                tracing::info!(message = %message.id, "an earlier attempt of this message had arrived");
                Ok(super::arrived(message))
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn act(&self, act: &Act) -> Result<Value, RouteError> {
        let (api, place) = self.place(&act.conversation)?;
        if let Verb::Control { command } = &act.verb {
            let request = control(act, command);
            return insist(|| async { Ok(self.post(api, place, &request).await?) }).await;
        }
        if act.verb == Verb::Dismiss {
            let Known::Record(record) = self.known(api, place, act).await? else {
                return Ok(json!({ "removed": false }));
            };
            let request = act_request(
                &uuid::Uuid::new_v4().to_string(),
                &record,
                messages::Verb::Dismiss,
            );
            return insist(|| async { Ok(self.post(api, place, &request).await?) }).await;
        }
        let (method, mut params) = engine_act(act)
            .ok_or_else(|| RouteError::Refused("This message can't be changed any more.".into()))?;
        // One action, however many attempts it takes.
        params["cloudCommandId"] = json!(uuid::Uuid::new_v4().to_string());
        insist(|| async {
            cloud::task_commands::act(
                api.clone(),
                self.auth.clone(),
                place,
                method,
                params.clone(),
            )
            .await
            .map_err(|error| match error {
                zuse_rpc::RpcError::Capability(code) if code == wire::TASK_UNREACHABLE => {
                    RouteError::NoAnswer(code)
                }
                error => RouteError::Refused(error.to_string()),
            })
        })
        .await
    }

    async fn withdraw(&self, act: &Act) -> Result<bool, RouteError> {
        let (api, place) = self.place(&act.conversation)?;
        let cancel = Act {
            verb: Verb::Cancel { revision: None },
            ..act.clone()
        };
        // Its row goes if it still waits. Whether it had left the queue, or
        // never came, only the history says.
        match self.act(&cancel).await {
            Ok(_) | Err(RouteError::Refused(_)) => {}
            Err(error) => return Err(error),
        }
        Ok(match self.known(api, place, act).await {
            Ok(Known::Record(record)) => record.state == MessageState::Cancelled,
            Ok(Known::Older(history)) => older_server::row(&history, &act.message_id).is_none(),
            // Without a conversation there is no message in it.
            Ok(Known::Missing) | Err(RouteError::Refused(_)) => true,
            Err(error) => return Err(error),
        })
    }

    async fn pick(&self, pick: &PickSettings) -> Result<SettingsView, RouteError> {
        let (api, place) = self.place(&pick.conversation)?;
        let session = &pick.conversation.chat_id;
        let view = api
            .pick_settings(&self.auth, place, session, &pick.pick)
            .await
            .map_err(|error| RouteError::from(Failure::of(error)))?;
        serde_json::from_value(view).map_err(|error| RouteError::NoAnswer(error.to_string()))
    }

    async fn again(&self, act: &Act) -> Result<Again, RouteError> {
        let (api, place) = self.place(&act.conversation)?;
        let record = match self.known(api, place, act).await? {
            Known::Record(record) => record,
            Known::Older(history) => return older_server::again(act, &history),
            Known::Missing => {
                return Err(RouteError::Refused(
                    "This message is no longer available to send again.".into(),
                ));
            }
        };
        // Another window or device retried it, or this Retry arrived and its
        // answer didn't: it waits, runs or is done.
        if !ended_badly(&record) {
            return Ok(Again::Same);
        }
        if !record.can_retry {
            return Err(RouteError::Refused(
                "This message can't be retried. Send it as a new message.".into(),
            ));
        }
        let request = act_request(
            &uuid::Uuid::new_v4().to_string(),
            &record,
            messages::Verb::Retry,
        );
        let answer = insist(|| async { Ok(self.post(api, place, &request).await?) }).await;
        let Err(refused @ RouteError::Refused(_)) = answer else {
            return answer.map(|_| Again::Same);
        };
        // The same, between the read and this request.
        match self.known(api, place, act).await? {
            Known::Record(now) if !ended_badly(&now) || now.attempt > record.attempt => {
                Ok(Again::Same)
            }
            _ => Err(refused),
        }
    }
}

#[cfg(test)]
mod tests;
