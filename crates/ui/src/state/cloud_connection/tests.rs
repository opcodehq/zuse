use super::super::remote_connection::Source as _;
use super::*;
use futures::{StreamExt, stream};
use zuse_rpc::{RpcReply, RpcService};

struct Controller {
    account: watch::Sender<Value>,
    calls: std::sync::Mutex<Vec<Value>>,
}
#[async_trait]
impl RpcService for Controller {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        match method {
            methods::CLOUD_ACCOUNT_STATUS => {
                let rx = self.account.subscribe();
                let initial = rx.borrow().clone();
                Ok(RpcReply::Stream(Box::pin(
                    stream::once(async move { initial }).chain(stream::unfold(
                        rx,
                        |mut rx| async move {
                            rx.changed().await.ok()?;
                            let value = rx.borrow().clone();
                            Some((value, rx))
                        },
                    )),
                )))
            }
            methods::CLOUD_ENVIRONMENT => {
                assert_eq!(params["workspaceId"], "workspace-one");
                Ok(RpcReply::Stream(Box::pin(
                    stream::once(async { json!({"state":"ready","epoch":1}) })
                        .chain(stream::pending()),
                )))
            }
            methods::CLOUD_RPC => {
                assert_eq!(params["workspaceId"], "workspace-one");
                self.calls.lock().unwrap().push(params.clone());
                Ok(RpcReply::Stream(Box::pin(stream::iter([
                    json!({"id":params["requestId"],"item":null}),
                    json!({"id":params["requestId"],"done":true}),
                ]))))
            }
            methods::CLOUD_LOCAL_TERMINAL => {
                assert_eq!(params["expectedAccountId"], "owner");
                assert_eq!(params["workspaceId"], "workspace-one");
                assert_eq!(params["chatId"], "session-one");
                assert_eq!(params["method"], methods::LIST_TERMINALS);
                Ok(RpcReply::Stream(Box::pin(stream::iter([
                    json!({"id":params["requestId"],"ok":[],"done":true}),
                ]))))
            }
            methods::CLOUD_DELETE => {
                self.calls.lock().unwrap().push(params.clone());
                RpcReply::value(
                    &json!({"accountId":"owner","organizationId":null,"workspace":{"workspaceId":"workspace-one","state":"deleting"}}),
                )
            }
            methods::CLOUD_ARCHIVE => {
                self.calls.lock().unwrap().push(params.clone());
                let workspace = params["workspaceId"].clone();
                RpcReply::value(
                    &json!({"accountId":"owner","organizationId":null,"workspace":{"workspaceId":workspace,"state":"archiving"}}),
                )
            }
            methods::CLOUD_ACCOUNT_SIGN_OUT => RpcReply::value(&json!({"root":true})),
            _ => Err(RpcError::UnknownMethod(method.into())),
        }
    }
}
#[tokio::test]
async fn native_cloud_tools_share_workspace_authority_and_end_on_account_change() {
    let (account, _) = watch::channel(
        json!({"user":{"id":"owner","email":"owner@example.test","name":null},"login":null,"error":null}),
    );
    let root = Arc::new(Controller {
        account,
        calls: Default::default(),
    });
    let target = CloudTarget {
        controller: EngineHandle::from_test_client(zuse_rpc::memory_client(root.clone())),
        subject: "owner".into(),
        organization: None,
        workspace: "workspace-one".into(),
        initial_session: "session-one".into(),
    };
    let source = Source::open(target.clone()).await.unwrap();
    let (mut channel, origin) = source.clone().connect().await.unwrap();
    assert_eq!(origin, "cloud:workspace-one");
    channel
        .outgoing
        .send(json!({"id":42,"method":"ReadFile","params":{"path":"a.txt"}}).to_string())
        .await
        .unwrap();
    let first: Value = serde_json::from_str(&channel.incoming.recv().await.unwrap()).unwrap();
    assert_eq!(first, json!({"id":42,"item":null}));
    let done: Value = serde_json::from_str(&channel.incoming.recv().await.unwrap()).unwrap();
    assert_eq!(done, json!({"id":42,"done":true}));
    channel
        .outgoing
        .send(json!({"id":43,"method":methods::CLOUD_ACCOUNT_SIGN_OUT,"params":{}}).to_string())
        .await
        .unwrap();
    let reply: Value = serde_json::from_str(&channel.incoming.recv().await.unwrap()).unwrap();
    assert_eq!(reply["id"], 43);
    assert_eq!(reply["ok"]["root"], true);
    assert_eq!(root.calls.lock().unwrap().len(), 1);
    channel.outgoing.send(json!({"id":44,"method":methods::LIST_TERMINALS,"params":{"targetDeviceId":"cloud-local/session-one"}}).to_string()).await.unwrap();
    let reply: Value = serde_json::from_str(&channel.incoming.recv().await.unwrap()).unwrap();
    assert_eq!(reply, json!({"id":44,"ok":[],"done":true}));
    root.account
        .send_replace(json!({"user":null,"login":null,"error":null}));
    tokio::time::timeout(std::time::Duration::from_secs(2), source.closed.cancelled())
        .await
        .unwrap();
    assert!(Source::open(target).await.is_err());
}

