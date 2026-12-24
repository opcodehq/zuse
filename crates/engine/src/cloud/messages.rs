//! The server's three message routes ([`zuse_protocol::messages`]), and a
//! message's files on their way to its computer.
//!
//! ```text
//! SubmitMessage ─▶ POST …/conversations/{session}/messages            ─▶ receipt | refusal
//! ActOnMessage  ─▶ POST …/conversations/{session}/messages/{id}/act   ─▶ receipt | refusal
//! ReadMessages  ─▶ GET  …/conversations/{session}/messages?since&ids&limit ─▶ records | refusal
//! ```
//!
//! Nothing is kept here and nothing is sent twice: each call is one request.
//! Whoever owns the message (the outbox in [`crate::submit`], or a browser's
//! own) sends the same request again until it is answered.
use super::{Auth, CloudApi};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use zuse_protocol::{
    cloud_assets::{Asset, CHUNK_BYTES, committed_name},
    messages::{Answer, ReadQuery, Records, act_path, answer_of, messages_path},
    methods::{
        self,
        outbox::{Conversation, LocalFile},
    },
};
use zuse_rpc::{RpcError, RpcReply};

/// `{expectedAccountId, expectedOrganizationId, workspaceId, sessionId}`, as
/// every scoped cloud call names them.
pub(crate) fn conversation(params: &Value) -> Result<Conversation, RpcError> {
    let text = |key: &str| {
        params[key]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let need =
        |key: &str| text(key).ok_or_else(|| RpcError::BadParams(format!("{key} is required")));
    Ok(Conversation {
        account_id: need("expectedAccountId")?,
        organization_id: text("expectedOrganizationId"),
        workspace_id: need("workspaceId")?,
        session_id: need("sessionId")?,
    })
}

/// Whether `auth` is the account and workspace `to` is sent as. While it is
/// not, nobody can be asked.
pub(crate) fn open(auth: &Auth, to: &Conversation) -> bool {
    auth.user_id().as_deref() == Some(&to.account_id)
        && auth.state().org_id() == to.organization_id.as_deref()
}

impl CloudApi {
    /// One request to a message route: its status and body, or `(0, [])`
    /// when there was no reply.
    async fn message_exchange(
        &self,
        token: &str,
        to: &Conversation,
        path: &[&str],
        body: Option<Value>,
        query: &[(String, String)],
    ) -> (u16, Vec<u8>) {
        let verb = if body.is_some() {
            reqwest::Method::POST
        } else {
            reqwest::Method::GET
        };
        let organization = to.organization_id.as_deref();
        match self
            .exchange(token, path, body, organization, query, verb)
            .await
        {
            Ok((status, body)) => (status.as_u16(), body),
            Err(_) => (0, Vec::new()),
        }
    }
    async fn message_reply(
        &self,
        auth: &Auth,
        to: &Conversation,
        path: &[&str],
        body: Option<Value>,
        query: &[(String, String)],
    ) -> (u16, Vec<u8>) {
        if !open(auth, to) {
            return (0, Vec::new());
        }
        let Ok(token) = auth.access_token().await else {
            return (0, Vec::new());
        };
        self.message_exchange(&token, to, path, body, query).await
    }
    /// Post `submit` (the contract's `Submit`), once.
    pub(crate) async fn submit_message(
        &self,
        auth: &Auth,
        to: &Conversation,
        submit: Value,
    ) -> (u16, Vec<u8>) {
        let message = submit["messageId"].as_str().unwrap_or_default().to_owned();
        tracing::info!(event = "submit_sent", workspace = %to.workspace_id, session = %to.session_id, message_id = %message, "ref" = %zuse_message_trace::ref_of(&message));
        let path = messages_path(&to.workspace_id, &to.session_id);
        self.message_reply(auth, to, &path, Some(submit), &[]).await
    }
    /// Post `act` (the contract's `Act`) on `message`, once.
    pub(crate) async fn act_on_message(
        &self,
        auth: &Auth,
        to: &Conversation,
        message: &str,
        act: Value,
    ) -> (u16, Vec<u8>) {
        let path = act_path(&to.workspace_id, &to.session_id, message);
        self.message_reply(auth, to, &path, Some(act), &[]).await
    }
    /// Ask, once, to stop the turn of `message`. Every time it is asked is
    /// the same command.
    pub(crate) async fn stop_message(
        &self,
        auth: &Auth,
        to: &Conversation,
        message: &str,
    ) -> (u16, Vec<u8>) {
        use zuse_protocol::cloud_task_commands as wire;
        let request = wire::Request {
            command_id: format!("stop:{message}"),
            session_id: to.session_id.clone(),
            action: wire::Action::Submit {
                message_id: message.to_owned(),
                payload: zuse_protocol::session_commands::SessionCommandPayload::Interrupt {},
                attachments: vec![],
                based_on: None,
            },
            wake: wire::WakePolicy::PreserveSleep,
        };
        let path = [
            "v1",
            "cloud",
            "workspaces",
            &to.workspace_id,
            "task-commands",
        ];
        self.message_reply(auth, to, &path, Some(serde_json::json!(request)), &[])
            .await
    }
    /// Read the conversation's messages, once.
    pub(crate) async fn read_messages(
        &self,
        auth: &Auth,
        to: &Conversation,
        query: &ReadQuery,
    ) -> (u16, Vec<u8>) {
        let mut pairs = Vec::new();
        if let Some(since) = query.since {
            pairs.push(("since".to_owned(), since.to_string()));
        }
        if let Some(ids) = query.ids.as_ref().filter(|ids| !ids.is_empty()) {
            pairs.push(("ids".to_owned(), ids.clone()));
        }
        if let Some(limit) = query.limit {
            pairs.push(("limit".to_owned(), limit.to_string()));
        }
        let path = messages_path(&to.workspace_id, &to.session_id);
        self.message_reply(auth, to, &path, None, &pairs).await
    }
}

/// The server's own records in a reply to a read, or `None` when it holds
/// none.
pub(crate) fn records_of(status: u16, body: &[u8]) -> Option<Value> {
    let whole: Value = serde_json::from_slice(body).ok()?;
    (status == 200 && serde_json::from_value::<Records>(whole.clone()).is_ok()).then_some(whole)
}

/// `{since?, ids?, limit?}` of a `ReadMessages` call.
fn read_query(params: &Value) -> Result<ReadQuery, RpcError> {
    let bad = |what: &str| RpcError::BadParams(what.into());
    let mut query = ReadQuery::default();
    if !params["since"].is_null() {
        let since = params["since"].as_i64();
        query.since = Some(since.ok_or_else(|| bad("since is a revision"))?);
    }
    if !params["ids"].is_null() {
        let ids = params["ids"]
            .as_array()
            .and_then(|ids| ids.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
            .filter(|ids| ids.iter().all(|id| !id.is_empty() && !id.contains(',')))
            .ok_or_else(|| bad("ids are message ids"))?;
        query.ids = (!ids.is_empty()).then(|| ids.join(","));
    }
    if !params["limit"].is_null() {
        let limit = params["limit"]
            .as_u64()
            .filter(|limit| (1..=zuse_protocol::messages::MAX_READ as u64).contains(limit))
            .ok_or_else(|| bad("limit is 1 to 200"))?;
        query.limit = Some(limit as usize);
    }
    Ok(query)
}

/// `{receipt}` or `{refusal}` with the server's own body; no answer is the
/// error [`methods::MESSAGE_NO_ANSWER`].
fn answered(status: u16, body: &[u8]) -> Result<Value, RpcError> {
    let whole = || serde_json::from_slice::<Value>(body).unwrap_or(Value::Null);
    match answer_of(status, body) {
        Answer::Receipt(_) => Ok(json!({ "receipt": whole() })),
        Answer::Refused(_) => Ok(json!({ "refusal": whole() })),
        Answer::None => Err(RpcError::Capability(methods::MESSAGE_NO_ANSWER.into())),
    }
}

/// What a read is answered: the records as the server sent them, or
/// `{refusal}`, which is final.
fn read_answered(status: u16, body: &[u8]) -> Result<Value, RpcError> {
    match records_of(status, body) {
        Some(records) => Ok(records),
        // A receipt answers no read.
        None if status == 200 => Err(RpcError::Capability(methods::MESSAGE_NO_ANSWER.into())),
        None => answered(status, body),
    }
}

/// Serve `SubmitMessage`, `ActOnMessage` and `ReadMessages`.
///
/// Every call names its conversation as
/// `{expectedAccountId, expectedOrganizationId?, workspaceId, sessionId}`.
/// - `SubmitMessage {…, submit}` and `ActOnMessage {…, messageId, act}` answer
///   `{receipt}` or `{refusal}`.
/// - `ReadMessages {…, since?, ids?, limit?}` answers the records, or
///   `{refusal}`.
/// - No answer is the error [`methods::MESSAGE_NO_ANSWER`]: send the same
///   call again. So is every other error of these calls.
pub(crate) async fn handle(
    api: &CloudApi,
    auth: &Auth,
    method: &str,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let to = conversation(&params)?;
    let object = |key: &str| {
        Some(params[key].clone())
            .filter(Value::is_object)
            .ok_or_else(|| RpcError::BadParams(format!("{key} is required")))
    };
    let id = |value: &Value| {
        value
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 128)
            .map(str::to_owned)
            .ok_or_else(|| RpcError::BadParams("messageId is required".into()))
    };
    let reply = match method {
        methods::SUBMIT_MESSAGE => {
            let submit = object("submit")?;
            id(&submit["messageId"])?;
            let (status, body) = api.submit_message(auth, &to, submit).await;
            answered(status, &body)
        }
        methods::ACT_ON_MESSAGE => {
            let message = id(&params["messageId"])?;
            let (status, body) = api
                .act_on_message(auth, &to, &message, object("act")?)
                .await;
            answered(status, &body)
        }
        methods::READ_MESSAGES => {
            let (status, body) = api.read_messages(auth, &to, &read_query(&params)?).await;
            read_answered(status, &body)
        }
        _ => return Err(RpcError::UnknownMethod(method.into())),
    };
    if reply.is_err() {
        tracing::info!(method, workspace = %to.workspace_id, session = %to.session_id, "a message call got no answer");
    }
    RpcReply::value(&reply?)
}

// ------------------------------------------------------------------ files

/// Where a computer finds a file of a message.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Placed {
    /// The server holds it until the message is done.
    Held(Asset),
    /// On the computer itself, by its path there.
    Path(String),
}
/// Why a file is not where its computer can read it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum UploadFailed {
    /// Try the same file again.
    NoAnswer(String),
    /// Final. A refusal code of [`methods::outbox`].
    Refused(&'static str),
}

