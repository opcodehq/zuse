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
    // Only the controller's own stop ends it, not a message that looks like one.
    assert!(!source.blocked_error(&RpcError::Failed(
        zuse_engine::cloud::environment::PAUSED_MESSAGE.into()
    )));
    assert!(!source.blocked_error(&RpcError::Transport("Cloud connection interrupted".into())));
    assert!(!source.blocked_error(&RpcError::Failed("Cloud connection interrupted".into())));
}

/// The controller owns every retry: while it reconnects, a connect waits
/// for its next ready connection instead of failing, and a typed stop ends
/// the loop with the controller's reason.
#[tokio::test]
async fn a_connect_follows_the_controllers_retries() {
    struct Retrying(tokio::sync::Mutex<Option<tokio::sync::mpsc::Receiver<Value>>>);
    #[async_trait]
    impl RpcService for Retrying {
        async fn handle(&self, method: &str, _params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::CLOUD_ACCOUNT_STATUS => Ok(RpcReply::Stream(Box::pin(
                    stream::once(async { json!({"user":{"id":"owner"}}) }).chain(stream::pending()),
                ))),
                methods::CLOUD_ENVIRONMENT => {
                    let receiver = self.0.lock().await.take().unwrap();
                    Ok(RpcReply::Stream(Box::pin(
                        stream::unfold(receiver, |mut receiver| async move {
                            receiver.recv().await.map(|value| (value, receiver))
                        })
                        .chain(stream::pending()),
                    )))
                }
                _ => Err(RpcError::UnknownMethod(method.into())),
            }
        }
    }
    let (send, receiver) = tokio::sync::mpsc::channel(8);
    send.send(json!({"state":"reconnecting","epoch":1,"message":"Cloud connection interrupted."}))
        .await
        .unwrap();
    let target = CloudTarget {
        controller: EngineHandle::from_test_client(zuse_rpc::memory_client(Arc::new(Retrying(
            tokio::sync::Mutex::new(Some(receiver)),
        )))),
        subject: "owner".into(),
        organization: None,
        workspace: "workspace-one".into(),
        initial_session: "session-one".into(),
    };
    let source = Source::open(target).await.unwrap();
    let connect = tokio::spawn(source.clone().connect());
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(
        !connect.is_finished(),
        "a retrying controller is waited for"
    );
    send.send(json!({"state":"ready","epoch":2})).await.unwrap();
    let connected = tokio::time::timeout(std::time::Duration::from_secs(5), connect)
        .await
        .expect("its ready connection is taken")
        .unwrap();
    assert!(connected.is_ok());
    send.send(json!({"state":"blocked","epoch":2,"reason":"signedOut",
        "message":"Sign in to connect to cloud workspaces."}))
        .await
        .unwrap();
    let mut status = source.status.clone();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while status.borrow_and_update()["state"] != "blocked" {
            status.changed().await.unwrap();
        }
    })
    .await
    .expect("the stop reaches this side");
    let error = tokio::time::timeout(std::time::Duration::from_secs(5), source.clone().connect())
        .await
        .expect("a typed stop ends the wait")
        .err()
        .expect("a typed stop cannot connect");
    assert!(source.blocked_error(&error), "{error}");
}

/// The controller holds one connection per computer and every link to it
/// shares that connection. It replaces it on a retry only when it is broken:
/// never when it answers, never for a failure on an older connection.
struct SharedConnection {
    status: watch::Sender<Value>,
    retries: std::sync::Mutex<Vec<Value>>,
    replacements: std::sync::atomic::AtomicUsize,
}
impl SharedConnection {
    fn epoch(&self) -> u64 {
        self.status.borrow()["epoch"].as_u64().unwrap()
    }
    /// The API restarted: the connection drops and the controller opens the
    /// next one on its own.
    fn restart(&self) {
        let next = self.epoch() + 1;
        self.status
            .send_replace(json!({"state":"reconnecting","epoch":next - 1,
            "message":"Cloud connection interrupted. Accepted work continues in the runtime."}));
        self.status
            .send_replace(json!({"state":"ready","epoch":next}));
    }
}
#[async_trait]
impl RpcService for SharedConnection {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        match method {
            methods::CLOUD_ACCOUNT_STATUS => Ok(RpcReply::Stream(Box::pin(
                stream::once(async { json!({"user":{"id":"owner"}}) }).chain(stream::pending()),
            ))),
            methods::CLOUD_ENVIRONMENT => {
                let rx = self.status.subscribe();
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
            methods::CLOUD_RPC => {
                assert_eq!(params["method"], methods::ENGINE_INFO);
                let id = params["requestId"].clone();
                // The computer's own reply frame, forwarded as it is.
                Ok(RpcReply::Stream(Box::pin(stream::iter([
                    json!({"id":id,"ok":{"deviceId":"computer","workspaceScope":"synced"}}),
                ]))))
            }
            methods::CLOUD_ENVIRONMENT_RETRY => {
                self.retries.lock().unwrap().push(params.clone());
                let current = self.status.borrow().clone();
                // The shared connection answers: a ready one is never replaced.
                if current["state"] != "ready" {
                    self.replacements
                        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                }
                RpcReply::value(&json!({"retrying": current["state"] != "ready"}))
            }
            _ => Err(RpcError::UnknownMethod(method.into())),
        }
    }
}

