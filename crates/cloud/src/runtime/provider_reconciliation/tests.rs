//! Classification rules (pure) and the whole pass against a real PostgreSQL
//! schema built from the release manifest, with a fake provider listing.
use super::*;
use crate::providers::{ExecResult, Machine, MachineUsage, ProviderError, contract::*};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sqlx::PgPool;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

const HOUR: i64 = 3_600_000;
const NOW: i64 = 1_800_000_000_000;

fn config(mode: Mode) -> Config {
    let mut config = Config::from_lookup(|_| None).unwrap();
    config.mode = mode;
    config
}
fn machine(id: &str, state: MachineState) -> ListedMachine {
    ListedMachine {
        id: id.into(),
        name: format!("zr-{id}"),
        state,
        created_at_ms: None,
    }
}
fn ready(last_activity_at: i64) -> CurrentWorkspace {
    CurrentWorkspace {
        id: "ws-1".into(),
        account: Some("user-1".into()),
        state: "ready".into(),
        desired: "ready".into(),
        runtime: Some("online".into()),
        last_activity_at: Some(last_activity_at),
        updated_at: Some(last_activity_at),
        lifecycle_phase: Some("ready".into()),
        ..CurrentWorkspace::default()
    }
}
fn current(ws: CurrentWorkspace) -> Facts {
    Facts {
        workspace: Some(ws),
        ..Facts::default()
    }
}
fn owner(status: &str) -> Facts {
    Facts {
        owner: Some(Owner {
            workspace_id: Some("ws-gone".into()),
            source: "ledger".into(),
            status: status.into(),
            ..Owner::default()
        }),
        ..Facts::default()
    }
}

#[test]
fn a_machine_unknown_to_this_environment_is_never_touched() {
    let config = config(Mode::SleepAndDelete);
    for state in [MachineState::Running, MachineState::Paused] {
        let verdict = classify(
            &machine("other-env", state),
            &Facts::default(),
            NOW,
            &config,
        );
        assert_eq!(verdict.class, Class::Foreign);
        assert_eq!(verdict.planned, Planned::Nothing);
        assert!(!verdict.alert);
    }
}

#[test]
fn a_genuinely_active_computer_is_expected_awake() {
    let config = config(Mode::Sleep);
    let awake = machine("m", MachineState::Running);
    let stale = NOW - 10 * HOUR;
    let cases = [
        ready(NOW - HOUR),
        CurrentWorkspace {
            live_lease: true,
            ..ready(stale)
        },
        CurrentWorkspace {
            active_turn: true,
            ..ready(stale)
        },
        CurrentWorkspace {
            launch_intent: true,
            ..ready(stale)
        },
        CurrentWorkspace {
            last_turn_at: Some(NOW - 60_000),
            ..ready(stale)
        },
    ];
    for ws in cases {
        let verdict = classify(&awake, &current(ws.clone()), NOW, &config);
        assert_eq!(
            (verdict.class, verdict.planned),
            (Class::Expected, Planned::Nothing),
            "{ws:?}"
        );
    }
    // Recent work on the machine (allocation, lifecycle, a pending job) too.
    let mut facts = current(ready(stale));
    facts.in_flight = Some("lifecycle".into());
    assert_eq!(
        classify(&awake, &facts, NOW, &config).class,
        Class::Expected
    );
    let mut facts = current(CurrentWorkspace {
        pending_job: true,
        ..ready(stale)
    });
    facts.in_flight = None;
    assert_eq!(
        classify(&awake, &facts, NOW, &config).class,
        Class::Expected
    );
    // Infrastructure is never touched, whatever else is true.
    let facts = Facts {
        infrastructure: Some("auth-authority".into()),
        ..owner("deleted")
    };
    assert_eq!(
        classify(&awake, &facts, NOW, &config).class,
        Class::Expected
    );
}

#[test]
fn an_awake_machine_the_database_records_asleep_is_slept() {
    let config = config(Mode::Sleep);
    for (state, desired) in [("paused", "paused"), ("archived", "archived")] {
        let ws = CurrentWorkspace {
            state: state.into(),
            desired: desired.into(),
            lifecycle_phase: Some("paused".into()),
            ..ready(NOW - 30 * HOUR)
        };
        let verdict = classify(
            &machine("m", MachineState::Running),
            &current(ws),
            NOW,
            &config,
        );
        assert_eq!(
            (verdict.class, verdict.reason, verdict.planned),
            (Class::ShouldSleep, "asleep-in-database", Planned::Sleep)
        );
    }
    // A resume in flight (desired ready) is a transition, never slept.
    let resuming = CurrentWorkspace {
        state: "resuming".into(),
        desired: "ready".into(),
        lifecycle_phase: Some("waking".into()),
        updated_at: Some(NOW - 60_000),
        ..ready(NOW - 30 * HOUR)
    };
    let verdict = classify(
        &machine("m", MachineState::Running),
        &current(resuming.clone()),
        NOW,
        &config,
    );
    assert_eq!((verdict.class, verdict.alert), (Class::Expected, false));
    // ... unless it has been stuck past the bound: alert, still no action.
    let stuck = CurrentWorkspace {
        updated_at: Some(NOW - 30 * HOUR),
        ..resuming
    };
    let verdict = classify(
        &machine("m", MachineState::Running),
        &current(stuck),
        NOW,
        &config,
    );
    assert_eq!(
        (verdict.class, verdict.planned, verdict.alert),
        (Class::Expected, Planned::Nothing, true)
    );
}