/// A chunk to a connected computer rides one relay frame, capped at 1 MiB.
const COMPUTER_CHUNK: usize = 510_000;
const COMPUTER_CHUNK_WAIT: Duration = Duration::from_secs(30);
const COMMIT_WAIT: Duration = Duration::from_secs(150);
const STORAGE_CHUNK_WAIT: Duration = Duration::from_secs(60);
/// Storage answers a write in most of a second however small: chunks overlap.
const STORAGE_AT_ONCE: usize = 8;

/// Put `file` where `to`'s computer can read it: straight to the computer
/// while this engine is connected to it, else (or when that fails) straight
/// to object storage. A file's bytes never pass through the API server.
/// `upload` names this file of this message, the same on every attempt.
pub(crate) async fn upload(
    api: &Arc<CloudApi>,
    auth: &Auth,
    to: &Conversation,
    message: &str,
    upload: &str,
    file: &LocalFile,
    sent: &AtomicU64,
) -> Result<Placed, UploadFailed> {
    use methods::outbox::{FILE_TOO_LARGE, FILE_UNREADABLE};
    if !open(auth, to) {
        return Err(UploadFailed::NoAnswer(
            "another account or workspace is open".into(),
        ));
    }
    let path = file.path.clone();
    let bytes = tokio::task::spawn_blocking(move || std::fs::read(path))
        .await
        .map_err(|error| UploadFailed::NoAnswer(error.to_string()))?
        .map_err(|error| {
            tracing::error!(event = "upload_failed", message_id = %message, "ref" = %zuse_message_trace::ref_of(message), %error, code = FILE_UNREADABLE, "a message's file could not be read");
            UploadFailed::Refused(FILE_UNREADABLE)
        })?;
    if bytes.len() > zuse_protocol::cloud_assets::MAX_BYTES {
        return Err(UploadFailed::Refused(FILE_TOO_LARGE));
    }
    tracing::info!(event = "upload_started", message_id = %message, "ref" = %zuse_message_trace::ref_of(message), bytes = bytes.len());
    let organization = to.organization_id.as_deref();
    let computer =
        super::environment::connected(api, &to.account_id, organization, &to.workspace_id);
    if let Some(computer) = computer {
        match to_computer(&computer, upload, &file.name, &bytes, sent).await {
            Ok(path) => {
                tracing::info!(event = "upload_finished", message_id = %message, "ref" = %zuse_message_trace::ref_of(message), route = "computer");
                return Ok(Placed::Path(path));
            }
            Err(error) => {
                tracing::warn!(message_id = %message, %error, "a file goes to object storage instead of its computer");
                sent.store(0, Ordering::Relaxed);
            }
        }
    }
    match to_storage(api, auth, to, upload, &file.name, &bytes, sent).await {
        Ok(asset) => {
            tracing::info!(event = "upload_finished", message_id = %message, "ref" = %zuse_message_trace::ref_of(message), route = "storage");
            Ok(Placed::Held(asset))
        }
        Err(error) => {
            let failed = upload_failure(&error);
            tracing::warn!(event = "upload_failed", message_id = %message, "ref" = %zuse_message_trace::ref_of(message), error = %format!("{error:#}"), ?failed);
            Err(failed)
        }
    }
}

