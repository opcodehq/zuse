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
        controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(
            root.clone(),
        )),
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
    // A sign-out is not a switch: the controller stops the computer with
    // its own typed reason, and the owner's return resumes it.
    root.account
        .send_replace(json!({"user":null,"login":null,"error":null}));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!source.closed.is_cancelled());
    root.account
        .send_replace(json!({"user":{"id":"someone-else"},"login":null,"error":null}));
    tokio::time::timeout(std::time::Duration::from_secs(2), source.closed.cancelled())
        .await
        .unwrap();
    assert_eq!(source.closed_message(), super::ACCOUNT_CHANGED_MESSAGE);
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
        controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(
            root.clone(),
        )),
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
        controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(Arc::new(
            Archived,
        ))),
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
        controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(Arc::new(
            Retrying(tokio::sync::Mutex::new(Some(receiver))),
        ))),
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
        controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(
            controller.clone(),
        )),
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
                controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(
                    Arc::new(Counting(send)),
                )),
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
        controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(
            controller.clone(),
        )),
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
        controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(
            controller.clone(),
        )),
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
        controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(Arc::new(
            Stopped,
        ))),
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

/// A controller whose watches blip the way they do in the field: the
/// account watch and the computer's status watch can each be made to end
/// (a token refresh, a workspace profile reassembled, an engine
/// reconnect), and every reopen is counted.
struct Blips {
    account: watch::Sender<Value>,
    /// While set, each account watch delivers the current status and ends.
    account_ends: std::sync::atomic::AtomicBool,
    account_opens: std::sync::atomic::AtomicUsize,
    /// While set, each status watch delivers `ready` and ends.
    environment_ends: std::sync::atomic::AtomicBool,
    environment_opens: std::sync::atomic::AtomicUsize,
}
impl Blips {
    fn new(account: Value) -> Arc<Self> {
        Arc::new(Self {
            account: watch::channel(account).0,
            account_ends: Default::default(),
            account_opens: Default::default(),
            environment_ends: Default::default(),
            environment_opens: Default::default(),
        })
    }
    fn opens(counter: &std::sync::atomic::AtomicUsize) -> usize {
        counter.load(std::sync::atomic::Ordering::Acquire)
    }
}
#[async_trait]
impl RpcService for Blips {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        use std::sync::atomic::Ordering;
        match method {
            methods::CLOUD_ACCOUNT_STATUS => {
                self.account_opens.fetch_add(1, Ordering::AcqRel);
                let rx = self.account.subscribe();
                let initial = rx.borrow().clone();
                if self.account_ends.load(Ordering::Acquire) {
                    return Ok(RpcReply::Stream(Box::pin(stream::once(
                        async move { initial },
                    ))));
                }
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
                self.environment_opens.fetch_add(1, Ordering::AcqRel);
                let ready = stream::once(async { json!({"state":"ready","epoch":1}) });
                if self.environment_ends.load(Ordering::Acquire) {
                    return Ok(RpcReply::Stream(Box::pin(ready)));
                }
                Ok(RpcReply::Stream(Box::pin(ready.chain(stream::pending()))))
            }
            methods::CLOUD_RPC => {
                assert_eq!(params["method"], methods::ENGINE_INFO);
                let id = params["requestId"].clone();
                Ok(RpcReply::Stream(Box::pin(stream::iter([
                    json!({"id":id,"ok":{"deviceId":"computer","workspaceScope":"synced"}}),
                ]))))
            }
            methods::CLOUD_ENVIRONMENT_RETRY => RpcReply::value(&json!({"retrying":false})),
            _ => Err(RpcError::UnknownMethod(method.into())),
        }
    }
}
fn team_target(controller: Arc<Blips>) -> CloudTarget {
    CloudTarget {
        controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(controller)),
        subject: "owner".into(),
        organization: Some("team".into()),
        workspace: "workspace-one".into(),
        initial_session: "session-one".into(),
    }
}
fn owner_in(organization: Option<&str>) -> Value {
    json!({"user":{"id":"owner","email":"owner@example.test"},"login":null,"error":null,"orgId":organization})
}
async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !done() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"));
}

