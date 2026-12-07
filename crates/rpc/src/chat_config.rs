//! Host-scoped configuration reads and conditional writes for native clients.
use crate::{RpcClient, RpcError, methods};
use serde_json::{Value, json};
use zuse_protocol::ChatConfig;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ChatConfigTarget {
    pub chat_id: String,
    pub device_id: String,
}

impl ChatConfigTarget {
    pub fn params(&self) -> Value {
        json!({"chatId":self.chat_id,"targetDeviceId":self.device_id})
    }

    pub fn decode(&self, value: Value) -> Result<Option<ChatConfig>, RpcError> {
        if value["chatId"] != self.chat_id || value["deviceId"] != self.device_id {
            return Err(RpcError::Failed(
                "The chat or execution host changed. Refresh its configuration.".into(),
            ));
        }
        let config = value
            .get("config")
            .ok_or_else(|| RpcError::Failed("The host omitted the chat configuration.".into()))?;
        if config.is_null() {
            return Ok(None);
        }
        serde_json::from_value(config.clone())
            .map(Some)
            .map_err(|_| {
                RpcError::Failed("The host returned an unsupported chat configuration.".into())
            })
    }
}

impl RpcClient {
    pub async fn read_chat_config(
        &self,
        target: &ChatConfigTarget,
    ) -> Result<Option<ChatConfig>, RpcError> {
        let mut watch = self
            .subscribe_checked(methods::WATCH_CHAT_CONFIG, target.params())
            .await?;
        let value = watch.recv().await.ok_or(RpcError::Closed)?;
        target.decode(value)
    }

    /// No retry: an interrupted receipt does not prove that a write failed.
    pub async fn compare_set_chat_config(
        &self,
        target: &ChatConfigTarget,
        expected: &Option<ChatConfig>,
        config: &ChatConfig,
    ) -> Result<(), RpcError> {
        let receipt = self.call(methods::MUTATE, json!({
            "op":"setChatConfig", "chatId":target.chat_id, "targetDeviceId":target.device_id,
            "expectedConfig":{"deviceId":target.device_id,"config":expected}, "config":config
        })).await?;
        if receipt["ok"] != true {
            return Err(RpcError::Failed(
                "The configuration write was not acknowledged.".into(),
            ));
        }
        Ok(())
    }
}
