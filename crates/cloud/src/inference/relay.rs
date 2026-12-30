//! The socket supervisor supplies the computer identity; the guest supplies no
//! network identity or billing owner. Exporting the inference grant is useless
//! on HTTP or another computer's channel.
use super::*;
use std::{collections::HashMap, sync::Mutex};
use tokio_util::sync::CancellationToken;
use zuse_protocol::cloud_gateway::{InferenceReply, InferenceRequest};

/// The computer's side of one reply.
#[derive(Clone, Default)]
struct Reader {
    gone: CancellationToken,
    /// It ended the reply itself, so it has what was written until then.
    stopped: Stopped,
}

/// The requests one runtime connection is being answered on. The computer
/// ends one by its id when nobody there reads the reply any more, and the
/// connection's end ends them all.
#[derive(Default)]
pub(crate) struct OpenRequests(Arc<Mutex<HashMap<String, Reader>>>);
impl OpenRequests {
    pub(crate) fn open(&self, id: &str) -> OpenRequest {
        let reader = Reader::default();
        lock(&self.0).insert(id.into(), reader.clone());
        OpenRequest {
            requests: self.0.clone(),
            id: id.into(),
            reader,
        }
    }
    pub(crate) fn cancel(&self, id: &str) {
        if let Some(reader) = lock(&self.0).get(id) {
            reader.stopped.set();
            reader.gone.cancel();
        }
    }
}
impl Drop for OpenRequests {
    fn drop(&mut self) {
        for reader in lock(&self.0).values() {
            reader.gone.cancel();
        }
    }
}
/// One request being answered; off the list when it is dropped.
pub(crate) struct OpenRequest {
    requests: Arc<Mutex<HashMap<String, Reader>>>,
    id: String,
    reader: Reader,
}
impl Drop for OpenRequest {
    fn drop(&mut self) {
        lock(&self.requests).remove(&self.id);
    }
}
fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

pub(crate) async fn serve<F, Fut>(
    control: Arc<crate::runtime::RuntimeControl>,
    channel: crate::gateway::Grant,
    request: InferenceRequest,
    open: OpenRequest,
    send: F,
) where
    F: Fn(InferenceReply) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let id = request.id.clone();
    let result = async {
        // The credential the connection was opened with lasts minutes and is
        // renewed while it stays open, so its expiry (`channel.expires_at`)
        // says nothing here. Each request brings a grant that is checked
        // against the computer as it is now (`InferenceGrant::validate_tx`);
        // the grant must be for the computer that holds this connection.
        if !channel.runtime {
            return Err(ApiError::unauthorized("inference_gateway_rejected"));
        }
        control.require_grant_of_channel(&request.token, &channel)?;
        control.revalidate_gateway_peer(&channel).await?;
        let store = control
            .inference_store
            .get()
            .ok_or_else(|| ApiError::unavailable("managed_inference_disabled"))?
            .clone();
        let mut headers = HeaderMap::new();
        // Only attribution/execution identity may be supplied by the caller.
        for name in ["x-zuse-request-id", "x-zuse-chat-id"] {
            if let Some(value) = request.headers.get(name) {
                headers.insert(
                    name,
                    value
                        .parse()
                        .map_err(|_| ApiError::bad_request("invalid_inference_header"))?,
                );
            }
        }
        headers.insert(
            "authorization",
            format!("Bearer {}", request.token)
                .parse()
                .map_err(|_| ApiError::bad_request("invalid_inference_header"))?,
        );
        match request.operation.as_str() {
            "models" => Ok(
                models_relay(store, Some(&control), headers, Some(&channel.workspace))
                    .await?
                    .into_response(),
            ),
            "responses" => {
                responses_relay(
                    store,
                    Some(&control),
                    headers,
                    request.body,
                    Some(&channel.workspace),
                )
                .await
            }
            _ => Err(ApiError::bad_request("invalid_inference_operation")),
        }
    }
    .await;
    let response = match result {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(workspace = %channel.workspace, code = error.code, "Credit request refused");
            error.into_response()
        }
    };
    deliver(id, response, open, send).await;
}

/// Hands `response` to the computer until it is through or its reader is
/// gone. Letting go of the response is what cuts the model's request: it then
/// has no consumer (`Inference::run`). A reader that stopped it is charged
/// for what was written; one whose connection broke is not.
pub(super) async fn deliver<F, Fut>(id: String, response: Response, open: OpenRequest, send: F)
where
    F: Fn(InferenceReply) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let stopped = response.extensions().get::<Stopped>().cloned();
    let reply = forward(id, response, send);
    tokio::pin!(reply);
    tokio::select! { biased;
        () = open.reader.gone.cancelled() => {
            if open.reader.stopped.get()
                && let Some(stopped) = stopped
            {
                stopped.set();
            }
        }
        () = &mut reply => {}
    }
}

async fn forward<F, Fut>(id: String, response: Response, send: F)
where
    F: Fn(InferenceReply) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    if !send(InferenceReply {
        id: id.clone(),
        status: Some(response.status().as_u16()),
        data: vec![],
        done: false,
    })
    .await
    {
        return;
    }
    let mut body = response.into_body().into_data_stream();
    while let Some(chunk) = body.next().await {
        let Ok(chunk) = chunk else {
            return;
        };
        for chunk in chunk.chunks(16 * 1024) {
            if !send(InferenceReply {
                id: id.clone(),
                status: None,
                data: chunk.to_vec(),
                done: false,
            })
            .await
            {
                return;
            }
        }
    }
    let _ = send(InferenceReply {
        id,
        status: None,
        data: vec![],
        done: true,
    })
    .await;
}
