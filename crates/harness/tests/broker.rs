use async_trait::async_trait;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use zuse_harness::{broker::*, *};
struct Budget(AtomicUsize);
#[async_trait]
impl RequestBudget for Budget {
    async fn reserve(&self) -> Result<(), Error> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}
struct Connections {
    calls: Mutex<Vec<String>>,
    retries: Mutex<Vec<u32>>,
    unauthorized: bool,
}
#[async_trait]
impl BrokerHost for Connections {
    async fn connections(&self, _: &ModelInput) -> Result<Vec<Connection>, Error> {
        Ok(vec![
            Connection {
                id: "a".into(),
                authorized: true,
                preferred: true,
            },
            Connection {
                id: "b".into(),
                authorized: true,
                preferred: false,
            },
        ])
    }
    async fn request(&self, id: &str, input: ModelInput) -> Result<ModelOutput, Error> {
        self.calls.lock().unwrap().push(id.into());
        self.retries.lock().unwrap().push(input.retry_index);
        if id == "a" {
            return Err(Error::Model {
                code: if self.unauthorized {
                    "http_401"
                } else {
                    "subscription_sharing_usage_limit_exceeded"
                }
                .into(),
                status: Some(if self.unauthorized { 401 } else { 429 }),
            });
        }
        Ok(ModelOutput {
            messages: vec![],
            calls: vec![],
            text: "ok".into(),
            usage: Usage {
                connection_id: id.into(),
                ..Default::default()
            },
        })
    }
    fn switched(&self, _: &str, _: Option<&str>, _: &str) {}
}
fn input(budget: Arc<Budget>) -> ModelInput {
    ModelInput {
        root_id: "root".into(),
        agent_id: "root".into(),
        model: "model".into(),
        reasoning: None,
        messages: Arc::new(vec![]),
        tools: Arc::new(Tools::new()),
        purpose: Default::default(),
        retry_index: 0,
        cancel: tokio_util::sync::CancellationToken::new(),
        text: Arc::new(|_| {}),
        thinking: Arc::new(|_| {}),
        busy: Arc::new(|| {}),
        budget,
        report: Arc::new(|_| {}),
    }
}
#[tokio::test]
async fn quota_switch_preserves_root_affinity_for_children_and_charges_retry() {
    let host = Arc::new(Connections {
        calls: Mutex::new(vec![]),
        retries: Mutex::new(vec![]),
        unauthorized: false,
    });
    let broker = AccountBroker::new(host.clone());
    let budget = Arc::new(Budget(AtomicUsize::new(0)));
    assert_eq!(
        broker
            .request(input(budget.clone()))
            .await
            .unwrap()
            .usage
            .connection_id,
        "b"
    );
    let mut child = input(budget.clone());
    child.agent_id = "child".into();
    broker.request(child).await.unwrap();
    assert_eq!(*host.calls.lock().unwrap(), vec!["a", "b", "b"]);
    assert_eq!(*host.retries.lock().unwrap(), vec![0, 1, 0]);
    assert_eq!(budget.0.load(Ordering::Relaxed), 1);
}
#[tokio::test]
async fn authentication_failure_requires_reauthorization_instead_of_account_fallback() {
    let host = Arc::new(Connections {
        calls: Mutex::new(vec![]),
        retries: Mutex::new(vec![]),
        unauthorized: true,
    });
    let broker = AccountBroker::new(host.clone());
    assert!(matches!(
        broker
            .request(input(Arc::new(Budget(AtomicUsize::new(0)))))
            .await,
        Err(Error::Model {
            status: Some(401),
            ..
        })
    ));
    assert_eq!(*host.calls.lock().unwrap(), vec!["a"]);
}
struct TransientFailure {
    calls: AtomicUsize,
    code: &'static str,
    status: Option<u16>,
    emit: bool,
    recover: bool,
    cancel: bool,
}
#[async_trait]
impl BrokerHost for TransientFailure {
    async fn connections(&self, _: &ModelInput) -> Result<Vec<Connection>, Error> {
        Ok(vec![Connection {
            id: "a".into(),
            authorized: true,
            preferred: true,
        }])
    }
    async fn request(&self, _: &str, input: ModelInput) -> Result<ModelOutput, Error> {
        let call = self.calls.fetch_add(1, Ordering::Relaxed);
        assert_eq!(input.retry_index, call as u32);
        if self.recover && call > 0 {
            return Ok(ModelOutput {
                messages: vec![],
                calls: vec![],
                text: "recovered".into(),
                usage: Usage::default(),
            });
        }
        if self.emit {
            (input.text)("partial".into());
        }
        if self.cancel {
            input.cancel.cancel();
        }
        Err(Error::Model {
            code: self.code.into(),
            status: self.status,
        })
    }
    fn switched(&self, _: &str, _: Option<&str>, _: &str) {}
}
fn failing_host(code: &'static str, status: Option<u16>) -> TransientFailure {
    TransientFailure {
        calls: AtomicUsize::new(0),
        code,
        status,
        emit: false,
        recover: false,
        cancel: false,
    }
}
#[tokio::test]
async fn transient_errors_have_bounded_budgeted_retries() {
    for (code, status, expected) in [
        ("http_500", Some(500), 3),
        ("http_502", Some(502), 3),
        ("http_504", Some(504), 3),
        ("server_error", Some(503), 3),
        ("model_connection_failed", None, 3),
        // A stall already waited out a full bound: asked once more only.
        ("model_headers_timeout", None, 2),
        ("model_stream_timeout", None, 2),
        ("model_stalled", None, 2),
        ("stream_interrupted", None, 3),
        ("provider_stream_error", None, 1),
        ("http_429", Some(429), 1),
        ("http_400", Some(400), 1),
    ] {
        let host = Arc::new(failing_host(code, status));
        let budget = Arc::new(Budget(AtomicUsize::new(0)));
        let result = AccountBroker::new(host.clone())
            .request(input(budget.clone()))
            .await;
        assert!(
            matches!(result, Err(Error::Model {code: ref actual, status: actual_status}) if actual == code && actual_status == status)
        );
        assert_eq!(host.calls.load(Ordering::Relaxed), expected, "{code}");
        assert_eq!(budget.0.load(Ordering::Relaxed), expected - 1);
    }
}
/// INF-25: a busy model is asked again, more and more slowly, for minutes
/// before the turn ends, and the chat is told each time. A plan's or a
/// day's limit is not a busy model: it ends the turn at once.
#[tokio::test(start_paused = true)]
async fn a_busy_model_is_waited_for() {
    let told = Arc::new(AtomicUsize::new(0));
    let ask = |host: &Arc<TransientFailure>| {
        let mut input = input(Arc::new(Budget(AtomicUsize::new(0))));
        let count = told.clone();
        input.busy = Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
        });
        let broker = AccountBroker::new(host.clone());
        async move { broker.request(input).await }
    };
    for (code, status) in [
        ("http_503", Some(503)),
        ("overloaded_error", Some(503)),
        ("rate_limit_error", Some(429)),
        ("inference_upstream_busy", Some(503)),
        ("inference_computer_rate_limit", Some(429)),
    ] {
        told.store(0, Ordering::Relaxed);
        let host = Arc::new(failing_host(code, status));
        let started = tokio::time::Instant::now();
        assert!(ask(&host).await.is_err());
        let waited = started.elapsed();
        assert!(
            waited > std::time::Duration::from_secs(180) && waited <= BUSY_LIMIT,
            "{code}: {waited:?}"
        );
        let calls = host.calls.load(Ordering::Relaxed);
        assert_eq!(calls, 14, "{code}: 1, 2, 4, 8, 16, then every 30 seconds");
        assert_eq!(told.load(Ordering::Relaxed), calls - 1, "{code}");
        let mut recovering = failing_host(code, status);
        recovering.recover = true;
        let output = ask(&Arc::new(recovering)).await.unwrap();
        assert_eq!(output.text, "recovered");
    }
    for code in [
        "http_429",
        "insufficient_quota",
        "inference_computer_spend_limit",
        "inference_upstream_quota",
    ] {
        let host = Arc::new(failing_host(code, Some(429)));
        assert!(ask(&host).await.is_err());
        assert_eq!(host.calls.load(Ordering::Relaxed), 1, "{code}");
    }
}
#[tokio::test]
async fn retry_recovers_but_never_replays_partial_output_or_cancellation() {
    let mut recovering = failing_host("http_504", Some(504));
    recovering.recover = true;
    let host = Arc::new(recovering);
    assert_eq!(
        AccountBroker::new(host.clone())
            .request(input(Arc::new(Budget(AtomicUsize::new(0)))))
            .await
            .unwrap()
            .text,
        "recovered"
    );
    assert_eq!(host.calls.load(Ordering::Relaxed), 2);
    for cancel in [false, true] {
        let mut failure = failing_host("http_504", Some(504));
        failure.emit = !cancel;
        failure.cancel = cancel;
        let host = Arc::new(failure);
        assert!(
            AccountBroker::new(host.clone())
                .request(input(Arc::new(Budget(AtomicUsize::new(0)))))
                .await
                .is_err()
        );
        assert_eq!(host.calls.load(Ordering::Relaxed), 1);
    }
}
#[test]
fn portable_history_removes_account_bound_metadata_and_preserves_tool_outcomes() {
    let message:Message=serde_json::from_value(json!({"role":"assistant","providerOptions":{"openai":{"id":"private-a"}},"content":[{"type":"reasoning","text":"private"},{"type":"text","text":"answer","providerOptions":{"openai":{"id":"private-b"}}}]})).unwrap();
    let message = Arc::new(message);
    let portable = portable_history(std::slice::from_ref(&message));
    assert!(message.metadata.contains_key("providerOptions"));
    assert_eq!(message.content.as_array().unwrap().len(), 2);
    assert!(!std::ptr::eq(&*message.content, &*portable[0].content));
    let again = portable_history(&portable);
    assert!(std::ptr::eq(&*portable[0].content, &*again[0].content));
    assert!(std::ptr::eq(&*portable[0].metadata, &*again[0].metadata));
    let portable = serde_json::to_value(portable).unwrap();
    assert_eq!(portable[0]["content"].as_array().unwrap().len(), 1);
    assert_eq!(portable[0]["content"][0]["text"], "answer");
    assert_eq!(portable[0].get("providerOptions"), None);
    assert_eq!(portable[0]["content"][0].get("providerOptions"), None);
    let _: Value = portable;
}
