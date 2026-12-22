//! A conversation on a cloud computer: the server takes the message, whether
//! or not the computer runs.
use super::{Act, OutgoingState, Route, RouteError, Submission};
use crate::cloud::{self, CloudApi, identity::CloudIdentity};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::sync::Arc;
use zuse_protocol::{
    cloud_task_commands::{self as wire, Request},
    submit::{CloudPlace, FileRef, Intent, Settings, message_request},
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

/// What a failed request means for its message.
enum Failure {
    Route(RouteError),
    /// A server from before message records wants a lost message reviewed
    /// before it takes another.
    ReviewFirst,
}
impl Failure {
    fn of(error: anyhow::Error) -> Self {
        use cloud::MessageFailure::*;
        Self::Route(match cloud::message_failure(&error) {
            Refused(reason) => RouteError::Refused(reason),
            ComputerUpdating => RouteError::NotYet("its computer is updating"),
            ReviewFirst => return Self::ReviewFirst,
            NoAnswer => RouteError::NoAnswer(format!("{error:#}")),
        })
    }
}
impl From<Failure> for RouteError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Route(error) => error,
            Failure::ReviewFirst => Self::NoAnswer("an earlier message is being reviewed".into()),
        }
    }
}

fn accepted(reply: &Value, intent: Intent) -> OutgoingState {
    let text = |key: &str| reply[key].as_str().map(str::to_owned);
    OutgoingState::Accepted {
        queue_id: text("queuedItemId").or_else(|| {
            (intent == Intent::Queue)
                .then(|| text("id").or_else(|| text("commandId")))
                .flatten()
        }),
        revision: reply["revision"].as_i64(),
        command_id: text("executionCommandId").or_else(|| text("commandId")),
        waiting_for: text("waitingFor"),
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
            self.post(api, place, &message_request(message)).await?
        } else {
            older_server::submit(self, api, place, message).await?
        };
        Ok(accepted(&reply, message.intent))
    }

    async fn act(&self, act: &Act) -> Result<Value, RouteError> {
        let (api, place) = self.place(&act.conversation)?;
        let (method, mut params) = super::local::act(act)
            .ok_or_else(|| RouteError::Refused("This message can't be changed any more.".into()))?;
        params["cloudCommandId"] = json!(uuid::Uuid::new_v4().to_string());
        cloud::task_commands::act(api.clone(), self.auth.clone(), place, method, params)
            .await
            .map_err(|error| match error {
                zuse_rpc::RpcError::Capability(code) if code == wire::TASK_UNREACHABLE => {
                    RouteError::NoAnswer(code)
                }
                error => RouteError::Refused(error.to_string()),
            })
    }

    async fn again(&self, act: &Act) -> Result<Submission, RouteError> {
        let (api, place) = self.place(&act.conversation)?;
        let history = api
            .message_history(&self.auth, place, &act.conversation.chat_id)
            .await
            .map_err(|error| RouteError::from(Failure::of(error)))?;
        let row = history["commandAdmissions"]
            .as_array()
            .into_iter()
            .flatten()
            .rfind(|row| row["messageId"] == act.message_id.as_str())
            .ok_or_else(|| {
                RouteError::Refused("This message is no longer available to send again.".into())
            })?;
        sent_again(act, row)
    }
}

/// A message the server recorded, under a new id.
fn sent_again(act: &Act, row: &Value) -> Result<Submission, RouteError> {
    let files: Vec<zuse_protocol::cloud_assets::Asset> = match &row["attachments"] {
        Value::Null => Vec::new(),
        files => serde_json::from_value(files.clone()).map_err(|_| {
            RouteError::Refused("This message's files can't be read. Attach them again.".into())
        })?,
    };
    let selection: Option<wire::RunSelection> =
        serde_json::from_value(row["runSelection"].clone()).unwrap_or_default();
    Ok(Submission {
        id: uuid::Uuid::new_v4().to_string(),
        conversation: act.conversation.clone(),
        text: row["text"].as_str().unwrap_or_default().to_owned(),
        files: files.into_iter().map(FileRef::Held).collect(),
        settings: selection.map(|selection| Settings {
            harness: Some(selection.harness),
            model: Some(selection.model),
            reasoning: selection.reasoning,
            model_options: selection.model_options,
            sandbox: selection.sandbox,
            plan: selection.plan.unwrap_or(false),
            payer: selection.payer,
        }),
        intent: Intent::Run,
        place: Default::default(),
    })
}

#[cfg(test)]
mod tests;
