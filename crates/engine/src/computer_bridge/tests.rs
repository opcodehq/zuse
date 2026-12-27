//! The connector against an in-memory cloud: approvals, streaming, stop,
//! deadlines, outages, restarts and account changes.
use super::*;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
struct Cloud {
    /// Approved requests waiting for this host to claim them.
    approved: VecDeque<Value>,
    /// Requests the owner has stopped or whose grant ended.
    revoked: Vec<uuid::Uuid>,
    /// Every output a running request published, in order.
    progress: HashMap<uuid::Uuid, Vec<String>>,
    finished: HashMap<uuid::Uuid, (String, String)>,
    offers: Vec<Instant>,
    claims: usize,
    /// Requests are dropped as if the network were down.
    offline: bool,
    /// Finish reports are refused with this status (a rejected proof, say).
    refuse_finish: Option<u16>,
    /// Authorization checks never answer.
    hang_checks: bool,
    /// Waits for approved work are refused with this status (an older cloud).
    refuse_wait: Option<u16>,
    /// Waits for approved work received.
    waits: usize,
    /// The next wait is told to offer again (the cloud restarted, say).
    forgot: bool,
}

#[derive(Default, Clone)]
struct Fake(Arc<Mutex<Cloud>>);
impl Fake {
    fn approve(&self, command: &str, timeout_ms: u64) -> uuid::Uuid {
        let id = uuid::Uuid::new_v4();
        self.0.lock().unwrap().approved.push_back(
            json!({"id":id,"command":command,"cwd":std::env::temp_dir(),"timeoutMs":timeout_ms}),
        );
        id
    }
    fn finished(&self, id: uuid::Uuid) -> Option<(String, String)> {
        self.0.lock().unwrap().finished.get(&id).cloned()
    }
    async fn wait_finished(&self, id: uuid::Uuid, within: Duration) -> (String, String) {
        let deadline = Instant::now() + within;
        loop {
            if let Some(done) = self.finished(id) {
                return done;
            }
            assert!(Instant::now() < deadline, "request {id} never finished");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
#[async_trait::async_trait]
impl Transport for Fake {
    async fn send(&self, body: Value) -> Result<Value, SendError> {
        if body["action"] == "check" && self.0.lock().unwrap().hang_checks {
            std::future::pending::<()>().await;
        }
        if body["action"] == "wait" {
            let deadline = Instant::now() + Duration::from_millis(body["waitMs"].as_u64().unwrap());
            loop {
                {
                    let mut cloud = self.0.lock().unwrap();
                    if let Some(status) = cloud.refuse_wait {
                        return Err(SendError::Rejected(status));
                    }
                    cloud.waits += 1;
                    if std::mem::take(&mut cloud.forgot) {
                        return Ok(Value::Null);
                    }
                    if !cloud.approved.is_empty() {
                        return Ok(json!(true));
                    }
                }
                if Instant::now() >= deadline {
                    return Ok(json!(false));
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        let mut cloud = self.0.lock().unwrap();
        if cloud.offline {
            return Err(SendError::Unavailable("offline".into()));
        }
        if body["action"] == "finish" {
            if let Some(status) = cloud.refuse_finish {
                return Err(SendError::Rejected(status));
            }
        }
        let request = || uuid::Uuid::parse_str(body["request"].as_str().unwrap()).unwrap();
        Ok(match body["action"].as_str().unwrap() {
            "offer" => {
                cloud.offers.push(Instant::now());
                Value::Null
            }
            "claim" => {
                cloud.claims += 1;
                cloud.approved.pop_front().unwrap_or(Value::Null)
            }
            "check" => {
                let id = request();
                if cloud.revoked.contains(&id) || cloud.finished.contains_key(&id) {
                    json!(false)
                } else {
                    cloud
                        .progress
                        .entry(id)
                        .or_default()
                        .push(body["output"].as_str().unwrap_or_default().to_owned());
                    json!(true)
                }
            }
            "finish" => {
                let id = request();
                if cloud.finished.contains_key(&id) {
                    return Err(SendError::Rejected(409));
                }
                cloud.finished.insert(
                    id,
                    (
                        body["status"].as_str().unwrap().to_owned(),
                        body["output"].as_str().unwrap().to_owned(),
                    ),
                );
                Value::Null
            }
            other => panic!("unexpected action {other}"),
        })
    }
}

fn timing() -> Timing {
    Timing {
        heartbeat: Duration::from_millis(50),
        offline_limit: Duration::from_millis(600),
        backoff_min: Duration::from_millis(40),
        backoff_max: Duration::from_millis(320),
        stable_after: Duration::from_secs(60),
        claim_wait: Duration::ZERO,
    }
}

struct Running {
    fake: Fake,
    journal: tempfile::TempDir,
    stop: CancellationToken,
    status: watch::Receiver<BridgeStatus>,
    handle: tokio::task::JoinHandle<Result<Exit>>,
}

fn start_in(fake: &Fake, journal: tempfile::TempDir, owner: Arc<AtomicBool>) -> Running {
    start_with(fake, journal, owner, timing())
}

fn start_with(
    fake: &Fake,
    journal: tempfile::TempDir,
    owner: Arc<AtomicBool>,
    timing: Timing,
) -> Running {
    let (status, receiver) = watch::channel(BridgeStatus::default());
    let host = Host::new(
        vec!["/bin/sh".into()],
        true,
        std::env::temp_dir(),
        "me".into(),
        journal.path().to_owned(),
        Arc::new(fake.clone()),
        timing,
        Arc::new(move || owner.load(Ordering::SeqCst)),
        status,
    )
    .unwrap();
    let stop = CancellationToken::new();
    let handle = tokio::spawn(Arc::new(host).run(stop.clone()));
    Running {
        fake: fake.clone(),
        journal,
        stop,
        status: receiver,
        handle,
    }
}

#[tokio::test]
async fn an_admitted_request_is_never_started_twice_and_finished_ones_republish() {
    let fake = Fake::default();
    let journal = tempfile::tempdir().unwrap();
    let marker = journal
        .path()
        .join("..")
        .join(format!("ran-{}", uuid::Uuid::new_v4()));
    // A run admitted before a crash, without a result: its outcome is unknown.
    let admitted = uuid::Uuid::new_v4();
    std::fs::write(
        journal.path().join(admitted.to_string()),
        r#"{"state":"admitted"}"#,
    )
    .unwrap();
    // A run that finished but whose result never reached the cloud.
    let finished = uuid::Uuid::new_v4();
    std::fs::write(
        journal.path().join(finished.to_string()),
        json!({"task":uuid::Uuid::new_v4(),"state":"finished","status":"exit status: 0","output":"saved"})
            .to_string(),
    )
    .unwrap();
    fake.0.lock().unwrap().approved.push_back(json!({"id":admitted,
        "command":format!("touch '{}'", marker.display()),"cwd":std::env::temp_dir(),"timeoutMs":5000}));
    let host = start_in(&fake, journal, Arc::new(AtomicBool::new(true)));
    let (status, output) = fake.wait_finished(finished, Duration::from_secs(2)).await;
    assert_eq!(
        (status.as_str(), output.as_str()),
        ("exit status: 0", "saved")
    );
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!marker.exists(), "an admitted request ran again");
    assert!(fake.finished(admitted).is_none());
    assert!(host.journal.path().join(admitted.to_string()).exists());
    assert!(!host.journal.path().join(finished.to_string()).exists());
}

#[tokio::test]
async fn signing_out_stops_commands_and_pauses_until_the_owner_returns() {
    let fake = Fake::default();
    let owner = Arc::new(AtomicBool::new(true));
    let id = fake.approve("sleep 30", 600_000);
    let (status, mut updates) = watch::channel(BridgeStatus::default());
    let stop = CancellationToken::new();
    let journal = tempfile::tempdir().unwrap();
    let factory = {
        let fake = fake.clone();
        let owner = owner.clone();
        let journal = journal.path().to_owned();
        move |status| {
            let owner = owner.clone();
            Host::new(
                vec!["/bin/sh".into()],
                true,
                std::env::temp_dir(),
                "me".into(),
                journal.clone(),
                Arc::new(fake.clone()),
                timing(),
                Arc::new(move || owner.load(Ordering::SeqCst)),
                status,
            )
        }
    };
    let watched = owner.clone();
    let supervisor = tokio::spawn(supervise(
        factory,
        Arc::new(move || watched.load(Ordering::SeqCst)),
        None,
        timing(),
        status,
        stop.clone(),
    ));
    while !fake.0.lock().unwrap().progress.contains_key(&id) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    owner.store(false, Ordering::SeqCst);
    let (done, _) = fake.wait_finished(id, Duration::from_secs(2)).await;
    assert_eq!(done, "stopped: signed out");
    updates
        .wait_for(|s| s.state == "paused")
        .await
        .expect("paused while signed out");
    let offers = fake.0.lock().unwrap().offers.len();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        fake.0.lock().unwrap().offers.len(),
        offers,
        "offered while paused"
    );
    owner.store(true, Ordering::SeqCst);
    // Without an account watch the supervisor rechecks at its backoff ceiling.
    tokio::time::timeout(
        Duration::from_secs(2),
        updates.wait_for(|s| s.state == "online"),
    )
    .await
    .expect("resumed for the owner")
    .unwrap();
    stop.cancel();
    supervisor.await.unwrap();
    assert_eq!(updates.borrow().state, "off");
}

#[test]
fn engine_connector_resumes_only_for_the_profile_that_enabled_it() {
    let profile = tempfile::tempdir().unwrap();
    assert!(read_enabled(profile.path()).is_none());
    let enabled = Enabled {
        owner: "user_1".into(),
        device_id: "mac".into(),
        label: "Mac".into(),
    };
    write_enabled(profile.path(), &enabled).unwrap();
    assert_eq!(read_enabled(profile.path()), Some(enabled));
    std::fs::write(enabled_path(profile.path()), "{").unwrap();
    assert!(read_enabled(profile.path()).is_none());
}

#[test]
fn the_cloud_address_must_be_https_or_local() {
    assert_eq!(
        origin("https://api.zuse.sh").unwrap(),
        "https://api.zuse.sh"
    );
    assert_eq!(
        origin("http://127.0.0.1:28700/").unwrap(),
        "http://127.0.0.1:28700"
    );
    for bad in [
        "http://api.zuse.sh",
        "https://user:pw@api.zuse.sh",
        "https://api.zuse.sh/v1",
        "ftp://api.zuse.sh",
    ] {
        assert!(origin(bad).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn work_claimed_as_the_connector_stops_never_starts() {
    let fake = Fake::default();
    let journal = tempfile::tempdir().unwrap();
    let marker = journal
        .path()
        .join("..")
        .join(format!("ran-{}", uuid::Uuid::new_v4()));
    let (status, _) = watch::channel(BridgeStatus::default());
    let host = Arc::new(
        Host::new(
            vec!["/bin/sh".into()],
            true,
            std::env::temp_dir(),
            "me".into(),
            journal.path().to_owned(),
            Arc::new(fake.clone()),
            timing(),
            Arc::new(|| true),
            status,
        )
        .unwrap(),
    );
    let id = uuid::Uuid::new_v4();
    let stopped = CancellationToken::new();
    stopped.cancel();
    host.clone()
        .run_one(
            Claimed {
                id,
                command: format!("touch '{}'", marker.display()),
                cwd: std::env::temp_dir(),
                timeout_ms: Some(5000),
            },
            stopped,
        )
        .await;
    assert!(!marker.exists());
    assert_eq!(
        fake.finished(id).map(|done| done.0).as_deref(),
        Some("stopped before start")
    );
}

#[tokio::test]
async fn a_computer_with_nothing_to_do_only_waits() {
    let fake = Fake::default();
    let _host = start_with(
        &fake,
        tempfile::tempdir().unwrap(),
        Arc::new(AtomicBool::new(true)),
        Timing {
            heartbeat: Duration::from_millis(10),
            claim_wait: Duration::from_millis(30),
            ..timing()
        },
    );
    let asked = || {
        let cloud = fake.0.lock().unwrap();
        (cloud.offers.len(), cloud.claims)
    };
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(asked(), (1, 1));
    // A cloud that no longer has the offer gets it once more.
    fake.0.lock().unwrap().forgot = true;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(asked(), (2, 2));
    // Work approved during a wait is still claimed at once.
    let id = fake.approve("echo seen", 5000);
    let (status, output) = fake.wait_finished(id, Duration::from_secs(5)).await;
    assert_eq!((status.as_str(), output.trim()), ("exit status: 0", "seen"));
}