/// After a staging API restart with a cloud chat open, the chat's two links
/// each asked the controller to replace the connection the other had just
/// opened: "restored", then "lost", about every 180 ms for minutes, with the
/// strip on "Reconnecting…" the whole time. Both links now come back on the
/// controller's next connection and stay there, and their retries (the
/// chat's nudge when its link is down while the controller is ready) never
/// replace it.
#[tokio::test]
async fn two_links_share_one_connection_across_a_restart() {
    let (status, _) = watch::channel(json!({"state":"ready","epoch":1}));
    let controller = Arc::new(SharedConnection {
        status,
        retries: Default::default(),
        replacements: Default::default(),
    });
    let target = CloudTarget {
        controller: EngineHandle::from_test_client(zuse_rpc::memory_client(controller.clone())),
        subject: "owner".into(),
        organization: None,
        workspace: "workspace-one".into(),
        initial_session: "session-one".into(),
    };
    let first = bootstrap(target.clone()).await.unwrap();
    let second = bootstrap(target).await.unwrap();
    let mut links = [
        first.inner.remote_status().unwrap(),
        second.inner.remote_status().unwrap(),
    ];
    let ready = |links: &mut [watch::Receiver<super::super::remote_connection::Status>; 2]| {
        links
            .iter_mut()
            .all(|link| *link.borrow_and_update() == super::super::remote_connection::Status::Ready)
    };
    assert!(ready(&mut links));

    controller.restart();
    // The chat nudges each link whose computer reads ready while it is down.
    for _ in 0..3 {
        assert!(first.retry_connection());
        assert!(second.retry_connection());
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !ready(&mut links) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both links come back on the controller's next connection");

    // And stay there: nothing replaces the shared connection, and no link
    // drops again.
    let epoch = controller.epoch();
    let mut flips = 0;
    let watch_for = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    while tokio::time::Instant::now() < watch_for {
        for link in links.iter_mut() {
            if link.has_changed().unwrap_or(false) {
                flips += 1;
                link.borrow_and_update();
            }
        }
        assert!(first.retry_connection() && second.retry_connection());
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(flips, 0, "no link drops once both are back");
    assert_eq!(controller.epoch(), epoch, "the shared connection is kept");
    assert_eq!(
        controller
            .replacements
            .load(std::sync::atomic::Ordering::Acquire),
        0
    );
    // A nudge never claims the shared connection failed.
    assert!(
        controller
            .retries
            .lock()
            .unwrap()
            .iter()
            .all(|retry| retry.get("failedEpoch").is_none()),
    );
}

/// A retry clicked in the UI runs on a thread with no Tokio runtime; it must
/// still reach the controller instead of aborting the app (0.28.0 crash).
#[test]
fn a_retry_from_a_thread_without_a_runtime_reaches_the_controller() {
    struct Counting(tokio::sync::mpsc::UnboundedSender<Value>);
    #[async_trait]
    impl RpcService for Counting {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::CLOUD_ACCOUNT_STATUS => Ok(RpcReply::Stream(Box::pin(
                    stream::once(async { json!({"user":{"id":"owner"}}) }).chain(stream::pending()),
                ))),
                methods::CLOUD_ENVIRONMENT => Ok(RpcReply::Stream(Box::pin(
                    stream::once(async { json!({"state":"ready","epoch":1}) })
                        .chain(stream::pending()),
                ))),
                methods::CLOUD_ENVIRONMENT_RETRY => {
                    let _ = self.0.send(params);
                    RpcReply::value(&json!({}))
                }
                _ => Err(RpcError::UnknownMethod(method.into())),
            }
        }
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (send, mut retries) = tokio::sync::mpsc::unbounded_channel();
    // Built and opened on the runtime, like the app's connection.
    let source = runtime
        .block_on(async move {
            Source::open(CloudTarget {
                controller: EngineHandle::from_test_client(zuse_rpc::memory_client(Arc::new(
                    Counting(send),
                ))),
                subject: "owner".into(),
                organization: None,
                workspace: "workspace-one".into(),
                initial_session: "session-one".into(),
            })
            .await
        })
        .unwrap();
    // A plain thread, as the UI's: no runtime entered.
    let caller = source.clone();
    std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        caller.retry(true);
    })
    .join()
    .expect("a retry from a thread without a runtime does not panic");
    let retry = runtime
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), retries.recv()).await
        })
        .expect("the retry reaches the controller")
        .unwrap();
    assert_eq!(retry["workspaceId"], "workspace-one");
}

