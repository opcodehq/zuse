//! Review loop requests, all on the engine that hosts the chat.
use super::*;
use crate::review_loop::ReviewLoops;
use zuse_protocol::review_loop::{ReviewLoopRequest, ReviewLoopSettings, SetReviewLoopRequest};

pub(super) async fn dispatch(
    loops: &ReviewLoops,
    method: &str,
    params: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    let failed = |error: crate::EngineError| RpcError::Failed(error.to_string());
    match method {
        methods::OBSERVE_REVIEW_LOOP => {
            let p: ReviewLoopRequest = parse_params(params)?;
            RpcReply::value(&loops.observe(&p.chat_id).await.map_err(failed)?)
        }
        methods::SET_REVIEW_LOOP => {
            let p: SetReviewLoopRequest = parse_params(params)?;
            RpcReply::value(&loops.set(&p.chat_id, p.settings).await.map_err(failed)?)
        }
        methods::STOP_REVIEW_LOOP => {
            let p: ReviewLoopRequest = parse_params(params)?;
            RpcReply::value(&loops.stop(&p.chat_id).await.map_err(failed)?)
        }
        methods::WATCH_REVIEW_LOOPS => Ok(RpcReply::Stream(watch_stream(loops.subscribe()))),
        methods::GET_REVIEW_LOOP_DEFAULTS => RpcReply::value(&loops.defaults()),
        methods::SET_REVIEW_LOOP_DEFAULTS => {
            let settings: ReviewLoopSettings = parse_params(params)?;
            RpcReply::value(&loops.set_defaults(settings).map_err(failed)?)
        }
        _ => Err(RpcError::Failed(format!("unknown method {method}"))),
    }
}