#[test]
fn leftovers_are_slept_and_only_a_deleted_workspaces_machine_is_deletable() {
    let config = config(Mode::SleepAndDelete);
    let awake = machine("m", MachineState::Running);
    let asleep = machine("m", MachineState::Paused);
    for status in ["deleted", "missing"] {
        let verdict = classify(&awake, &owner(status), NOW, &config);
        assert_eq!(
            (verdict.class, verdict.reason, verdict.planned),
            (Class::ShouldNotExist, "workspace-deleted", Planned::Sleep)
        );
        let verdict = classify(&asleep, &owner(status), NOW, &config);
        assert_eq!(verdict.planned, Planned::Delete);
        // Sleeping first keeps the same verdict, so the deletion window keeps running.
        assert_eq!(
            verdict.key(),
            classify(&awake, &owner(status), NOW, &config).key()
        );
    }
    // A live workspace's replaced machine, or a builder leftover: sleep only.
    let replaced = classify(&awake, &owner("alive"), NOW, &config);
    assert_eq!(
        (replaced.reason, replaced.planned),
        ("replaced", Planned::Sleep)
    );
    assert_eq!(
        classify(&asleep, &owner("alive"), NOW, &config).planned,
        Planned::Nothing
    );
    let builder = Facts {
        builder: Some("machine-image".into()),
        ..Facts::default()
    };
    assert_eq!(
        classify(&awake, &builder, NOW, &config).reason,
        "builder-leftover"
    );
    assert_eq!(
        classify(&asleep, &builder, NOW, &config).planned,
        Planned::Nothing
    );
    // A provider state in transition is never acted on.
    let starting = machine("m", MachineState::Starting);
    assert_eq!(
        classify(&starting, &owner("deleted"), NOW, &config).planned,
        Planned::Nothing
    );
}

#[test]
fn standby_is_hibernated_only_when_enabled_and_asleep_in_the_database() {
    let paused = CurrentWorkspace {
        state: "paused".into(),
        desired: "paused".into(),
        lifecycle_phase: Some("paused".into()),
        ..ready(NOW - 30 * HOUR)
    };
    let standby = machine("m", MachineState::Standby);
    // Off by default: standby stays "not awake", as before.
    let off = config(Mode::Sleep);
    assert!(!off.hibernate_standby);
    let verdict = classify(&standby, &current(paused.clone()), NOW, &off);
    assert_eq!(
        (
            verdict.class,
            verdict.reason,
            verdict.planned,
            verdict.alert
        ),
        (Class::Expected, "not-awake", Planned::Nothing, false)
    );
    // A deleted workspace's standby machine waits for `sleep-and-delete`.
    assert_eq!(
        classify(&standby, &owner("deleted"), NOW, &off).planned,
        Planned::Delete
    );
    assert_eq!(
        classify(&standby, &owner("alive"), NOW, &off).planned,
        Planned::Nothing
    );

    let mut on = config(Mode::Sleep);
    on.hibernate_standby = true;
    for (state, desired) in [("paused", "paused"), ("archived", "archived")] {
        let ws = CurrentWorkspace {
            state: state.into(),
            desired: desired.into(),
            ..paused.clone()
        };
        let verdict = classify(&standby, &current(ws), NOW, &on);
        assert_eq!(
            (verdict.class, verdict.reason, verdict.planned),
            (Class::ShouldSleep, STANDBY_ASLEEP, Planned::Sleep)
        );
    }
    // Already hibernated: nothing to do.
    let hibernated = machine("m", MachineState::Paused);
    assert_eq!(
        classify(&hibernated, &current(paused.clone()), NOW, &on).reason,
        "not-awake"
    );
    // Wanted awake, waking, or a lifecycle step under way: never touched.
    for ws in [
        ready(NOW - HOUR),
        CurrentWorkspace {
            state: "resuming".into(),
            desired: "ready".into(),
            lifecycle_phase: Some("waking".into()),
            ..paused.clone()
        },
        CurrentWorkspace {
            lifecycle_phase: Some("quiescing".into()),
            ..paused.clone()
        },
    ] {
        let verdict = classify(&standby, &current(ws.clone()), NOW, &on);
        assert_eq!(verdict.planned, Planned::Nothing, "{ws:?}");
    }
    let in_flight = Facts {
        in_flight: Some("resume".into()),
        ..current(paused)
    };
    assert_eq!(
        classify(&standby, &in_flight, NOW, &on).planned,
        Planned::Nothing
    );
    // Leftovers in standby hibernate first; a deleted workspace's machine is
    // then deletable under the same verdict, so its window keeps running.
    let leftover = classify(&standby, &owner("deleted"), NOW, &on);
    assert_eq!(
        (leftover.reason, leftover.planned),
        ("workspace-deleted", Planned::Sleep)
    );
    assert_eq!(
        classify(&hibernated, &owner("deleted"), NOW, &on).key(),
        leftover.key()
    );
    assert_eq!(
        classify(&standby, &owner("alive"), NOW, &on).planned,
        Planned::Sleep
    );
    // Someone else's standby machine is never touched.
    assert_eq!(
        classify(&standby, &Facts::default(), NOW, &on).planned,
        Planned::Nothing
    );
}

#[test]
fn the_standby_backstop_flag_is_strict_and_off_by_default() {
    let parse = |value: Option<&str>| {
        Config::from_lookup(|name| {
            (name == "ZUSE_CLOUD_PROVIDER_RECONCILIATION_HIBERNATE_STANDBY")
                .then(|| value.map(str::to_owned))
                .flatten()
        })
        .map(|config| config.hibernate_standby)
    };
    assert!(!parse(None).unwrap());
    assert!(!parse(Some("")).unwrap());
    assert!(!parse(Some("false")).unwrap());
    assert!(parse(Some("true")).unwrap());
    assert!(parse(Some("yes")).is_err());
}

fn day(machine: &str, running: u64, standby: u64) -> cost::MachineDay {
    cost::MachineDay {
        machine_id: machine.into(),
        running_seconds: running,
        standby_seconds: standby,
        cost_micros: 0,
        account: None,
        last_activity_at: None,
    }
}

