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
        ) -> Json<serde_json::Value> {
            seen.lock()
                .unwrap()
                .push(headers["authorization"].to_str().unwrap().into());
            Json(serde_json::json!([]))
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

#[cfg(test)]
mod computer_task_tests {
    use super::*;
    use axum::{Json, Router, extract::State, http::HeaderMap, routing::post};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};
    use zuse_engine::plugins::RuntimePlugins;

    #[tokio::test]
    async fn computer_tools_bind_chat_and_use_renewed_runtime_credential() {
        let seen = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        async fn receive(
            State(seen): State<Arc<Mutex<Vec<(String, Value)>>>>,
            headers: HeaderMap,
            Json(body): Json<Value>,
        ) -> Json<Value> {
            seen.lock()
                .unwrap()
                .push((headers["authorization"].to_str().unwrap().into(), body));
            Json(json!([]))
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route(
                "/v1/cloud/workspaces/workspace/runtime/computer-tasks",
                post(receive),
            )
            .with_state(seen.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let bootstrap:CloudRuntimeBootstrap=serde_json::from_value(json!({"workspaceId":"workspace","zuseAccountId":"owner","chatId":"thread","initialSessionId":"chat","runtimeCredential":"first","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":crate::now_ms()+60000,"gatewayUrl":"wss://api.example","gatewayProtocol":"fixture","rpcProtocol":"zuse-rpc-v1","sealedTranscriptKey":"fixture"})).unwrap();
        let (updates, rx) = watch::channel(bootstrap.clone());
        let client = RuntimePluginClient::new(Authority::new(&origin).unwrap(), rx);
        client
            .computer_tasks("chat", &zuse_protocol::computer_tasks::Request::List)
            .await
            .unwrap();
        let mut renewed = bootstrap.clone();
        renewed.runtime_credential = "second".into();
        updates.send_replace(renewed.clone());
        client
            .computer_tasks("chat", &zuse_protocol::computer_tasks::Request::Results)
            .await
            .unwrap();
        assert_eq!(
            seen.lock().unwrap()[0],
            (
                "Bearer first".into(),
                json!({"chatId":"chat","request":{"action":"list"}})
            )
        );
        assert_eq!(seen.lock().unwrap()[1].0, "Bearer second");
        renewed.zuse_account_id = "another-owner".into();
        updates.send_replace(renewed);
        assert!(
            client
                .computer_tasks("chat", &zuse_protocol::computer_tasks::Request::List)
                .await
                .is_err()
        );
        assert_eq!(seen.lock().unwrap().len(), 2);
        server.abort();
    }
}

#[cfg(test)]
mod orchestration_tests {
    use super::*;
    use axum::{Json, Router, extract::State, http::HeaderMap, routing::post};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};
    use zuse_engine::plugins::RuntimePlugins;

    #[tokio::test]
    async fn orchestration_rotates_credentials_and_fences_runtime_identity() {
        let seen = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        async fn receive(
            State(seen): State<Arc<Mutex<Vec<(String, Value)>>>>,
            headers: HeaderMap,
            Json(body): Json<Value>,
        ) -> Json<Value> {
            seen.lock()
                .unwrap()
                .push((headers["authorization"].to_str().unwrap().into(), body));
            Json(json!({"workspaceId":"target"}))
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route(
                "/v1/cloud/workspaces/workspace/runtime/orchestration",
                post(receive),
            )
            .with_state(seen.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let bootstrap: CloudRuntimeBootstrap = serde_json::from_value(json!({
            "workspaceId":"workspace", "zuseAccountId":"owner", "chatId":"thread",
            "initialSessionId":"session", "runtimeCredential":"first", "runtimeGeneration":1,
            "gatewayEpoch":1, "runtimeCredentialExpiresAt":crate::now_ms()+60000,
            "gatewayUrl":"wss://api.example", "gatewayProtocol":"fixture",
            "rpcProtocol":"zuse-rpc-v1", "sealedTranscriptKey":"fixture"
        }))
        .unwrap();
        let request = zuse_protocol::cloud_orchestration::Request {
            workspace_id: "target".into(),
            action: zuse_protocol::cloud_orchestration::Action::Context,
        };
        let (updates, receiver) = watch::channel(bootstrap.clone());
        let client = RuntimePluginClient::new(Authority::new(&origin).unwrap(), receiver);
        client.orchestration("session", &request).await.unwrap();
        let mut renewed = bootstrap.clone();
        renewed.runtime_credential = "second".into();
        updates.send_replace(renewed);
        client.orchestration("session", &request).await.unwrap();
        assert_eq!(
            seen.lock().unwrap()[0],
            (
                "Bearer first".into(),
                json!({"chatId":"session","request":{"workspaceId":"target","action":{"type":"context"}}})
            )
        );
        assert_eq!(seen.lock().unwrap()[1].0, "Bearer second");
        for key in [
            "workspaceId",
            "zuseAccountId",
            "chatId",
            "runtimeGeneration",
            "runtimeCredentialExpiresAt",
        ] {
            let mut changed = serde_json::to_value(&bootstrap).unwrap();
            changed[key] = match key {
                "runtimeGeneration" => json!(2),
                "runtimeCredentialExpiresAt" => json!(0),
                _ => json!("another"),
            };
            updates.send_replace(serde_json::from_value(changed).unwrap());
            assert!(
                client.orchestration("session", &request).await.is_err(),
                "{key}"
            );
        }
        updates.send_replace(bootstrap);
        drop(updates);
        assert!(client.orchestration("session", &request).await.is_err());
        assert_eq!(seen.lock().unwrap().len(), 2);
        server.abort();
    }
}