/// 2026-12-21, prod, desktop 0.29.0: a team Intern's composer showed
/// "Couldn't connect: Cloud access ended" mid-session although nobody
/// switched account or workspace. Any account status that was not exactly
/// the owner in the team (one published while refreshing, with no user, or
/// with no organization yet) ended the computer's connection for good.
/// Such statuses now keep it; only another user ends it.
#[tokio::test]
async fn a_transient_account_status_keeps_the_connection() {
    let controller = Blips::new(owner_in(Some("team")));
    let target = team_target(controller.clone());
    let engine = bootstrap(target.clone()).await.unwrap();
    let mut link = engine.inner.remote_status().unwrap();
    for transient in [
        json!({"user":null,"login":null,"error":null}),
        json!({"login":{"state":"pending"},"error":null}),
        json!({"user":{"email":"owner@example.test"},"login":null,"error":null}),
        json!({"user":{"id":"owner"},"login":null,"error":"Zuse sign-in is unavailable."}),
        owner_in(None),
        json!({"user":{"id":""},"orgId":"team"}),
        json!({}),
    ] {
        controller.account.send_replace(transient.clone());
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            !engine.connection_stopped(),
            "{transient} ended the connection"
        );
    }
    controller.account.send_replace(owner_in(Some("team")));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(!engine.connection_stopped());
    assert_eq!(
        *link.borrow_and_update(),
        super::super::remote_connection::Status::Ready,
        "the link never left ready"
    );
}

/// 2026-12-25, prod, desktop 0.29.5: a switch from one team to another ended
/// the connection of every open Intern as if the account had changed, so each
/// return loaded them again. It rests, as it does for a personal workspace,
/// and is there on the return.
#[tokio::test]
async fn another_workspace_rests_the_connection_until_the_return() {
    for (home, away) in [
        (Some("team"), Some("another-team")),
        (Some("team"), None),
        (None, Some("team")),
    ] {
        let controller = Blips::new(owner_in(home));
        let mut target = team_target(controller.clone());
        target.organization = home.map(str::to_owned);
        let engine = bootstrap(target).await.unwrap();
        for status in [owner_in(away), owner_in(home)] {
            controller.account.send_replace(status);
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            assert!(!engine.connection_stopped(), "{home:?} to {away:?}");
        }
        assert_eq!(
            *engine.inner.remote_status().unwrap().borrow_and_update(),
            super::super::remote_connection::Status::Ready
        );
    }
}

/// Another user ends the connection. Retry then opens it again only for the
/// owner.
#[tokio::test]
async fn a_real_account_switch_ends_the_connection() {
    for switched in [
        json!({"user":{"id":"someone-else"},"orgId":"team"}),
        json!({"user":{"id":"someone-else"},"orgId":null}),
    ] {
        let controller = Blips::new(owner_in(Some("team")));
        let engine = bootstrap(team_target(controller.clone())).await.unwrap();
        controller.account.send_replace(switched.clone());
        eventually(&format!("{switched} ends the connection"), || {
            engine.connection_stopped()
        })
        .await;
        let mut link = engine.inner.remote_status().unwrap();
        eventually("the link reports why", || {
            matches!(&*link.borrow_and_update(),
                super::super::remote_connection::Status::Blocked(message)
                    if message == super::ACCOUNT_CHANGED_MESSAGE)
        })
        .await;
        assert!(
            !engine.retry_connection(),
            "a stopped link has no retry of its own"
        );
    }
}

/// An account watch that ends (a token refresh or a workspace profile being
/// reassembled ends the controller's stream) is opened again with backoff;
/// it never ends the connection. A switch reported on the reopened watch
/// still does.
#[tokio::test]
async fn an_ended_account_watch_is_opened_again() {
    use std::sync::atomic::Ordering;
    let controller = Blips::new(owner_in(Some("team")));
    controller.account_ends.store(true, Ordering::Release);
    let engine = bootstrap(team_target(controller.clone())).await.unwrap();
    eventually("the account watch is opened again", || {
        Blips::opens(&controller.account_opens) >= 3
    })
    .await;
    assert!(!engine.connection_stopped());
    controller.account_ends.store(false, Ordering::Release);
    controller.account.send_replace(owner_in(Some("team")));
    let opened = Blips::opens(&controller.account_opens);
    eventually("a live watch is open again", || {
        Blips::opens(&controller.account_opens) > opened
    })
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(!engine.connection_stopped());
    controller
        .account
        .send_replace(json!({"user":{"id":"someone-else"},"orgId":"team"}));
    eventually("a switch on the reopened watch ends it", || {
        engine.connection_stopped()
    })
    .await;
}

/// The computer's status watch ending (the controller's subscription
/// restarted, an engine reconnect) is opened again and the link stays
/// attached; it never reads as "Cloud access ended".
#[tokio::test]
async fn an_ended_environment_watch_is_opened_again_and_the_link_stays() {
    use std::sync::atomic::Ordering;
    let controller = Blips::new(owner_in(Some("team")));
    controller.environment_ends.store(true, Ordering::Release);
    let engine = bootstrap(team_target(controller.clone())).await.unwrap();
    let mut link = engine.inner.remote_status().unwrap();
    eventually("the status watch is opened again", || {
        Blips::opens(&controller.environment_opens) >= 3
    })
    .await;
    controller.environment_ends.store(false, Ordering::Release);
    let opened = Blips::opens(&controller.environment_opens);
    eventually("a live status watch is open again", || {
        Blips::opens(&controller.environment_opens) > opened
    })
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(!engine.connection_stopped());
    assert_eq!(
        *link.borrow_and_update(),
        super::super::remote_connection::Status::Ready
    );
}