#[test]
fn the_cost_check_flags_hours_of_standby_alongside_running_findings() {
    use cost::Finding;
    let config = config(Mode::Sleep);
    let threshold = u64::try_from(config.standby_alert_ms / 1000).unwrap();
    let findings = cost::evaluate(
        0,
        &[
            day("vm-short", 0, threshold - 1),
            day("vm-standby", 0, threshold),
            day("vm-both", 23 * 3600, 2 * threshold),
        ],
        &BTreeMap::new(),
        &config,
    );
    assert_eq!(
        findings,
        vec![
            Finding::Standby {
                machine_id: "vm-standby".into(),
                standby_seconds: threshold,
            },
            Finding::Standby {
                machine_id: "vm-both".into(),
                standby_seconds: 2 * threshold,
            },
            Finding::AwakeAllDay {
                machine_id: "vm-both".into(),
                running_seconds: 23 * 3600,
            },
        ]
    );
}

#[test]
fn meter_drift_flags_unmetered_overmetered_and_total_gaps_only() {
    use cost::Finding;
    let mut config = config(Mode::Sleep);
    config.drift_alert_ms = 30 * 60_000;
    config.drift_total_alert_ms = 2 * HOUR;
    let provider = vec![
        ("vm-match".to_owned(), 3 * 3600),
        ("vm-close".to_owned(), 3600),
        ("vm-unmetered".to_owned(), 3600 + 1800 + 1),
        ("vm-original-terms".to_owned(), 10 * 3600),
    ];
    let meter = BTreeMap::from([
        ("vm-match".to_owned(), Some(3 * 3600)),
        ("vm-close".to_owned(), Some(3600 - 1800)),
        ("vm-original-terms".to_owned(), None),
        ("vm-overmetered".to_owned(), Some(3600)),
    ]);
    let findings = cost::drift(&provider, &meter, &config);
    assert_eq!(
        findings,
        vec![
            Finding::MeterDrift {
                machine_id: "vm-overmetered".into(),
                provider_seconds: 0,
                metered_seconds: 3600,
            },
            Finding::MeterDrift {
                machine_id: "vm-unmetered".into(),
                provider_seconds: 5401,
                metered_seconds: 0,
            },
        ]
    );
    // Totals: 4 comparable machines, 3h + 1h + 1.5h vs 3h + 0.5h + 1h; a
    // machine settled without machine time is left out.
    config.drift_total_alert_ms = HOUR;
    assert_eq!(
        cost::drift(&provider, &meter, &config).last(),
        Some(&Finding::MeterDriftTotal {
            machines: 4,
            provider_seconds: 3 * 3600 + 3600 + 5401,
            metered_seconds: 3 * 3600 + 1800 + 3600,
        })
    );
    // Nothing ran and nothing was metered: nothing to report.
    assert!(cost::drift(&[], &BTreeMap::new(), &config).is_empty());
}

#[test]
fn standby_and_drift_thresholds_come_from_the_environment_with_defaults() {
    let config = Config::from_lookup(|_| None).unwrap();
    assert_eq!(config.standby_alert_ms, HOUR);
    assert_eq!(config.drift_alert_ms, 30 * 60_000);
    assert_eq!(config.drift_total_alert_ms, 2 * HOUR);
    assert_eq!(config.meter_since_ms, None);
    let set = |pairs: &'static [(&'static str, &'static str)]| {
        Config::from_lookup(move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    };
    let config = set(&[
        ("ZUSE_CLOUD_COST_ALERT_STANDBY_MS", "600000"),
        ("ZUSE_CLOUD_COST_ALERT_DRIFT_MS", "120000"),
        ("ZUSE_CLOUD_COST_ALERT_DRIFT_TOTAL_MS", "3600000"),
        ("BOXD_BILLING_ENABLED", "true"),
        ("BOXD_BILLING_CUTOVER_AT", "2026-12-01T00:00:00Z"),
        ("BOXD_ADAPTER_ENABLED", "true"),
    ])
    .unwrap();
    assert_eq!(
        (
            config.standby_alert_ms,
            config.drift_alert_ms,
            config.drift_total_alert_ms
        ),
        (600_000, 120_000, HOUR)
    );
    assert_eq!(config.meter_since_ms, Some(1_796_083_200_000));
    assert!(set(&[("ZUSE_CLOUD_COST_ALERT_STANDBY_MS", "0")]).is_err());
    // Settlement off: no meter, so no drift comparison.
    assert_eq!(
        set(&[("BOXD_BILLING_CUTOVER_AT", "2026-12-01T00:00:00Z")])
            .unwrap()
            .meter_since_ms,
        None
    );
}

// ---- PostgreSQL ------------------------------------------------------------

#[derive(Default)]
struct Listing {
    machines: Mutex<Vec<ListedMachine>>,
    usage: Mutex<Vec<MachineUsage>>,
    slept: Mutex<Vec<String>>,
    deleted: Mutex<Vec<String>>,
}
impl Listing {
    fn set(&self, machines: Vec<ListedMachine>) {
        *self.machines.lock().unwrap() = machines;
    }
    fn slept(&self) -> Vec<String> {
        self.slept.lock().unwrap().clone()
    }
    fn deleted(&self) -> Vec<String> {
        self.deleted.lock().unwrap().clone()
    }
}
#[async_trait::async_trait]
impl Provider for Listing {
    fn id(&self) -> ProviderId {
        ProviderId::Boxd
    }
    async fn list_machines(&self) -> Result<Option<Vec<ListedMachine>>, ProviderError> {
        Ok(Some(self.machines.lock().unwrap().clone()))
    }
    async fn usage_report(
        &self,
        _: i64,
        _: i64,
    ) -> Result<Option<Vec<MachineUsage>>, ProviderError> {
        Ok(Some(self.usage.lock().unwrap().clone()))
    }
    async fn inspect(&self, id: &str) -> Result<Option<Machine>, ProviderError> {
        Ok(self
            .machines
            .lock()
            .unwrap()
            .iter()
            .find(|m| m.id == id)
            .map(|m| Machine {
                id: m.id.clone(),
                name: m.name.clone(),
                state: m.state.clone(),
                vcpu: None,
                memory_bytes: None,
            }))
    }
    async fn sleep(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.slept.lock().unwrap().push(id.into());
        for machine in self.machines.lock().unwrap().iter_mut() {
            if machine.id == id {
                machine.state = MachineState::Paused;
            }
        }
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Sleeping,
        })
    }
    async fn delete(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.deleted.lock().unwrap().push(id.into());
        self.machines.lock().unwrap().retain(|m| m.id != id);
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Deleted,
        })
    }
    async fn find_allocation(&self, _: &str) -> Result<Option<Machine>, ProviderError> {
        unreachable!()
    }
    async fn allocate(&self, _: &Allocation<'_>) -> Result<Machine, ProviderError> {
        unreachable!()
    }
    async fn resume(&self, _: &str, _: u32) -> Result<ProviderOperation, ProviderError> {
        unreachable!()
    }
    async fn operation(&self, _: &ProviderOperation) -> Result<OperationState, ProviderError> {
        unreachable!()
    }
    async fn execute(&self, _: &str, _: &str) -> Result<ExecResult, ProviderError> {
        unreachable!()
    }
    async fn upload(&self, _: &str, _: &str, _: &[u8]) -> Result<(), ProviderError> {
        unreachable!()
    }
}