async fn to_computer(
    computer: &zuse_rpc::RpcClient,
    upload: &str,
    name: &str,
    bytes: &[u8],
    sent: &AtomicU64,
) -> Result<String, String> {
    let call = |method: &'static str, params: Value, wait: Duration| async move {
        tokio::time::timeout(wait, computer.call(method, params))
            .await
            .map_err(|_| "no answer in time".to_owned())?
            .map_err(|error| error.to_string())
    };
    // An empty file still sends one empty chunk: a commit needs it staged.
    let chunks: Vec<&[u8]> = if bytes.is_empty() {
        vec![bytes]
    } else {
        bytes.chunks(COMPUTER_CHUNK).collect()
    };
    for (seq, chunk) in chunks.into_iter().enumerate() {
        let params = json!({"uploadId": upload, "seq": seq, "data": STANDARD.encode(chunk)});
        call(methods::UPLOAD_CHUNK, params, COMPUTER_CHUNK_WAIT).await?;
        sent.fetch_add(chunk.len() as u64, Ordering::Relaxed);
    }
    let params = json!({"uploadId": upload, "fileName": name});
    let reply = call(methods::UPLOAD_COMMIT, params, COMMIT_WAIT).await?;
    reply["path"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "the computer didn't say where it put the file".into())
}