/// A connection opening while the account status is still settling (no
/// user yet) waits for the owner's status instead of refusing.
#[tokio::test]
async fn an_open_waits_for_a_settled_account_status() {
    let controller = Blips::new(json!({"login":{"state":"pending"}}));
    let open = tokio::spawn(Source::open(team_target(controller.clone())));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(!open.is_finished(), "an unsettled status is waited out");
    controller.account.send_replace(owner_in(Some("team")));
    let source = tokio::time::timeout(std::time::Duration::from_secs(5), open)
        .await
        .expect("the owner's status opens it")
        .unwrap();
    assert!(source.is_ok());
}

/// After the connection ended, the composer's Retry and Refresh access are
/// not dead ends: for a cloud conversation they ask the conversation that
/// owns the computer to open it again (it reconnects past any backoff),
/// where before Retry did nothing and the model picker and chat choices
/// stayed unavailable until the app restarted.
#[gpui::test]
fn retry_and_refresh_access_reopen_an_ended_connection(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext as _;
    let runtime = super::super::watch_retry_tests::runtime();
    let _entered = runtime.enter();
    let controller = Blips::new(owner_in(Some("team")));
    let engine = runtime
        .block_on(bootstrap(team_target(controller.clone())))
        .unwrap();
    controller
        .account
        .send_replace(json!({"user":{"id":"someone-else"},"orgId":"team"}));
    runtime.block_on(eventually("the switch ends the connection", || {
        engine.connection_stopped()
    }));
    let state = cx.new(|_| AppState::new());
    state.update(cx, |state, cx| {
        state.attach_cloud_conversation(engine.clone(), "session-one".into(), cx)
    });
    let requests =
        |cx: &mut gpui::TestAppContext| state.read_with(cx, |s, _| s.cloud_retry_requests);
    assert_eq!(requests(cx), 0);
    cx.update(|cx| AppState::retry_computer(state.clone(), cx));
    assert_eq!(requests(cx), 1, "Retry asks the conversation to reopen it");
    cx.update(|cx| AppState::refresh_access(state.clone(), cx));
    assert_eq!(requests(cx), 2, "Refresh access reopens it too");
    // A live connection is only nudged: nothing is reopened.
    let live = runtime
        .block_on(bootstrap(team_target(Blips::new(owner_in(Some("team"))))))
        .unwrap();
    state.update(cx, |state, cx| {
        state.attach_cloud_conversation(live, "session-one".into(), cx)
    });
    cx.update(|cx| AppState::retry_computer(state.clone(), cx));
    assert_eq!(requests(cx), 2);
}

/// A controller that counts the status watches open on its computer: its
/// connection to the computer lives only while one is open.
struct Watched {
    account: watch::Sender<Value>,
    watching: Arc<std::sync::atomic::AtomicUsize>,
}
struct Watching(Arc<std::sync::atomic::AtomicUsize>);
impl Drop for Watching {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}
#[async_trait]
impl RpcService for Watched {
    async fn handle(&self, method: &str, _params: Value) -> Result<RpcReply, RpcError> {
        match method {
            methods::CLOUD_ACCOUNT_STATUS => {
                let initial = self.account.borrow().clone();
                Ok(RpcReply::Stream(Box::pin(
                    stream::once(async move { initial }).chain(stream::pending()),
                )))
            }
            methods::CLOUD_ENVIRONMENT => {
                self.watching
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                let guard = Watching(self.watching.clone());
                Ok(RpcReply::Stream(Box::pin(
                    stream::once(async { json!({"state":"ready","epoch":1}) }).chain(
                        stream::unfold(guard, |guard| async move {
                            std::future::pending::<()>().await;
                            drop(guard);
                            None
                        }),
                    ),
                )))
            }
            _ => Err(RpcError::UnknownMethod(method.into())),
        }
    }
}

/// Prod 2026-12-21 (Intern "Wiz 2.0"): the gateway logged the app closing
/// the woken computer's connection 2 s after the computer resumed. The
/// controller keeps a computer's connection only while a status watch is
/// open, and the wake dropped its watch at "ready", before the chat's link
/// had opened its own: the connection the wake had just opened closed, and
/// the link opened another. The wake now hands over its watch, held until
/// the link is open, so the woken connection is the one the chat uses.
#[tokio::test]
async fn a_woken_computer_keeps_its_connection_until_the_chat_link_opens() {
    let watching = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let controller = Arc::new(Watched {
        account: watch::channel(owner_in(None)).0,
        watching: watching.clone(),
    });
    let target = CloudTarget {
        controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(controller)),
        subject: "owner".into(),
        organization: None,
        workspace: "workspace-one".into(),
        initial_session: "session-one".into(),
    };
    let count = || watching.load(std::sync::atomic::Ordering::Acquire);
    let hold = super::super::wake_cloud_computer(target.clone())
        .await
        .expect("woken");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(count(), 1, "the woken computer is still watched");
    let source = Source::open(target).await.unwrap();
    eventually("the link watches it too", || count() == 2).await;
    drop(hold);
    eventually("the wake lets go", || count() == 1).await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(count(), 1, "the link's watch keeps the connection");
    drop(source);
}