/// Every migration of the release manifest (`infra/cloud/database.py`), in order.
fn release_migrations() -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = std::fs::read_to_string(root.join("../../infra/cloud/database.py")).unwrap();
    let start = manifest.find("FILES = (").unwrap();
    let end = start + manifest[start..].find(')').unwrap();
    manifest[start..end]
        .split('"')
        .filter(|item| item.ends_with(".sql"))
        .map(|name| std::fs::read_to_string(root.join("migrations").join(name)).unwrap())
        .collect()
}

async fn fixture() -> (PgPool, PgPool, String) {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("reconcile_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let scope = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .after_connect(move |connection, _| {
            let scope = scope.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={scope}"))
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for sql in release_migrations() {
        sqlx::raw_sql(&sql).execute(&pool).await.unwrap();
    }
    // Only workspace rows matter here; skip their project/build fixtures.
    sqlx::raw_sql("DO $$ DECLARE c record; BEGIN FOR c IN SELECT conname FROM pg_constraint WHERE conrelid='api_cloud_workspaces'::regclass AND contype='f' LOOP EXECUTE format('ALTER TABLE api_cloud_workspaces DROP CONSTRAINT %I', c.conname); END LOOP; END $$;")
        .execute(&pool)
        .await
        .unwrap();
    (admin, pool, schema)
}

fn control(pool: &PgPool) -> RuntimeControl {
    let signing = ed25519_dalek::SigningKey::from_bytes(&[71; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([71;32]),"x":URL_SAFE_NO_PAD.encode(signing.verifying_key().as_bytes())});
    RuntimeControl::from_pool(
        pool.clone(),
        crate::crypto::MasterKey::parse(&URL_SAFE_NO_PAD.encode([72; 32])).unwrap(),
        crate::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test")
            .unwrap(),
    )
}

/// A workspace whose current computer is `machine`.
#[allow(clippy::too_many_arguments)]
async fn workspace(
    pool: &PgPool,
    id: &str,
    machine: Option<&str>,
    state: &str,
    desired: &str,
    last_activity_at: i64,
    runtime: &str,
    config: Value,
) {
    sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,provider_sandbox_id,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,idempotency_key,next_action_at,created_at,updated_at,last_activity_at,runtime_state,request_config) VALUES($1,'user-1','p','b','boxd',$2,'c-'||$1,'s-'||$1,$1,'main',$3,$4,$3,'k-'||$1,0,0,$5,$5,$6,$7)")
        .bind(id).bind(machine).bind(state).bind(desired).bind(last_activity_at).bind(runtime).bind(config)
        .execute(pool).await.unwrap();
}

async fn schedule_due(pool: &PgPool, at: i64) {
    sqlx::query("UPDATE zuse_rust_provider_reconciliation_schedule SET next_run_at=$1")
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
}