#[tokio::test]
async fn cloud_delete_uses_bound_controller_lifecycle_and_rejects_other_sessions() {
    let (account, _) = watch::channel(json!({"user":{"id":"owner"}}));
    let root = Arc::new(Controller {
        account,
        calls: Default::default(),
    });
    let target = CloudTarget {
        controller: EngineHandle::from_test_client(zuse_rpc::memory_client(root.clone())),
        subject: "owner".into(),
        organization: None,
        workspace: "workspace-one".into(),
        initial_session: "session-one".into(),
    };
    assert!(
        target
            .delete_session("other-session", "delete-command")
            .await
            .is_err()
    );
    assert!(root.calls.lock().unwrap().is_empty());
    target
        .delete_session("session-one", "delete-command")
        .await
        .unwrap();
    let calls = root.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["workspaceId"], "workspace-one");
    assert_eq!(calls[0]["expectedAccountId"], "owner");
    assert!(calls[0]["expectedOrganizationId"].is_null());
    assert_eq!(calls[0]["commandId"], "delete-command");
}

#[tokio::test]
async fn cloud_archive_uses_bound_controller_lifecycle_and_verifies_the_reply() {
    let (account, _) = watch::channel(json!({"user":{"id":"owner"}}));
    let root = Arc::new(Controller {
        account,
        calls: Default::default(),
    });
    let mut target = CloudTarget {
        controller: EngineHandle::from_test_client(zuse_rpc::memory_client(root.clone())),
        subject: "owner".into(),
        organization: None,
        workspace: "workspace-one".into(),
        initial_session: "session-one".into(),
    };
    let value = target.archive("archive-command").await.unwrap();
    assert_eq!(value["workspace"]["state"], "archiving");
    {
        let calls = root.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["workspaceId"], "workspace-one");
        assert_eq!(calls[0]["expectedAccountId"], "owner");
        assert!(calls[0]["expectedOrganizationId"].is_null());
        assert_eq!(calls[0]["commandId"], "archive-command");
    }
    // A reply for another account cannot be taken as this task's archive.
    target.subject = "someone-else".into();
    assert!(target.archive("archive-command").await.is_err());
}

/// A tab left open on an archived thread retried its connection every few
/// seconds for hours ("remote reconnect attempt failed attempt=530 error=
/// Unarchive this thread before connecting."). The refusal now ends the
/// reconnect loop like a sleeping computer does; a passing network failure
/// still retries.
#[tokio::test]
async fn an_archived_thread_stops_its_reconnect_loop() {
    struct Archived;
    #[async_trait]
    impl RpcService for Archived {
        async fn handle(&self, method: &str, _params: Value) -> Result<RpcReply, RpcError> {
            let once = |value: Value| {
                Ok(RpcReply::Stream(Box::pin(
                    stream::once(async move { value }).chain(stream::pending()),
                )))
            };
            match method {
                methods::CLOUD_ACCOUNT_STATUS => once(json!({"user":{"id":"owner"}})),
                methods::CLOUD_ENVIRONMENT => once(
                    json!({"state":"blocked","epoch":1,"message":zuse_engine::cloud::environment::ARCHIVED_MESSAGE}),
                ),
                _ => Err(RpcError::UnknownMethod(method.into())),
            }
        }
    }
    let target = CloudTarget {
        controller: EngineHandle::from_test_client(zuse_rpc::memory_client(Arc::new(Archived))),
        subject: "owner".into(),
        organization: None,
        workspace: "workspace-one".into(),
        initial_session: "session-one".into(),
    };
    let source = Source::open(target).await.unwrap();
    let error = match source.clone().connect().await {
        Err(error) => error,
        Ok(_) => panic!("an archived thread cannot connect"),
    };
    assert!(source.blocked_error(&error), "{error} must stop the loop");
    for message in [
        zuse_engine::cloud::environment::PAUSED_MESSAGE,
        zuse_engine::cloud::environment::PAUSING_MESSAGE,
    ] {
        assert!(source.blocked_error(&RpcError::Failed(message.into())));
    }
    assert!(!source.blocked_error(&RpcError::Transport("Cloud connection interrupted".into())));
    assert!(!source.blocked_error(&RpcError::Failed("Cloud connection interrupted".into())));
}