async fn to_storage(
    api: &Arc<CloudApi>,
    auth: &Auth,
    to: &Conversation,
    upload: &str,
    name: &str,
    bytes: &[u8],
    sent: &AtomicU64,
) -> anyhow::Result<Asset> {
    use futures::{StreamExt as _, TryStreamExt as _};
    let organization = to.organization_id.as_deref();
    let forward = |method: &'static str, params: Value, wait: Duration| async move {
        let sent = super::task_commands::assets::forward(
            api,
            auth,
            &to.account_id,
            organization,
            &to.workspace_id,
            method,
            params,
        );
        tokio::time::timeout(wait, sent)
            .await
            .map_err(|_| anyhow::Error::new(super::CloudUnreachable("Storage didn't answer.")))?
    };
    let chunks: Vec<&[u8]> = if bytes.is_empty() {
        vec![bytes]
    } else {
        bytes.chunks(CHUNK_BYTES).collect()
    };
    // The engine seals the bytes and puts them in storage itself: a service
    // that can't hand out links refuses the file.
    let size = bytes.len();
    let parts: Vec<(Value, u64)> = chunks
        .into_iter()
        .enumerate()
        .map(|(seq, chunk)| {
            let part = json!({"uploadId": upload, "seq": seq, "size": size,
                "data": STANDARD.encode(chunk), "directOnly": true});
            (part, chunk.len() as u64)
        })
        .collect();
    futures::stream::iter(parts)
        .map(|(params, bytes)| async move {
            forward(methods::UPLOAD_CHUNK, params, STORAGE_CHUNK_WAIT).await?;
            sent.fetch_add(bytes, Ordering::Relaxed);
            anyhow::Ok(())
        })
        .buffer_unordered(STORAGE_AT_ONCE)
        .try_for_each(|()| async { Ok(()) })
        .await?;
    let params = json!({"uploadId": upload, "fileName": committed_name(name)});
    let reply = forward(methods::UPLOAD_COMMIT, params, COMMIT_WAIT).await?;
    Ok(serde_json::from_value(reply["asset"].clone())?)
}

