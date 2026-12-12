//! Plugin execution uses the current renewable runtime credential, never a WorkOS session.
use crate::Authority;
use tokio::sync::watch;
use zuse_protocol::{cloud::CloudRuntimeBootstrap, plugins::PluginToolRequest};

pub struct RuntimePluginClient {
    authority: Authority,
    credentials: watch::Receiver<CloudRuntimeBootstrap>,
    workspace: String,
    owner: String,
    generation: i64,
    thread: String,
}
impl RuntimePluginClient {
    pub fn new(authority: Authority, credentials: watch::Receiver<CloudRuntimeBootstrap>) -> Self {
        let current = credentials.borrow().clone();
        Self {
            authority,
            credentials,
            workspace: current.workspace_id,
            owner: current.zuse_account_id,
            generation: current.runtime_generation,
            thread: current.chat_id,
        }
    }
}
#[async_trait::async_trait]
impl zuse_engine::plugins::RuntimePlugins for RuntimePluginClient {
    async fn orchestration(
        &self,
        chat: &str,
        request: &zuse_protocol::cloud_orchestration::Request,
    ) -> anyhow::Result<serde_json::Value> {
        anyhow::ensure!(
            self.credentials.has_changed().is_ok(),
            "Runtime supervisor closed"
        );
        let bootstrap = self.credentials.borrow().clone();
        anyhow::ensure!(
            bootstrap.workspace_id == self.workspace
                && bootstrap.zuse_account_id == self.owner
                && bootstrap.runtime_generation == self.generation
                && bootstrap.chat_id == self.thread
                && bootstrap.runtime_credential_expires_at > crate::now_ms(),
            "Runtime identity changed or expired"
        );
        // The server checks that this conversation is registered to this
        // runtime's thread. A guest never receives an account credential.
        self.authority
            .post(
                &bootstrap.workspace_id,
                &["runtime", "orchestration"],
                &bootstrap.runtime_credential,
                &serde_json::json!({"chatId":chat,"request":request}),
            )
            .await
    }
    async fn computer_tasks(
        &self,
        chat: &str,
        request: &zuse_protocol::computer_tasks::Request,
    ) -> anyhow::Result<serde_json::Value> {
        anyhow::ensure!(
            self.credentials.has_changed().is_ok(),
            "Runtime supervisor closed"
        );
        let bootstrap = self.credentials.borrow().clone();
        anyhow::ensure!(
            bootstrap.workspace_id == self.workspace
                && bootstrap.zuse_account_id == self.owner
                && bootstrap.runtime_generation == self.generation
                && bootstrap.runtime_credential_expires_at > crate::now_ms(),
            "Runtime identity changed or expired"
        );
        self.authority
            .post(
                &bootstrap.workspace_id,
                &["runtime", "computer-tasks"],
                &bootstrap.runtime_credential,
                &serde_json::json!({"chatId":chat,"request":request}),
            )
            .await
    }
    async fn machine_setup(
        &self,
        chat: &str,
        request: &zuse_protocol::machine_setup::Request,
    ) -> anyhow::Result<serde_json::Value> {
        anyhow::ensure!(
            self.credentials.has_changed().is_ok(),
            "Runtime supervisor closed"
        );
        let bootstrap = self.credentials.borrow().clone();
        anyhow::ensure!(
            bootstrap.workspace_id == self.workspace
                && bootstrap.zuse_account_id == self.owner
                && bootstrap.runtime_generation == self.generation
                && bootstrap.runtime_credential_expires_at > crate::now_ms(),
            "Runtime identity changed or expired"
        );
        self.authority
            .post(
                &bootstrap.workspace_id,
                &["runtime", "machine-setup"],
                &bootstrap.runtime_credential,
                &serde_json::json!({"chatId":chat,"request":request}),
            )
            .await
    }
    async fn tools(&self, request: &PluginToolRequest) -> anyhow::Result<serde_json::Value> {
        anyhow::ensure!(
            self.credentials.has_changed().is_ok(),
            "runtime_plugin_supervisor_closed"
        );
        let bootstrap = self.credentials.borrow().clone();
        anyhow::ensure!(
            bootstrap.workspace_id == self.workspace
                && bootstrap.zuse_account_id == self.owner
                && bootstrap.runtime_generation == self.generation,
            "runtime_plugin_identity_changed"
        );
        self.authority.plugin_tools(&bootstrap, request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::State, http::HeaderMap, routing::post};
    use zuse_engine::plugins::RuntimePlugins;
    #[tokio::test]
    async fn plugin_credentials_rotate_and_cannot_change_enrollment() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        async fn receive(
            State(seen): State<std::sync::Arc<std::sync::Mutex<Vec<String>>>>,
            headers: HeaderMap,
        ) -> (axum::http::StatusCode, Json<serde_json::Value>) {
            if headers["authorization"] == "Bearer database-error" {
                return (
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    Json(serde_json::json!({"error":"cloud_database_unavailable"})),
                );
            }
            seen.lock()
                .unwrap()
                .push(headers["authorization"].to_str().unwrap().into());
            (axum::http::StatusCode::OK, Json(serde_json::json!([])))
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = Router::new()
            .route("/v1/plugins/runtime/workspace/tools", post(receive))
            .with_state(seen.clone());
        let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let bootstrap:CloudRuntimeBootstrap=serde_json::from_value(serde_json::json!({"workspaceId":"workspace","zuseAccountId":"owner","chatId":"chat","initialSessionId":"session","runtimeCredential":"first","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":crate::now_ms()+60_000,"gatewayUrl":"wss://api.test.example","gatewayProtocol":"fixture","rpcProtocol":"zuse-rpc-v1","sealedTranscriptKey":"fixture"})).unwrap();
        let (updates, receiver) = watch::channel(bootstrap.clone());
        let client = RuntimePluginClient::new(Authority::new(&origin).unwrap(), receiver);
        client.tools(&PluginToolRequest::List).await.unwrap();
        let mut renewed = bootstrap.clone();
        renewed.runtime_credential = "second".into();
        updates.send_replace(renewed.clone());
        client.tools(&PluginToolRequest::List).await.unwrap();
        assert_eq!(*seen.lock().unwrap(), ["Bearer first", "Bearer second"]);
        let mut failed = bootstrap.clone();
        failed.runtime_credential = "database-error".into();
        updates.send_replace(failed);
        let error = client.tools(&PluginToolRequest::List).await.unwrap_err();
        assert!(error.to_string().contains("server-side database problem"));
        let failure = error.downcast_ref::<crate::authority::Failure>().unwrap();
        assert_eq!(failure.code, "cloud_database_unavailable");
        assert!(failure.retryable);

        renewed.runtime_credential_expires_at = crate::now_ms() - 1;
        updates.send_replace(renewed);
        assert!(client.tools(&PluginToolRequest::List).await.is_err());
        let mut changed = bootstrap.clone();
        changed.zuse_account_id = "different-owner".into();
        updates.send_replace(changed);
        assert!(client.tools(&PluginToolRequest::List).await.is_err());
        let mut changed = bootstrap.clone();
        changed.runtime_generation = 2;
        updates.send_replace(changed);
        assert!(client.tools(&PluginToolRequest::List).await.is_err());
        updates.send_replace(bootstrap);
        drop(updates);
        assert!(client.tools(&PluginToolRequest::List).await.is_err());
        assert_eq!(seen.lock().unwrap().len(), 2);
        task.abort();
    }
}
