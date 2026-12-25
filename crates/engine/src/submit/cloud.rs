//! The outbox's server: the cloud service this engine is signed in to.
use super::{Placed, Server, UploadFailed};
use crate::cloud::{self, CloudApi, identity::CloudIdentity};
use async_trait::async_trait;
use futures::{StreamExt as _, stream::BoxStream};
use std::sync::Arc;
use zuse_protocol::{
    messages::{Answer, ReadQuery, Records, Refusal, answer_of},
    methods::outbox::{Conversation, LocalFile},
};

pub(crate) struct Cloud {
    /// The service this engine talks to; `None` until it is configured.
    api: Option<Arc<CloudApi>>,
    auth: CloudIdentity,
}
impl Cloud {
    pub(crate) fn new(api: Option<Arc<CloudApi>>, auth: CloudIdentity) -> Self {
        Self { api, auth }
    }
}
/// The request as the service is sent it. The frozen text is its own
/// canonical form, so every attempt carries the same bytes.
fn frozen(body: &str) -> Option<serde_json::Value> {
    serde_json::from_str(body).ok()
}

#[async_trait]
impl Server for Cloud {
    async fn submit(&self, to: &Conversation, body: &str) -> Answer {
        let (Some(api), Some(body)) = (&self.api, frozen(body)) else {
            return Answer::None;
        };
        let (status, reply) = api.submit_message(&self.auth, to, body).await;
        answer_of(status, &reply)
    }
    async fn act(&self, to: &Conversation, message: &str, body: &str) -> Answer {
        let (Some(api), Some(body)) = (&self.api, frozen(body)) else {
            return Answer::None;
        };
        let (status, reply) = api.act_on_message(&self.auth, to, message, body).await;
        answer_of(status, &reply)
    }
    async fn stop(&self, to: &Conversation, message: &str) -> bool {
        let Some(api) = &self.api else {
            return false;
        };
        let (status, reply) = api.stop_message(&self.auth, to, message).await;
        status == 200 || matches!(answer_of(status, &reply), Answer::Refused(_))
    }
    async fn read(&self, to: &Conversation, query: &ReadQuery) -> Option<Result<Records, Refusal>> {
        let api = self.api.as_ref()?;
        let (status, body) = api.read_messages(&self.auth, to, query).await;
        match (
            cloud::messages::records_of(status, &body),
            answer_of(status, &body),
        ) {
            (Some(records), _) => serde_json::from_value(records).ok().map(Ok),
            (None, Answer::Refused(refusal)) => Some(Err(refusal)),
            _ => None,
        }
    }
    async fn upload(
        &self,
        to: &Conversation,
        message: &str,
        upload: &str,
        file: &LocalFile,
        sent: &std::sync::atomic::AtomicU64,
    ) -> Result<Placed, UploadFailed> {
        let api = self
            .api
            .as_ref()
            .ok_or_else(|| UploadFailed::NoAnswer("cloud not configured".into()))?;
        cloud::messages::upload(api, &self.auth, to, message, upload, file, sent).await
    }
    fn open(&self, to: &Conversation) -> bool {
        cloud::messages::open(&self.auth, to)
    }
    fn changes(&self, to: &Conversation) -> BoxStream<'static, ()> {
        match &self.api {
            Some(api) => cloud::events::changes(api, &self.auth, &to.workspace_id),
            None => futures::stream::pending().boxed(),
        }
    }
}
