//! The socket supervisor supplies the computer identity; the guest supplies no
//! network identity or billing owner. Exporting the inference grant is useless
//! on HTTP or another computer's channel.
use super::*;
use zuse_protocol::cloud_gateway::{InferenceReply, InferenceRequest};

pub(crate) async fn serve<F, Fut>(
    control: Arc<crate::runtime::RuntimeControl>,
    channel: crate::gateway::Grant,
    request: InferenceRequest,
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
