//! The server's three message routes, passed through as they are.
//!
//! ```text
//! SubmitMessage ─▶ POST …/conversations/{session}/messages            ─▶ receipt | refusal
//! ActOnMessage  ─▶ POST …/conversations/{session}/messages/{id}/act   ─▶ receipt | refusal
//! ReadMessages  ─▶ GET  …/conversations/{session}/messages?since&ids&limit ─▶ records
//! ```
//!
//! Nothing is kept here and nothing is sent twice: the caller owns the message
//! and sends the same request again until it is answered. An answer is a
//! receipt, or a refusal (a 4xx whose body has `reason` and `code`), which is
//! final. Everything else (no connection, a timeout, a 5xx, a bare 404, a body
//! that is neither) is no answer.
use super::{Auth, CloudApi};
use serde_json::{Value, json};
use zuse_protocol::methods;
use zuse_rpc::{RpcError, RpcReply};

/// A cloud conversation and the account it is sent for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Place {
    pub account: String,
    pub organization: Option<String>,
    pub workspace: String,
    pub session: String,
}
impl Place {
    /// `{expectedAccountId, expectedOrganizationId, workspaceId, sessionId}`,
    /// as every scoped cloud call names them.
    fn of(params: &Value) -> Result<Self, RpcError> {
        let text = |key: &str| {
            params[key]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let need =
            |key: &str| text(key).ok_or_else(|| RpcError::BadParams(format!("{key} is required")));
        Ok(Self {
            account: need("expectedAccountId")?,
            organization: text("expectedOrganizationId"),
            workspace: need("workspaceId")?,
            session: need("sessionId")?,
        })
    }
    fn path<'a>(&'a self, rest: &[&'a str]) -> Vec<&'a str> {
        let mut path = vec![
            "v1",
            "cloud",
            "workspaces",
            &self.workspace,
            "conversations",
            &self.session,
            "messages",
        ];
        path.extend_from_slice(rest);
        path
    }
}

/// What the server said about a message.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Answer {
    /// It has the message; the body says where it is.
    Receipt(Value),
    /// Final: it does not take this. The body is `{reason, code}`.
    Refusal(Value),
}
impl Answer {
    fn reply(&self) -> Value {
        match self {
            Self::Receipt(receipt) => json!({ "receipt": receipt }),
            Self::Refusal(refusal) => json!({ "refusal": refusal }),
        }
    }
}
/// The request may or may not have arrived. Why, for the log only.
#[derive(Debug, PartialEq)]
pub(crate) struct NoAnswer(pub String);
impl NoAnswer {
    fn rpc(self) -> RpcError {
        RpcError::Capability(methods::MESSAGE_NO_ANSWER.into())
    }
}

/// Read a reply about `message`. Only a receipt for this message or a refusal
/// is an answer.
fn answer(status: reqwest::StatusCode, body: &[u8], message: &str) -> Result<Answer, NoAnswer> {
    let unread = || NoAnswer(format!("status {}", status.as_u16()));
    let body: Value = serde_json::from_slice(body).map_err(|_| unread())?;
    if status.is_success() {
        return (body["messageId"].as_str() == Some(message) && body["state"].is_string())
            .then_some(Answer::Receipt(body))
            .ok_or_else(unread);
    }
    (status.is_client_error() && body["reason"].is_string() && body["code"].is_string())
        .then_some(Answer::Refusal(body))
        .ok_or_else(unread)
}

impl CloudApi {
    async fn message_token(&self, auth: &Auth, place: &Place) -> Result<String, NoAnswer> {
        // Another account or workspace is signed in: nobody was asked.
        if auth.user_id().as_deref() != Some(&place.account)
            || auth.state().org_id() != place.organization.as_deref()
        {
            return Err(NoAnswer("another account or workspace is open".into()));
        }
        auth.access_token()
            .await
            .map_err(|error| NoAnswer(format!("no credential: {error:#}")))
    }
    async fn message_exchange(
        &self,
        token: &str,
        place: &Place,
        rest: &[&str],
        body: Option<Value>,
        query: &[(String, String)],
    ) -> Result<(reqwest::StatusCode, Vec<u8>), NoAnswer> {
        let verb = if body.is_some() {
            reqwest::Method::POST
        } else {
            reqwest::Method::GET
        };
        self.exchange(
            token,
            &place.path(rest),
            body,
            place.organization.as_deref(),
            query,
            verb,
        )
        .await
        .map_err(|error| NoAnswer(format!("{error:#}")))
    }
    /// Hand `submit` (the contract's `Submit`) to the server, once.
    pub(crate) async fn submit_message(
        &self,
        auth: &Auth,
        place: &Place,
        submit: Value,
    ) -> Result<Answer, NoAnswer> {
        let message = submit["messageId"].as_str().unwrap_or_default().to_owned();
        let token = self.message_token(auth, place).await?;
        tracing::info!(event = "submit_sent", workspace = %place.workspace, session = %place.session, %message);
        let (status, body) = self
            .message_exchange(&token, place, &[], Some(submit), &[])
            .await?;
        answer(status, &body, &message)
    }
    /// Hand `act` (the contract's `Act`) on `message` to the server, once.
    pub(crate) async fn act_on_message(
        &self,
        auth: &Auth,
        place: &Place,
        message: &str,
        act: Value,
    ) -> Result<Answer, NoAnswer> {
        let token = self.message_token(auth, place).await?;
        let (status, body) = self
            .message_exchange(&token, place, &[message, "act"], Some(act), &[])
            .await?;
        answer(status, &body, message)
    }
    /// The contract's `Records`: without `since`, every unfinished record and
    /// the newest finished ones.
    pub(crate) async fn read_messages(
        &self,
        auth: &Auth,
        place: &Place,
        query: &[(String, String)],
    ) -> Result<Value, NoAnswer> {
        let token = self.message_token(auth, place).await?;
        let (status, body) = self
            .message_exchange(&token, place, &[], None, query)
            .await?;
        let unread = || NoAnswer(format!("status {}", status.as_u16()));
        let records: Value = serde_json::from_slice(&body).map_err(|_| unread())?;
        (status.is_success() && records["records"].is_array() && records["revision"].is_i64())
            .then_some(records)
            .ok_or_else(unread)
    }
}

/// `{since?, ids?, limit?}` of a `ReadMessages` call as the route's query.
fn read_query(params: &Value) -> Result<Vec<(String, String)>, RpcError> {
    let bad = |what: &str| RpcError::BadParams(what.into());
    let mut query = Vec::new();
    if !params["since"].is_null() {
        let since = params["since"]
            .as_i64()
            .ok_or_else(|| bad("since is a revision"))?;
        query.push(("since".to_owned(), since.to_string()));
    }
    if !params["ids"].is_null() {
        let ids = params["ids"]
            .as_array()
            .and_then(|ids| ids.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
            .filter(|ids| ids.iter().all(|id| !id.is_empty() && !id.contains(',')))
            .ok_or_else(|| bad("ids are message ids"))?;
        if !ids.is_empty() {
            query.push(("ids".to_owned(), ids.join(",")));
        }
    }
    if !params["limit"].is_null() {
        let limit = params["limit"]
            .as_u64()
            .filter(|limit| (1..=200).contains(limit))
            .ok_or_else(|| bad("limit is 1 to 200"))?;
        query.push(("limit".to_owned(), limit.to_string()));
    }
    Ok(query)
}

/// Serve `SubmitMessage`, `ActOnMessage` and `ReadMessages`.
///
/// Every call names its conversation as
/// `{expectedAccountId, expectedOrganizationId?, workspaceId, sessionId}`.
/// - `SubmitMessage {…, submit}` and `ActOnMessage {…, messageId, act}` answer
///   `{receipt}` or `{refusal}`.
/// - `ReadMessages {…, since?, ids?, limit?}` answers the records.
/// - No answer is the error [`methods::MESSAGE_NO_ANSWER`]: send the same
///   call again. So is every other error of these calls.
pub(crate) async fn handle(
    api: &CloudApi,
    auth: &Auth,
    method: &str,
    params: Value,
) -> Result<RpcReply, RpcError> {
    let place = Place::of(&params)?;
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
    let answered = match method {
        methods::SUBMIT_MESSAGE => {
            let submit = object("submit")?;
            id(&submit["messageId"])?;
            api.submit_message(auth, &place, submit)
                .await
                .map(|answer| answer.reply())
        }
        methods::ACT_ON_MESSAGE => {
            let message = id(&params["messageId"])?;
            api.act_on_message(auth, &place, &message, object("act")?)
                .await
                .map(|answer| answer.reply())
        }
        methods::READ_MESSAGES => api.read_messages(auth, &place, &read_query(&params)?).await,
        _ => return Err(RpcError::UnknownMethod(method.into())),
    };
    match answered {
        Ok(reply) => RpcReply::value(&reply),
        Err(error) => {
            tracing::info!(method, workspace = %place.workspace, session = %place.session, reason = %error.0, "a message call got no answer");
            Err(error.rpc())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::StatusCode;

    fn place() -> Place {
        Place {
            account: "user_1".into(),
            organization: Some("org_1".into()),
            workspace: "ws-1".into(),
            session: "sess-1".into(),
        }
    }

    #[test]
    fn only_a_receipt_for_this_message_or_a_refusal_is_an_answer() {
        let receipt = br#"{"messageId":"m1","state":"held","heldReason":"computer-asleep","attempt":1,"revision":7}"#;
        assert!(matches!(
            answer(StatusCode::OK, receipt, "m1"),
            Ok(Answer::Receipt(body)) if body["revision"] == 7
        ));
        // A repeat of the id is answered the same way.
        assert!(matches!(
            answer(StatusCode::OK, receipt, "m1"),
            Ok(Answer::Receipt(_))
        ));
        let refusal = br#"{"reason":"model-not-offered","code":"cloud_task_model_not_installed"}"#;
        assert_eq!(
            answer(StatusCode::CONFLICT, refusal, "m1"),
            Ok(Answer::Refusal(
                json!({"reason":"model-not-offered","code":"cloud_task_model_not_installed"})
            ))
        );
        for (status, body) in [
            // Another message's receipt, or none.
            (StatusCode::OK, &receipt[..]),
            (StatusCode::OK, b"{}"),
            (StatusCode::OK, b"ok"),
            // An older server, a proxy, an error page.
            (StatusCode::NOT_FOUND, br#"{"error":"not_found"}"#),
            (StatusCode::NOT_FOUND, b""),
            (
                StatusCode::CONFLICT,
                br#"{"error":"cloud_task_queue_full"}"#,
            ),
            (StatusCode::BAD_GATEWAY, b"<html>"),
            // A refusal is a 4xx.
            (StatusCode::INTERNAL_SERVER_ERROR, &refusal[..]),
            (StatusCode::OK, &refusal[..]),
        ] {
            let message = if body == &receipt[..] { "m2" } else { "m1" };
            assert!(
                answer(status, body, message).is_err(),
                "{status} {:?}",
                String::from_utf8_lossy(body)
            );
        }
    }

    #[test]
    fn a_read_asks_for_what_it_was_given() {
        assert_eq!(read_query(&json!({})).unwrap(), vec![]);
        assert_eq!(
            read_query(&json!({"since":12,"ids":["a","b"],"limit":200})).unwrap(),
            vec![
                ("since".to_owned(), "12".to_owned()),
                ("ids".to_owned(), "a,b".to_owned()),
                ("limit".to_owned(), "200".to_owned()),
            ]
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
        assert_eq!(Place::of(&named).unwrap(), place());
        let mut personal = named.clone();
        personal["expectedOrganizationId"] = Value::Null;
        assert_eq!(Place::of(&personal).unwrap().organization, None);
        for missing in ["expectedAccountId", "workspaceId", "sessionId"] {
            let mut params = named.clone();
            params[missing] = Value::Null;
            assert!(Place::of(&params).is_err(), "{missing}");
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
        use std::sync::{Arc, Mutex};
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
            let reply = if method == Method::GET {
                json!({"records":[],"revision":4,"more":false})
            } else {
                json!({"messageId":"m1","state":"accepted","attempt":1,"revision":3})
            };
            (axum::http::StatusCode::OK, reply.to_string())
        }
        let seen = Seen::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(route).with_state(seen.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let api = CloudApi::new(&origin).unwrap();
        let place = place();
        let base = "/v1/cloud/workspaces/ws-1/conversations/sess-1/messages";

        let submit = json!({"messageId":"m1","content":{"text":"hi"},"intent":"run"});
        let (status, body) = api
            .message_exchange("token", &place, &[], Some(submit.clone()), &[])
            .await
            .unwrap();
        assert!(matches!(
            answer(status, &body, "m1"),
            Ok(Answer::Receipt(_))
        ));

        let act = json!({"verb":"cancel"});
        let (status, body) = api
            .message_exchange("token", &place, &["m1", "act"], Some(act.clone()), &[])
            .await
            .unwrap();
        assert!(matches!(
            answer(status, &body, "m1"),
            Ok(Answer::Refusal(_))
        ));

        let query = read_query(&json!({"since":3,"ids":["m1","m2"]})).unwrap();
        api.message_exchange("token", &place, &[], None, &query)
            .await
            .unwrap();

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
        assert!(
            gone.message_exchange("token", &place, &[], Some(json!({})), &[])
                .await
                .is_err()
        );
    }
}