/// This computer's engine across workspace switches: it refuses a request
/// stamped with a workspace that is no longer open, and a switch ends the
/// streams opened before it, as the runtime host does.
struct Host {
    open: watch::Sender<&'static str>,
}
impl Host {
    /// A client bound to the workspace open now, as attaching does.
    fn attach(self: &Arc<Self>) -> EngineHandle {
        let engine = EngineHandle::from_test_client(zuse_rpc::memory_client(self.clone()));
        engine
            .client()
            .bind_workspace_profile(Some((*self.open.borrow()).into()));
        engine
    }
}
#[async_trait]
impl RpcService for Host {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        if params["_zuseProfile"] != *self.open.borrow() {
            return Err(RpcError::Failed(
                "Workspace changed. Reopen this workspace before continuing.".into(),
            ));
        }
        let mut open = self.open.subscribe();
        let switched = async move {
            let _ = open.changed().await;
        };
        match method {
            methods::CLOUD_ACCOUNT_STATUS => Ok(RpcReply::Stream(Box::pin(
                stream::once(async { owner_in(Some("team")) }).chain(stream::pending()),
            ))),
            methods::CLOUD_ENVIRONMENT => Ok(RpcReply::Stream(Box::pin(
                stream::once(async { json!({"state":"ready","epoch":1}) })
                    .chain(stream::pending())
                    .take_until(Box::pin(switched)),
            ))),
            methods::CLOUD_RPC => {
                let id = params["requestId"].clone();
                let ok = if params["method"] == methods::ENGINE_INFO {
                    json!({"deviceId":"computer","workspaceScope":"synced"})
                } else {
                    json!({"answered":params["method"]})
                };
                Ok(RpcReply::Stream(Box::pin(stream::iter([
                    json!({"id":id,"ok":ok}),
                ]))))
            }
            methods::CLOUD_ENVIRONMENT_RETRY => RpcReply::value(&json!({"retrying":false})),
            _ => Err(RpcError::UnknownMethod(method.into())),
        }
    }
}

/// 2026-12-22, prod, desktop 0.29.3: after switching workspace and back,
/// every call to a team Intern's computer (transcript, commands, attachment
/// chunks) was refused with "Workspace changed" until the app restarted. The
/// open computer kept the engine client of the workspace it was opened in.
#[tokio::test]
async fn an_open_computer_keeps_answering_after_workspace_switches() {
    let host = Arc::new(Host {
        open: watch::channel("team").0,
    });
    let mut this_computer = AppState::new();
    this_computer.set_engine(host.attach());
    let computer = bootstrap(CloudTarget {
        controller: this_computer.controller().unwrap(),
        subject: "owner".into(),
        organization: Some("team".into()),
        workspace: "workspace-one".into(),
        initial_session: "session-one".into(),
    })
    .await
    .unwrap();
    let ask = || {
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            computer
                .client()
                .call(methods::UPLOAD_CHUNK, json!({"uploadId":"file"})),
        )
    };
    ask().await.unwrap().unwrap();
    for workspace in ["personal", "team again"] {
        host.open.send_replace(workspace);
        this_computer.set_engine(host.attach());
    }
    assert_eq!(
        ask().await.unwrap().unwrap(),
        json!({"answered":methods::UPLOAD_CHUNK})
    );
    // Its status is followed on the current engine too, at once.
    eventually("the computer's watches moved", || {
        host.open.receiver_count() == 1
    })
    .await;
    assert!(!computer.connection_stopped());
}

/// A cloud computer's chats list what waits from the server's records: no
/// queue is read from its engine, whatever that engine can do. Any other
/// engine's chats read theirs.
#[tokio::test]
async fn a_cloud_computers_chats_read_no_queue_from_its_engine() {
    let queue = [zuse_protocol::capabilities::MESSAGE_QUEUE_V1];
    let cloud = bootstrap(team_target(Blips::new(owner_in(Some("team")))))
        .await
        .unwrap()
        .with_test_capabilities(&queue);
    assert!(cloud.cloud_target().is_some());
    assert!(!super::super::watches_queue(&cloud));
    let here = EngineHandle::from_test_client(zuse_rpc::memory_client(Blips::new(owner_in(None))))
        .with_test_capabilities(&queue);
    assert!(super::super::watches_queue(&here));
}