/// 0.28.0, a new cloud Intern: its computer's runtime came up while the
/// desktop checked the computer's identity on the controller's first ready
/// connection. The gateway ended that connection (`availability_changed`),
/// the controller opened the next one on its own, and the desktop's first
/// connection failed with "connection closed" and was never tried again:
/// an empty chat while the Intern ran. A first connection now follows the
/// controller to its next connection, as a reconnect does.
#[tokio::test]
async fn a_first_connection_follows_the_controller_when_its_computer_becomes_available() {
    struct Starting {
        status: watch::Sender<Value>,
        identity_checks: std::sync::atomic::AtomicUsize,
        retries: std::sync::Mutex<Vec<Value>>,
    }
    #[async_trait]
    impl RpcService for Starting {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::CLOUD_ACCOUNT_STATUS => Ok(RpcReply::Stream(Box::pin(
                    stream::once(async { json!({"user":{"id":"owner"}}) }).chain(stream::pending()),
                ))),
                methods::CLOUD_ENVIRONMENT => {
                    let rx = self.status.subscribe();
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
                methods::CLOUD_RPC => {
                    assert_eq!(params["method"], methods::ENGINE_INFO);
                    let check = self
                        .identity_checks
                        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    if check == 0 {
                        // The runtime comes up: the gateway ends the first
                        // connection before it answers, and the controller
                        // opens the next one.
                        self.status.send_replace(json!({"state":"reconnecting","epoch":1,
                            "message":"Cloud connection interrupted. Accepted work continues in the runtime."}));
                        self.status.send_replace(json!({"state":"ready","epoch":2}));
                        return Ok(RpcReply::Stream(Box::pin(stream::pending())));
                    }
                    let id = params["requestId"].clone();
                    Ok(RpcReply::Stream(Box::pin(stream::iter([
                        json!({"id":id,"ok":{"deviceId":"computer","workspaceScope":"synced"}}),
                    ]))))
                }
                methods::CLOUD_ENVIRONMENT_RETRY => {
                    self.retries.lock().unwrap().push(params);
                    RpcReply::value(&json!({"retrying": false}))
                }
                _ => Err(RpcError::UnknownMethod(method.into())),
            }
        }
    }
    let (status, _) = watch::channel(json!({"state":"ready","epoch":1}));
    let controller = Arc::new(Starting {
        status,
        identity_checks: Default::default(),
        retries: Default::default(),
    });
    let target = CloudTarget {
        controller: EngineHandle::from_test_client(zuse_rpc::memory_client(controller.clone())),
        subject: "owner".into(),
        organization: None,
        workspace: "workspace-one".into(),
        initial_session: "intern-seo-0".into(),
    };
    let engine = tokio::time::timeout(std::time::Duration::from_secs(5), bootstrap(target))
        .await
        .expect("the first connection does not hang")
        .expect("the controller's next connection is used");
    assert_eq!(engine.engine_info().device_id, "computer");
    assert_eq!(
        *engine.inner.remote_status().unwrap().borrow(),
        super::super::remote_connection::Status::Ready
    );
    assert_eq!(
        controller
            .identity_checks
            .load(std::sync::atomic::Ordering::Acquire),
        2
    );
    // It told the controller which connection it lost; the controller
    // replaces only that one, never the newer one.
    let retries = controller.retries.lock().unwrap();
    assert!(retries.iter().all(|retry| retry["failedEpoch"] == 1));
}

