//! Settings → Diagnostics → Send to a collector.
use super::*;
use zuse_protocol::telemetry::{Change, Tested};

impl EngineRpc {
    fn telemetry(&self) -> Result<&zuse_telemetry::Exporter, RpcError> {
        self.telemetry
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Telemetry unavailable".into()))
    }

    pub(super) fn telemetry_settings(&self) -> Result<RpcReply, RpcError> {
        RpcReply::value(&self.telemetry()?.settings())
    }

    pub(super) fn set_telemetry(&self, change: Change) -> Result<RpcReply, RpcError> {
        RpcReply::value(
            &self
                .telemetry()?
                .change(change)
                .map_err(|error| RpcError::Failed(error.to_string()))?,
        )
    }

    pub(super) async fn test_telemetry(&self, change: Change) -> Result<RpcReply, RpcError> {
        RpcReply::value(&Tested {
            problem: self.telemetry()?.test(change).await.err(),
        })
    }
}