async fn alerts(pool: &PgPool) -> Vec<(String, String, bool)> {
    sqlx::query_as("SELECT kind,subject,resolved_at IS NOT NULL FROM zuse_rust_operator_alerts ORDER BY kind,subject")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// A request configuration the lifecycle can quiesce (as idle sleep requires).
fn pausable(machine: &str) -> Value {
    use zuse_protocol::cloud_lifecycle::CAPABILITY;
    json!({
        "runtimeGeneration":1,"gatewayEpoch":1,"runtimeRpcProtocol":"zuse-rpc-v1",
        "commandDeliveryMode":zuse_protocol::cloud_task_commands::MODE,
        "rustCommandAdmissionVersion":2,"rustCommandMailboxEnabled":true,
        "runtimeBootstrapReceipt":{"workspaceId":"ws-stale","generation":1,"gatewayEpoch":1},
        "runtimeCredentialKeyThumbprint":"credential-key","runtimeSigningKeyThumbprint":"signing-key",
        "rustRuntimeStorage":{"storageIncarnationId":"retained-disk"},
        "rustLifecycleOperation":{"id":"older","action":"resume","phase":"ready"},
        "rustStorageEnrollment":{"phase":"committed","generation":1,"sourceSandboxId":machine,
            "storageIncarnationId":"retained-disk","credentialKeyThumbprint":"credential-key","signingKeyThumbprint":"signing-key",
            "capabilities":[CAPABILITY,"rust-session-commands-v1",zuse_protocol::cloud_task_commands::CAPABILITY]}
    })
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_pass_classifies_against_the_database_and_acts_only_when_safe() {
    let (admin, pool, schema) = fixture().await;
    let control = control(&pool);
    let provider = Arc::new(Listing::default());
    let mut registry = Registry::default();
    registry.insert(provider.clone()).unwrap();
    let stale = NOW - 10 * HOUR;

    // In use: awake, ready, active a minute ago.
    workspace(
        &pool,
        "ws-active",
        Some("vm-active"),
        "ready",
        "ready",
        NOW - 60_000,
        "online",
        json!({}),
    )
    .await;
    // Asleep in the database but awake at the provider.
    workspace(
        &pool,
        "ws-paused",
        Some("vm-paused"),
        "paused",
        "paused",
        stale,
        "offline",
        json!({"rustLifecycleOperation":{"id":"op","action":"pause","phase":"paused"}}),
    )
    .await;
    // Ready, quiet for ten hours, no lease: paused through the lifecycle.
    workspace(
        &pool,
        "ws-stale",
        Some("vm-stale"),
        "ready",
        "ready",
        stale,
        "online",
        pausable("vm-stale"),
    )
    .await;
    sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-stale','rust',1,0)")
        .execute(&pool)
        .await
        .unwrap();
    // Ready and quiet, but its runtime is offline: it cannot quiesce.
    workspace(
        &pool,
        "ws-offline",
        Some("vm-offline"),
        "ready",
        "ready",
        stale,
        "offline",
        json!({}),
    )
    .await;
    sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-offline','rust',1,0)")
        .execute(&pool)
        .await
        .unwrap();
    // A deleted workspace whose machine survived (the ledger remembers it).
    workspace(
        &pool,
        "ws-deleted",
        Some("vm-orphan"),
        "ready",
        "ready",
        stale,
        "online",
        json!({}),
    )
    .await;
    sqlx::query("UPDATE api_cloud_workspaces SET state='deleted',desired_state='deleted',provider_sandbox_id=NULL,deleted_at=1 WHERE workspace_id='ws-deleted'")
        .execute(&pool).await.unwrap();
    let ledger: Vec<(String,)> = sqlx::query_as(
        "SELECT workspace_id FROM zuse_rust_machine_ledger WHERE machine_key='id:vm-orphan'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        ledger,
        vec![("ws-deleted".to_owned(),)],
        "the trigger recorded the machine"
    );

    provider.set(vec![
        machine("vm-active", MachineState::Running),
        machine("vm-paused", MachineState::Running),
        machine("vm-stale", MachineState::Running),
        machine("vm-offline", MachineState::Running),
        machine("vm-orphan", MachineState::Running),
        // The other environment's machines, awake and asleep: never touched.
        machine("vm-foreign", MachineState::Running),
        machine("vm-foreign-asleep", MachineState::Paused),
    ]);

    // Dry run (the default): every verdict, no action, alerts recorded.
    let mut dry = config(Mode::DryRun);
    dry.confirm_ms = 0;
    schedule_due(&pool, 0).await;
    let summary = control
        .provider_reconciliation_once(&registry, &dry, NOW)
        .await
        .unwrap()
        .expect("due");
    assert_eq!(
        (
            summary.listed,
            summary.foreign,
            summary.expected,
            summary.should_sleep,
            summary.should_not_exist
        ),
        (7, 2, 1, 3, 1)
    );
    assert_eq!((summary.slept, summary.paused, summary.deleted), (0, 0, 0));
    assert!(provider.slept().is_empty() && provider.deleted().is_empty());
    let open = alerts(&pool).await;
    assert_eq!(
        open.iter()
            .filter(|(kind, _, _)| kind.starts_with("provider-machine:"))
            .count(),
        4,
        "{open:?}"
    );
    assert!(
        open.iter()
            .all(|(_, subject, _)| !subject.contains("foreign")),
        "a foreign machine is only watched until it has been awake long enough"
    );
    // Owned, awake and quiet for ten hours: the live cost alert.
    let mut quiet: Vec<_> = open
        .iter()
        .filter(|(kind, _, _)| kind == "cost:awake-quiet")
        .map(|(_, subject, _)| subject.as_str())
        .collect();
    quiet.sort();
    assert_eq!(
        quiet,
        vec!["boxd:vm-offline", "boxd:vm-paused", "boxd:vm-stale"]
    );
    assert_eq!(summary.quiet_awake, 3);
    // Not due again until the interval has passed.
    assert!(
        control
            .provider_reconciliation_once(&registry, &dry, NOW + 1000)
            .await
            .unwrap()
            .is_none()
    );

    // Acting mode, but inside the confirmation window: still nothing.
    let mut act = config(Mode::Sleep);
    act.confirm_ms = 10 * 60_000;
    schedule_due(&pool, 0).await;
    let summary = control
        .provider_reconciliation_once(&registry, &act, NOW + 60_000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary.slept + summary.paused, 0);
    assert!(provider.slept().is_empty());

    // Past the window: the asleep-in-database and orphan machines are slept,
    // the stale ready computer gets a lifecycle pause; the active, offline
    // and foreign machines are left alone.
    schedule_due(&pool, 0).await;
    let later = NOW + 11 * 60_000;
    let summary = control
        .provider_reconciliation_once(&registry, &act, later)
        .await
        .unwrap()
        .unwrap();
    let mut slept = provider.slept();
    slept.sort();
    assert_eq!(slept, vec!["vm-orphan", "vm-paused"]);
    assert_eq!(
        (summary.slept, summary.paused, summary.deleted),
        (2, 1, 0),
        "{:?}",
        summary.errors
    );
    let (state, desired, reason): (String, String, Option<String>) = sqlx::query_as("SELECT state,desired_state,request_config#>>'{rustLifecycleOperation,reason}' FROM api_cloud_workspaces WHERE workspace_id='ws-stale'")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(
        (state.as_str(), desired.as_str(), reason.as_deref()),
        ("pausing", "paused", Some("provider-reconciliation"))
    );
    let jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_rust_jobs WHERE resource_id='ws-stale' AND kind=$1",
    )
    .bind(crate::runtime::lifecycle::JOB_KIND)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(jobs, 1);
    let offline: (String, Option<String>) = sqlx::query_as("SELECT state,(SELECT last_action FROM zuse_rust_provider_machine_observations WHERE machine_id='vm-offline') FROM api_cloud_workspaces WHERE workspace_id='ws-offline'")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(
        offline,
        ("ready".to_owned(), Some("pause-unavailable".to_owned()))
    );

    // The orphan is asleep now; sleep mode never deletes, and delete mode
    // waits out the safety window counted from when it was first seen.
    let mut delete = config(Mode::SleepAndDelete);
    delete.confirm_ms = 0;
    schedule_due(&pool, 0).await;
    control
        .provider_reconciliation_once(&registry, &delete, NOW + HOUR)
        .await
        .unwrap();
    assert!(provider.deleted().is_empty(), "inside the safety window");
    schedule_due(&pool, 0).await;
    let summary = control
        .provider_reconciliation_once(&registry, &delete, NOW + delete.delete_after_ms + 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(provider.deleted(), vec!["vm-orphan"]);
    assert_eq!(summary.deleted, 1);
    // On the next pass, machines that agree again (or are gone) have their
    // alerts resolved.
    schedule_due(&pool, 0).await;
    control
        .provider_reconciliation_once(&registry, &delete, NOW + delete.delete_after_ms + 2)
        .await
        .unwrap();
    let open: Vec<_> = alerts(&pool)
        .await
        .into_iter()
        .filter(|(_, _, resolved)| !resolved)
        .collect();
    assert!(
        open.iter()
            .all(|(_, subject, _)| subject != "boxd:vm-paused" && subject != "boxd:vm-orphan"),
        "{open:?}"
    );
    assert!(
        provider
            .slept()
            .iter()
            .chain(provider.deleted().iter())
            .all(|id| !id.contains("foreign") && id != "vm-active" && id != "vm-offline")
    );

    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_resuming_computer_is_never_slept_and_off_does_nothing() {
    let (admin, pool, schema) = fixture().await;
    let control = control(&pool);
    let provider = Arc::new(Listing::default());
    let mut registry = Registry::default();
    registry.insert(provider.clone()).unwrap();
    workspace(
        &pool,
        "ws-paused",
        Some("vm-paused"),
        "paused",
        "paused",
        NOW - 10 * HOUR,
        "offline",
        json!({"rustLifecycleOperation":{"id":"op","action":"pause","phase":"paused"}}),
    )
    .await;
    provider.set(vec![machine("vm-paused", MachineState::Running)]);

    // Off: never claims, never lists, never acts.
    let off = config(Mode::Off);
    schedule_due(&pool, 0).await;
    assert!(
        control
            .provider_reconciliation_once(&registry, &off, NOW)
            .await
            .unwrap()
            .is_none()
    );
    assert!(alerts(&pool).await.is_empty());

    let mut act = config(Mode::Sleep);
    act.confirm_ms = 0;
    // Seen asleep-in-database once (dry run starts its window) ...
    let mut dry = config(Mode::DryRun);
    dry.confirm_ms = 0;
    schedule_due(&pool, 0).await;
    let summary = control
        .provider_reconciliation_once(&registry, &dry, NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary.should_sleep, 1);
    // ... then a resume begins: the computer is in transition and is never
    // slept, whatever the earlier verdict was.
    sqlx::query("UPDATE api_cloud_workspaces SET state='resuming',desired_state='ready',updated_at=$1 WHERE workspace_id='ws-paused'")
        .bind(NOW).execute(&pool).await.unwrap();
    schedule_due(&pool, 0).await;
    let summary = control
        .provider_reconciliation_once(&registry, &act, NOW + 60_000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary.expected, 1);
    assert!(
        provider.slept().is_empty(),
        "a resuming computer is never slept"
    );
    let open: Vec<_> = alerts(&pool)
        .await
        .into_iter()
        .filter(|(kind, _, resolved)| !resolved && kind.starts_with("provider-machine:"))
        .collect();
    assert!(open.is_empty(), "its alert resolved: {open:?}");

    // The worker's due time follows the schedule row only when enabled.
    assert_eq!(
        control.worker_due().await.unwrap().provider_reconciliation,
        None
    );
    control.enable_provider_reconciliation(true);
    let due = control.worker_due().await.unwrap().provider_reconciliation;
    // The cost check has never run, so it is due at once.
    assert_eq!(due, Some(0));

    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_standby_machine_of_an_asleep_computer_is_hibernated_when_enabled() {
    let (admin, pool, schema) = fixture().await;
    let control = control(&pool);
    let provider = Arc::new(Listing::default());
    let mut registry = Registry::default();
    registry.insert(provider.clone()).unwrap();
    workspace(
        &pool,
        "ws-standby",
        Some("vm-standby"),
        "paused",
        "paused",
        NOW - 10 * HOUR,
        "offline",
        json!({"rustLifecycleOperation":{"id":"op","action":"pause","phase":"paused"}}),
    )
    .await;
    provider.set(vec![machine("vm-standby", MachineState::Standby)]);

    // Production today: the flag is off and standby counts as asleep.
    let mut off = config(Mode::Sleep);
    off.confirm_ms = 0;
    schedule_due(&pool, 0).await;
    let summary = control
        .provider_reconciliation_once(&registry, &off, NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((summary.expected, summary.slept), (1, 0));
    assert!(provider.slept().is_empty());
    assert!(alerts(&pool).await.is_empty());

    // Enabled: the verdict must hold for the confirmation window first ...
    let mut on = config(Mode::Sleep);
    on.hibernate_standby = true;
    on.confirm_ms = 10 * 60_000;
    schedule_due(&pool, 0).await;
    let summary = control
        .provider_reconciliation_once(&registry, &on, NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((summary.should_sleep, summary.deferred), (1, 1));
    assert!(provider.slept().is_empty());
    // ... then the provider sleep hibernates it, and the alert resolves.
    schedule_due(&pool, 0).await;
    let summary = control
        .provider_reconciliation_once(&registry, &on, NOW + on.confirm_ms)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary.slept, 1, "{summary:?}");
    assert_eq!(provider.slept(), vec!["vm-standby".to_owned()]);
    schedule_due(&pool, 0).await;
    let summary = control
        .provider_reconciliation_once(&registry, &on, NOW + 2 * on.confirm_ms)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((summary.expected, summary.slept), (1, 0));
    let open: Vec<_> = alerts(&pool)
        .await
        .into_iter()
        .filter(|(_, _, resolved)| !resolved)
        .collect();
    assert!(open.is_empty(), "{open:?}");

    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn the_cost_check_alerts_on_standby_and_on_drift_from_our_meter() {
    let (admin, pool, schema) = fixture().await;
    let control = control(&pool);
    let provider = Arc::new(Listing::default());
    let mut registry = Registry::default();
    registry.insert(provider.clone()).unwrap();
    for (ws, vm) in [
        ("ws-a", "vm-a"),
        ("ws-b", "vm-b"),
        ("ws-c", "vm-c"),
        ("ws-d", "vm-d"),
    ] {
        workspace(
            &pool,
            ws,
            Some(vm),
            "paused",
            "paused",
            NOW - HOUR,
            "offline",
            json!({}),
        )
        .await;
    }
    let usage = |machine: &str, running: u64, standby: u64| MachineUsage {
        machine_id: machine.into(),
        running_seconds: running,
        standby_seconds: standby,
        cost_micros: 1,
    };
    // The fake reports the same rows for every window, the meter day included.
    *provider.usage.lock().unwrap() = vec![
        usage("vm-a", 3 * 3600, 0),
        usage("vm-b", 2 * 3600, 0),
        usage("vm-c", 0, 5 * 3600),
        usage("vm-d", 4 * 3600, 0),
        // Someone else's machine in a shared account: never ours to meter.
        usage("vm-foreign", 10 * 3600, 10 * 3600),
    ];
    let (start, _) = cost::report_day(NOW);
    let (from, to) = (start - 86_400_000, start);
    // Our meter for the day before: vm-a metered 3 h (an operator credit
    // lowered its bill to 1 h, which is not drift), vm-d settled on
    // original terms (no machine time), vm-b never metered.
    for (entry, ws, vm, machine_time) in [
        (
            "e-a",
            "ws-a",
            "vm-a",
            Some(json!({"awakeMs":HOUR,"correction":{"originalAwakeMs":3 * HOUR}})),
        ),
        ("e-d", "ws-d", "vm-d", None),
    ] {
        sqlx::query("INSERT INTO api_provider_usage_events(provider,event_id,type,provider_resource_id,payload,received_at,expires_at) VALUES('boxd',$1,'boxd.usage.window',$2,'{}',0,$3)")
            .bind(format!("window-{entry}")).bind(vm).bind(NOW + 86_400_000).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO api_cloud_billing_usage(entry_id,period_id,account_id,resource_kind,resource_id,provider,provider_event_id,provider_execution_id,started_at,ended_at,vcpu_count,memory_mib,provider_cost_micros,status,created_at) VALUES($1,'period','user-1','workspace',$2,'boxd',$3,$3,$4,$5,4,16384,1,'confirmed',0)")
            .bind(entry).bind(ws).bind(format!("window-{entry}")).bind(from).bind(to).execute(&pool).await.unwrap();
        if let Some(metadata) = machine_time {
            sqlx::query("INSERT INTO api_cloud_billing_ledger(entry_id,period_id,account_id,kind,amount_micros,source_id,metadata,occurred_at,created_at) VALUES($1,'period','user-1','machine-time',1,$2,$3,$4,0)")
                .bind(format!("ledger:machine-time:{entry}")).bind(entry).bind(metadata).bind(to).execute(&pool).await.unwrap();
        }
    }
    let label = |at: i64| {
        chrono::DateTime::from_timestamp_millis(at)
            .unwrap()
            .format("%Y-%m-%d")
            .to_string()
    };
    let (today, meter_day) = (label(start), label(from));

    // Without a meter (settlement off): standby is still flagged, drift not.
    let mut config = config(Mode::Sleep);
    schedule_due(&pool, 0).await;
    let report = control
        .cost_anomalies_once(&registry, &config, NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((report.machines, report.findings), (4, 1), "{report:?}");
    assert_eq!(
        alerts(&pool).await,
        vec![(
            "cost:standby".to_owned(),
            format!("boxd:vm-c:{today}"),
            false
        )]
    );

    // With the meter: vm-b ran 2 h unmetered, and the day's total is off by
    // 2 h (vm-a, vm-b, vm-c compared; vm-d left out).
    config.meter_since_ms = Some(0);
    config.drift_total_alert_ms = HOUR;
    schedule_due(&pool, 0).await;
    let report = control
        .cost_anomalies_once(&registry, &config, NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(report.findings, 3, "{report:?}");
    assert!(report.errors.is_empty(), "{report:?}");
    assert_eq!(
        alerts(&pool).await,
        vec![
            (
                "cost:meter-drift".to_owned(),
                format!("boxd:vm-b:{meter_day}"),
                false
            ),
            (
                "cost:meter-drift-total".to_owned(),
                format!("boxd:{meter_day}"),
                false
            ),
            (
                "cost:standby".to_owned(),
                format!("boxd:vm-c:{today}"),
                false
            ),
        ]
    );
    let details: Value = sqlx::query_scalar(
        "SELECT details FROM zuse_rust_operator_alerts WHERE kind='cost:meter-drift-total'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (
            &details["providerSeconds"],
            &details["meteredSeconds"],
            &details["machines"]
        ),
        (&json!(5 * 3600), &json!(3 * 3600), &json!(3))
    );

    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

/// Nobody saw the provider account fill up on 2026-12-27 until new computers
/// were refused. Machines of every environment count, and the alert closes
/// once there is room again.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_nearly_full_provider_account_is_flagged_until_there_is_room() {
    let (admin, pool, schema) = fixture().await;
    let control = control(&pool);
    let provider = Arc::new(Listing::default());
    let mut registry = Registry::default();
    registry.insert(provider.clone()).unwrap();
    let mut config = config(Mode::Sleep);
    config.machine_limit = 4;
    let kind = "cost:machines-near-limit".to_owned();
    for (held, expected) in [
        (2, vec![]),
        (3, vec![(kind.clone(), "boxd".to_owned(), false)]),
        (2, vec![(kind.clone(), "boxd".to_owned(), true)]),
    ] {
        provider.set(
            (0..held)
                .map(|n| machine(&format!("other-{n}"), MachineState::Paused))
                .collect(),
        );
        schedule_due(&pool, 0).await;
        control
            .provider_reconciliation_once(&registry, &config, NOW)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(alerts(&pool).await, expected, "{held} held");
    }
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

/// A customer who paid and never got to a chat is flagged after a day, and no
/// longer once a chat exists.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_customer_with_a_plan_and_no_chat_is_flagged_until_they_start_one() {
    const DAY: i64 = 24 * HOUR;
    let (admin, pool, schema) = fixture().await;
    let control = control(&pool);
    let registry = Registry::default();
    for (account, status, since) in [
        ("user-1", "active", 3 * DAY),
        ("user-today", "active", HOUR),
        ("user-gone", "canceled", 3 * DAY),
    ] {
        sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,status,period_start,period_end,included_provider_cost_micros,markup_basis_points,overage_cap_micros,provider_subscription_id,base_price_micros,price_catalog_version,created_at,updated_at) VALUES('period-'||$1,$1,$2,$3,$4,100000,500,50000,'subscription-'||$1,0,'test',0,0)")
            .bind(account).bind(status).bind(NOW - since).bind(NOW + 20 * DAY).execute(&pool).await.unwrap();
    }
    let check = async || {
        schedule_due(&pool, 0).await;
        control
            .cost_anomalies_once(&registry, &config(Mode::Sleep), NOW)
            .await
            .unwrap()
            .unwrap();
        alerts(&pool).await
    };
    let flagged = |closed| vec![("customer:no-chat".to_owned(), "user-1".to_owned(), closed)];
    assert_eq!(check().await, flagged(false));
    workspace(
        &pool,
        "ws-1",
        None,
        "paused",
        "paused",
        NOW,
        "offline",
        json!({}),
    )
    .await;
    assert_eq!(check().await, flagged(true));
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

/// REGRESSION (2026-12-02, #512): five production and four staging archived
/// computers ran for one to three weeks because their archive backup gave up
/// (job failed) while its recovery row stayed `uploading`. facts.sql counted
/// that row as a backup in flight forever, so the pass classed the machine
/// `expected` and never slept it. A backup only keeps an archived machine
/// awake while its job is still pending or running.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_archived_computer_whose_backup_gave_up_is_slept() {
    let (admin, pool, schema) = fixture().await;
    let control = control(&pool);
    let provider = Arc::new(Listing::default());
    let mut registry = Registry::default();
    registry.insert(provider.clone()).unwrap();
    let archived = json!({"rustLifecycleOperation":{"id":"op","action":"pause","phase":"paused"}});
    for (id, machine_id, job_state) in [
        ("ws-gave-up", "vm-gave-up", "failed"),
        ("ws-backing-up", "vm-backing-up", "running"),
    ] {
        workspace(
            &pool,
            id,
            Some(machine_id),
            "archived",
            "archived",
            NOW - 30 * HOUR,
            "offline",
            archived.clone(),
        )
        .await;
        let operation = format!("archive-{id}");
        sqlx::query("INSERT INTO zuse_rust_recovery_operations(operation_id,workspace_id,generation,source_machine_id,storage_incarnation_id,binding,phase,expires_at,created_at,updated_at) VALUES($1,$2,1,$3,'retained-disk','{}'::jsonb,'uploading',9999999999999,$4,$4)")
            .bind(&operation).bind(id).bind(machine_id).bind(NOW - 60_000)
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_jobs(job_id,idempotency_key,kind,resource_id,resource_generation,payload,state,due_at,attempts,max_attempts,created_at,updated_at) VALUES($1,$1,$2,$3,1,$4,$5,$6,12,12,$6,$6)")
            .bind(format!("job-{id}"))
            .bind(crate::runtime::recovery::JOB_KIND)
            .bind(id)
            .bind(json!({"operationId":operation}))
            .bind(job_state)
            .bind(NOW - 60_000)
            .execute(&pool)
            .await
            .unwrap();
    }
    provider.set(vec![
        machine("vm-gave-up", MachineState::Running),
        machine("vm-backing-up", MachineState::Running),
    ]);
    let mut act = config(Mode::Sleep);
    act.confirm_ms = 0;

    // The backup that gave up no longer holds its machine; the live one does.
    schedule_due(&pool, 0).await;
    let summary = control
        .provider_reconciliation_once(&registry, &act, NOW)
        .await
        .unwrap()
        .expect("due");
    assert_eq!(
        (summary.expected, summary.should_sleep, summary.slept),
        (1, 1, 1),
        "{:?}",
        summary.errors
    );
    assert_eq!(provider.slept(), vec!["vm-gave-up"]);

    // Once the live backup's job gives up too, its machine sleeps as well.
    sqlx::query("UPDATE zuse_rust_jobs SET state='failed' WHERE resource_id='ws-backing-up'")
        .execute(&pool)
        .await
        .unwrap();
    schedule_due(&pool, 0).await;
    control
        .provider_reconciliation_once(&registry, &act, NOW + 60_000)
        .await
        .unwrap()
        .expect("due");
    let mut slept = provider.slept();
    slept.sort();
    assert_eq!(slept, vec!["vm-backing-up", "vm-gave-up"]);

    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}