/// Storage that did not answer, answered an error of its own or lost what was
/// staged is asked again; anything it said about the file itself is final.
fn upload_failure(error: &anyhow::Error) -> UploadFailed {
    let text = format!("{error:#}");
    let again = error.downcast_ref::<super::CloudUnreachable>().is_some()
        || error
            .downcast_ref::<super::CloudHttpFailure>()
            .is_some_and(|failure| failure.status() >= 500 || failure.status() == 429)
        || error.downcast_ref::<reqwest::Error>().is_some()
        || zuse_protocol::cloud_assets::staging_missing(&text)
        || text.contains("The cloud account changed");
    if again {
        UploadFailed::NoAnswer(text)
    } else {
        UploadFailed::Refused(methods::outbox::FILE_REFUSED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to() -> Conversation {
        Conversation {
            account_id: "user_1".into(),
            organization_id: Some("org_1".into()),
            workspace_id: "ws-1".into(),
            session_id: "sess-1".into(),
        }
    }

    #[test]
    fn only_a_receipt_or_a_refusal_is_an_answer() {
        let receipt = br#"{"messageId":"m1","state":"held","heldReason":"computer-asleep","attempt":1,"revision":7,"later":"kept"}"#;
        // The server's own body, fields this build does not know included.
        assert_eq!(
            answered(200, receipt).unwrap()["receipt"]["later"],
            json!("kept")
        );
        let refusal = br#"{"reason":"model-not-offered","code":"cloud_task_model_not_installed"}"#;
        assert_eq!(
            answered(409, refusal).unwrap(),
            json!({"refusal":{"reason":"model-not-offered","code":"cloud_task_model_not_installed"}})
        );
        for (status, body) in [
            (0, &b""[..]),
            (200, b"{}"),
            (200, b"ok"),
            // An older server, a proxy, an error page.
            (404, br#"{"error":"not_found"}"#),
            (404, b""),
            (409, br#"{"error":"cloud_task_queue_full"}"#),
            (502, b"<html>"),
            // A refusal is a 4xx.
            (500, &refusal[..]),
            (200, &refusal[..]),
        ] {
            let no_answer = RpcError::Capability(methods::MESSAGE_NO_ANSWER.into());
            assert_eq!(
                answered(status, body).unwrap_err().to_string(),
                no_answer.to_string(),
                "{status} {:?}",
                String::from_utf8_lossy(body)
            );
        }
    }

    /// A read the server refuses is refused for good: the caller is told so,
    /// with the server's own body, instead of asking for ever.
    #[test]
    fn a_read_is_answered_with_records_or_with_the_servers_refusal() {
        let records = json!({"records":[],"revision":4,"more":false,"settings":{"sessionId":"sess-1","revision":4},"later":"kept"});
        let whole = records.to_string();
        assert!(records_of(200, whole.as_bytes()).is_some(), "a fixture");
        assert_eq!(read_answered(200, whole.as_bytes()).unwrap(), records);
        let refusal =
            br#"{"reason":"conversation-unavailable","code":"cloud_conversation_deleted"}"#;
        for status in [403, 404, 409] {
            assert_eq!(
                read_answered(status, refusal).unwrap(),
                json!({"refusal":{"reason":"conversation-unavailable","code":"cloud_conversation_deleted"}}),
                "{status}"
            );
        }
        let receipt = br#"{"messageId":"m1","state":"accepted","attempt":1,"revision":7}"#;
        for (status, body) in [
            (0, &b""[..]),
            (200, b"{}"),
            (200, &receipt[..]),
            (200, &refusal[..]),
            (404, br#"{"error":"not_found"}"#),
            (404, b""),
            (500, &refusal[..]),
            (502, b"<html>"),
        ] {
            assert_eq!(
                read_answered(status, body).unwrap_err().to_string(),
                RpcError::Capability(methods::MESSAGE_NO_ANSWER.into()).to_string(),
                "{status} {:?}",
                String::from_utf8_lossy(body)
            );
        }
    }

    #[test]
    fn a_read_asks_for_what_it_was_given() {
        assert_eq!(read_query(&json!({})).unwrap(), ReadQuery::default());
        assert_eq!(
            read_query(&json!({"since":12,"ids":["a","b"],"limit":200})).unwrap(),
            ReadQuery {
                since: Some(12),
                ids: Some("a,b".into()),
                limit: Some(200)
            }
        );
        for bad in [
            json!({"since":"1"}),
            json!({"ids":"a"}),
            json!({"ids":["a,b"]}),
            json!({"limit":201}),
            json!({"limit":0}),
        ] {
            assert!(read_query(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_call_names_its_conversation() {
        let named = json!({"expectedAccountId":"user_1","expectedOrganizationId":"org_1","workspaceId":"ws-1","sessionId":"sess-1"});
        assert_eq!(conversation(&named).unwrap(), to());
        let mut personal = named.clone();
        personal["expectedOrganizationId"] = Value::Null;
        assert_eq!(conversation(&personal).unwrap().organization_id, None);
        for missing in ["expectedAccountId", "workspaceId", "sessionId"] {
            let mut params = named.clone();
            params[missing] = Value::Null;
            assert!(conversation(&params).is_err(), "{missing}");
        }
    }

    /// The three routes, their bodies and their queries, against a server.
    #[tokio::test]
    async fn each_call_is_one_request_to_its_route() {
        use axum::{
            Router,
            body::Bytes,
            extract::{OriginalUri, State},
            http::Method,
        };
        use std::sync::Mutex;
        type Seen = Arc<Mutex<Vec<(String, String, Value)>>>;
        async fn route(
            State(seen): State<Seen>,
            method: Method,
            OriginalUri(uri): OriginalUri,
            body: Bytes,
        ) -> (axum::http::StatusCode, String) {
            let path = uri
                .path_and_query()
                .map(|path| path.as_str().to_owned())
                .unwrap_or_default();
            seen.lock().unwrap().push((
                method.to_string(),
                path.clone(),
                serde_json::from_slice(&body).unwrap_or(Value::Null),
            ));
            if path.ends_with("/m1/act") {
                let refusal = json!({"reason":"message-changed","code":"cloud_task_queue_changed"});
                return (axum::http::StatusCode::CONFLICT, refusal.to_string());
            }
            let reply = json!({"messageId":"m1","state":"accepted","attempt":1,"revision":3});
            (axum::http::StatusCode::OK, reply.to_string())
        }
        let seen = Seen::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(route).with_state(seen.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let api = CloudApi::new(&origin).unwrap();
        let to = to();
        let base = "/v1/cloud/workspaces/ws-1/conversations/sess-1/messages";

        let submit = json!({"messageId":"m1","content":{"text":"hi"},"intent":"run"});
        let path = messages_path(&to.workspace_id, &to.session_id);
        let (status, body) = api
            .message_exchange("token", &to, &path, Some(submit.clone()), &[])
            .await;
        assert!(matches!(answer_of(status, &body), Answer::Receipt(_)));

        let act = json!({"verb":"cancel"});
        let act_path = act_path(&to.workspace_id, &to.session_id, "m1");
        let (status, body) = api
            .message_exchange("token", &to, &act_path, Some(act.clone()), &[])
            .await;
        assert!(matches!(answer_of(status, &body), Answer::Refused(_)));

        let query = [
            ("since".to_owned(), "3".to_owned()),
            ("ids".to_owned(), "m1,m2".to_owned()),
        ];
        api.message_exchange("token", &to, &path, None, &query)
            .await;

        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                ("POST".to_owned(), base.to_owned(), submit),
                ("POST".to_owned(), format!("{base}/m1/act"), act),
                (
                    "GET".to_owned(),
                    format!("{base}?since=3&ids=m1%2Cm2"),
                    Value::Null
                ),
            ]
        );

        // A server that is not there is no answer, never a refusal.
        let gone = CloudApi::new("http://127.0.0.1:9").unwrap();
        let (status, body) = gone
            .message_exchange("token", &to, &path, Some(json!({})), &[])
            .await;
        assert_eq!(answer_of(status, &body), Answer::None);
    }

    #[test]
    fn storage_that_did_not_answer_is_asked_again_and_a_refused_file_is_final() {
        let again = [
            anyhow::Error::new(crate::cloud::CloudUnreachable("down")),
            anyhow::anyhow!("Unknown or expired upload"),
            anyhow::anyhow!("The cloud account changed. Reopen this computer."),
        ];
        for error in again {
            assert!(
                matches!(upload_failure(&error), UploadFailed::NoAnswer(_)),
                "{error:#}"
            );
        }
        assert_eq!(
            upload_failure(&anyhow::anyhow!(
                "Cloud upload receipt does not match its bytes."
            )),
            UploadFailed::Refused(methods::outbox::FILE_REFUSED)
        );
    }
}