/// 0.28.6 on prod, a new cloud Intern: the computer's runtime enrolled
/// ("serving workspace gateway") while the desktop checked its identity,
/// and the check came back as an error frame rather than a closed
/// connection. The first connection gave up and the Intern showed
/// "Couldn't connect: Computer identity unavailable" with Retry. It now
/// follows the controller to its next connection here too.
#[tokio::test]
async fn a_first_connection_follows_the_controller_when_the_identity_check_fails_during_enrollment()
{
    struct Starting {
        status: watch::Sender<Value>,
        identity_checks: std::sync::atomic::AtomicUsize,
        retries: std::sync::Mutex<Vec<Value>>,
    }
    #[async_trait]
    impl RpcService for Starting {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::CLOUD_ACCOUNT_STATUS => Ok(RpcReply::Stream(Box::pin(
                    stream::once(async { json!({"user":{"id":"owner"}}) }).chain(stream::pending()),
                ))),
                methods::CLOUD_ENVIRONMENT => {
                    let rx = self.status.subscribe();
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
                methods::CLOUD_RPC => {
                    assert_eq!(params["method"], methods::ENGINE_INFO);
                    let check = self
                        .identity_checks
                        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    if check == 0 {
                        // The runtime comes up: the gateway ends the first
                        // connection before it answers, and the controller
                        // opens the next one.
                        self.status.send_replace(json!({"state":"reconnecting","epoch":1,
                            "message":"Cloud connection interrupted. Accepted work continues in the runtime."}));
                        self.status.send_replace(json!({"state":"ready","epoch":2}));
                        let id = params["requestId"].clone();
                        return Ok(RpcReply::Stream(Box::pin(stream::iter([
                            json!({"id":id,"err":"cloud runtime connection was replaced"}),
                        ]))));
                    }
                    let id = params["requestId"].clone();
                    Ok(RpcReply::Stream(Box::pin(stream::iter([
                        json!({"id":id,"ok":{"deviceId":"computer","workspaceScope":"synced"}}),
                    ]))))
                }
                methods::CLOUD_ENVIRONMENT_RETRY => {
                    self.retries.lock().unwrap().push(params);
                    RpcReply::value(&json!({"retrying": false}))
                }
                _ => Err(RpcError::UnknownMethod(method.into())),
            }
        }
    }
    let (status, _) = watch::channel(json!({"state":"ready","epoch":1}));
    let controller = Arc::new(Starting {
        status,
        identity_checks: Default::default(),
        retries: Default::default(),
    });
    let target = CloudTarget {
        controller: EngineHandle::from_test_client(zuse_rpc::memory_client(controller.clone())),
        subject: "owner".into(),
        organization: None,
        workspace: "workspace-one".into(),
        initial_session: "intern-seo-0".into(),
    };
    let engine = tokio::time::timeout(std::time::Duration::from_secs(5), bootstrap(target))
        .await
        .expect("the first connection does not hang")
        .expect("the controller's next connection is used");
    assert_eq!(engine.engine_info().device_id, "computer");
    assert_eq!(
        *engine.inner.remote_status().unwrap().borrow(),
        super::super::remote_connection::Status::Ready
    );
    assert_eq!(
        controller
            .identity_checks
            .load(std::sync::atomic::Ordering::Acquire),
        2
    );
    // It told the controller which connection it lost; the controller
    // replaces only that one, never the newer one.
    let retries = controller.retries.lock().unwrap();
    assert!(retries.iter().all(|retry| retry["failedEpoch"] == 1));
}

/// A typed stop during the first connection still ends it at once.
#[tokio::test]
async fn a_first_connection_ends_on_the_controllers_stop() {
    struct Stopped;
    #[async_trait]
    impl RpcService for Stopped {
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
        controller: EngineHandle::from_test_client(zuse_rpc::memory_client(Arc::new(Stopped))),
        subject: "owner".into(),
        organization: None,
        workspace: "workspace-one".into(),
        initial_session: "session-one".into(),
    };
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), bootstrap(target))
        .await
        .expect("a typed stop is not waited out");
    assert!(result.is_err());
}
