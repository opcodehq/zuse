//! The durable worker against PostgreSQL and the Boxd phases over the
//! in-memory provider: save → debounce → build → ready; failure keeps the
//! ready image; lost replies reconcile; a newer recipe supersedes a waiting one.
use super::boxd::BoxdUserImages;
use super::tests::FakeHost;
use super::worker::*;
use super::*;
use serde_json::json;
use sqlx::PgPool;
use std::{collections::BTreeMap, sync::Arc};
use zuse_protocol::cloud_computers::SaveMachine;

pub(crate) fn release_manifest(release: &str, artifact: &str) -> Value {
    json!({
        "provider":"boxd","releaseId":release,"artifactId":artifact,"architecture":"x86_64",
        "certificationReportSha256":"a".repeat(64),
        "initialRuntimeBootstrap":{"version":1,"mode":"stopped-memory-snapshot-v1","runtimeSha256":"a".repeat(64),"supervisorSha256":"b".repeat(64),"serviceSha256":"c".repeat(64),"manifestSha256":"d".repeat(64),"helperSha256":"e".repeat(64)},
        "capabilities":{"id":"boxd","configured":true,"managedBaseReady":true,"preservesDisk":true,"preservesMemory":true,"supportsSnapshots":true,"supportsDocker":true,"unavailableReason":null,"sizes":[{"id":"default","label":"Standard","vcpus":2,"memoryMib":2048,"diskGib":20}]},
        "harnesses":[{"agent":"codex","version":"fixture-1","sha256":"b".repeat(64),"catalog":{"id":"codex","name":"Codex","defaultModel":"fixture","models":[{"id":"fixture","label":"Fixture"}]}}],
        "manifest":{"managedBase":true,"rustRuntimeSupervisorVersion":1,"version":1,"buildId":release,"templateVersion":"fixture","configurationDigest":"fixture","planDigest":"c".repeat(64),"runtimeRpcProtocol":"zuse-rpc-v1","rustRuntimeStorageFormat":zuse_protocol::cloud::RUST_RUNTIME_STORAGE_FORMAT,"rustSessionCommandVersion":1,"credentialsRemoved":true,"repositories":[],"rustRepositoryFetchVersion":1,"rustEnvironmentRecipeVersion":1,"rustLaunchModelConfigVersion":1,"rustLaunchAssetsVersion":1}
    })
}

pub(crate) struct Database {
    pub admin: PgPool,
    pub pool: PgPool,
    pub schema: String,
}
impl Database {
    pub async fn new(prefix: &str) -> Self {
        let url =
            std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
        let parsed = reqwest::Url::parse(&url).unwrap();
        assert!(matches!(
            parsed.host_str(),
            Some("127.0.0.1" | "localhost" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("{prefix}_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let name = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(6)
            .after_connect(move |c, _| {
                let name = name.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={name}"))
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        for script in [
            include_str!("../../../tests/fixtures/legacy-catalog.sql"),
            include_str!("../../../tests/fixtures/projects.sql"),
            include_str!("../../../migrations/0009_computers.sql"),
            include_str!("../../../migrations/0089_member_agent_connections.sql"),
            "ALTER TABLE cloud_managed_bases ADD COLUMN runtime_manifest jsonb",
            include_str!("../../../migrations/0023_managed_base_admission_lock.sql"),
            include_str!("../../../migrations/0031_machine_images.sql"),
            MIGRATION,
            // Applying it twice is a no-op.
            MIGRATION,
            REPOSITORIES_MIGRATION,
            REPOSITORIES_MIGRATION,
            "CREATE TABLE api_cloud_billing_periods(period_id text PRIMARY KEY,account_id text,status text,currency text,period_start bigint,period_end bigint,included_provider_cost_micros bigint,markup_basis_points bigint,overage_cap_micros bigint); CREATE TABLE api_cloud_billing_ledger(period_id text,kind text,amount_micros bigint); CREATE TABLE api_cloud_billing_reservations(period_id text,provider_cost_micros bigint,expires_at bigint); INSERT INTO api_cloud_billing_periods VALUES('period','user-alice','manual','USD',0,9999999999999,0,0,0);",
        ] {
            sqlx::raw_sql(script).execute(&pool).await.unwrap();
        }
        Self {
            admin,
            pool,
            schema,
        }
    }
    pub async fn base(&self, release: &str, artifact: &str, created: i64) {
        sqlx::query("INSERT INTO cloud_managed_bases(provider,release_id,artifact_id,architecture,capabilities,state,created_at,runtime_manifest) VALUES('boxd',$1,$2,'x86_64',$3,'verified',$4,$5)")
            .bind(release).bind(artifact).bind(release_manifest(release, artifact)["capabilities"].clone()).bind(created).bind(release_manifest(release, artifact))
            .execute(&self.pool).await.unwrap();
    }
    pub async fn drop(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
        self.admin.close().await;
    }
}

pub(crate) async fn save(pool: &PgPool, owner: &str, expected: i64, script: &str, now: i64) {
    crate::computers::ComputerControl::from_pool(pool.clone(), vec![owner.into()])
        .save_machine_as(
            owner,
            owner,
            None,
            SaveMachine {
                expected_revision: expected,
                recipe: MachineRecipe {
                    setup_script: script.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            now,
        )
        .await
        .unwrap();
}

pub(crate) fn control(pool: &PgPool, host: &FakeHost) -> UserImageControl {
    let control = UserImageControl::from_pool(pool.clone());
    let mut backends: BTreeMap<ProviderId, Arc<dyn UserImageBackend>> = BTreeMap::new();
    backends.insert(
        ProviderId::Boxd,
        Arc::new(BoxdUserImages::new(Arc::new(host.clone()))),
    );
    control.install(backends).unwrap();
    control
}

pub(crate) async fn run(control: &UserImageControl, mut now: i64, rounds: usize) -> i64 {
    for _ in 0..rounds {
        // Each tick may defer by a few seconds; time moves on like the worker loop.
        control.work_once(now).await.unwrap();
        now += 11_000;
    }
    now
}

async fn images(pool: &PgPool) -> Vec<Value> {
    sqlx::query_scalar(
        "SELECT to_jsonb(i) FROM cloud_machine_images i WHERE provider='boxd' ORDER BY created_at,image_id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn saved_setup_script_builds_one_verified_image_and_failures_keep_it() {
    let db = Database::new("uimg").await;
    let pool = db.pool.clone();
    db.base("base-v1", "base-snapshot", 1).await;
    let host = FakeHost::new();
    let control = control(&pool, &host);
    // Instructions-only machine: nothing to build.
    crate::computers::ComputerControl::from_pool(pool.clone(), vec!["user-alice".into()])
        .save_machine_as(
            "user-alice",
            "user-alice",
            None,
            SaveMachine {
                expected_revision: 0,
                recipe: MachineRecipe {
                    instructions: "Prefer pnpm".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            1_000,
        )
        .await
        .unwrap();
    assert!(images(&pool).await.is_empty());
    // Two quick saves queue one build of the newest script, after the debounce.
    save(&pool, "user-alice", 1, "npm i -g pnpm", 2_000).await;
    save(&pool, "user-alice", 2, "npm i -g pnpm yarn", 3_000).await;
    let queued = images(&pool).await;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["state"], "queued");
    assert_eq!(queued[0]["recipe_revision"], 3);
    assert_eq!(queued[0]["next_attempt_at"], 3_000 + SAVE_DEBOUNCE_MS);
    // Alice has no computer on another provider, so only the default one
    // gets an image line.
    let others: Vec<String> =
        sqlx::query_scalar("SELECT provider FROM cloud_machine_images WHERE provider<>'boxd'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(others.is_empty(), "{others:?}");
    assert!(!control.work_once(4_000).await.unwrap(), "debounced");
    let now = run(&control, 3_000 + SAVE_DEBOUNCE_MS, 40).await;
    let built = images(&pool).await;
    assert_eq!(built[0]["state"], "ready", "{built:?}");
    assert_eq!(built[0]["base_release_id"], "base-v1");
    assert_eq!(built[0]["base_artifact_version"], "3");
    assert!(
        built[0]["artifact_id"]
            .as_str()
            .unwrap()
            .starts_with("snap-")
    );
    assert!(built[0]["built_at"].as_i64().unwrap() > 0);
    assert_eq!(built[0]["plan"]["setupScript"], "npm i -g pnpm yarn");
    {
        let state = host.0.lock().unwrap();
        assert_eq!(
            (state.creates, state.setup_launches, state.captures),
            (2, 1, 1)
        );
        assert!(state.machines.is_empty());
    }
    let ready_artifact = built[0]["artifact_id"].clone();

    // A failing script: the build fails with its log, cleanup removes its
    // machines and snapshot, and the earlier ready image stays ready.
    {
        let mut state = host.0.lock().unwrap();
        state.guest.setup_exit = 1;
        state.guest.setup_log =
            "E: Unable to locate package nope\nTOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123\n".into();
        state.setup_launches = 0;
        state.setup_polls = 0;
    }
    save(&pool, "user-alice", 3, "apt-get install -y nope", now).await;
    let now = run(&control, now + SAVE_DEBOUNCE_MS, 30).await;
    let all = images(&pool).await;
    assert_eq!(all.len(), 2);
    assert_eq!(all[0]["state"], "ready");
    assert_eq!(all[0]["artifact_id"], ready_artifact);
    assert_eq!(all[1]["state"], "failed", "{all:?}");
    assert_eq!(all[1]["error_code"], "user_image_setup_failed");
    let log = all[1]["log_excerpt"].as_str().unwrap();
    assert!(log.contains("Unable to locate package nope"));
    assert!(!log.contains("ghp_"));
    {
        let state = host.0.lock().unwrap();
        assert!(state.machines.is_empty());
        assert_eq!(state.snapshots.len(), 2, "base and the ready image only");
    }

    // Re-saving the identical script as the ready image is superseded, not rebuilt.
    host.0.lock().unwrap().guest.setup_exit = 0;
    save(&pool, "user-alice", 4, "npm i -g pnpm yarn", now).await;
    run(&control, now + SAVE_DEBOUNCE_MS, 4).await;
    let all = images(&pool).await;
    assert_eq!(all[2]["state"], "superseded");
    assert_eq!(all[2]["identity_key"], all[0]["identity_key"]);
    db.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn setup_network_failures_rebuild_within_minutes_up_to_a_cap() {
    let db = Database::new("uimg_net").await;
    let pool = db.pool.clone();
    db.base("base-v1", "base-snapshot", 1).await;
    let host = FakeHost::new();
    let control = control(&pool, &host);
    {
        let mut state = host.0.lock().unwrap();
        state.guest.setup_exit = 100;
        state.guest.setup_log =
            "Err:1 http://deb.debian.org/debian bookworm InRelease\n  Temporary failure resolving 'deb.debian.org'\nE: Failed to fetch\n".into();
    }
    save(&pool, "user-alice", 0, "apt-get update", 1_000).await;
    let mut now = 1_000 + SAVE_DEBOUNCE_MS;
    let mut all = Vec::new();
    for _ in 0..30 {
        now = run(&control, now, 1).await;
        all = images(&pool).await;
        if all.len() > 1 {
            break;
        }
    }
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(
        (all[0]["state"].as_str(), all[0]["error_code"].as_str()),
        (Some("failed"), Some(SETUP_NETWORK))
    );
    // A fresh build waits a short backoff from the failure, not an hour.
    assert_eq!(all[1]["state"], "queued");
    assert_eq!(all[1]["reason"], "recipe");
    assert_eq!(
        all[1]["next_attempt_at"].as_i64().unwrap(),
        all[0]["updated_at"].as_i64().unwrap() + NETWORK_RETRY_MS
    );
    {
        let state = host.0.lock().unwrap();
        assert!(state.machines.is_empty(), "the failed builder is gone");
    }

    // Two quick rebuilds, then it stops: the hourly pass takes over.
    let now = run(&control, now, 120).await;
    let all = images(&pool).await;
    let failed: Vec<_> = all
        .iter()
        .filter(|i| i["state"] == "failed" && i["error_code"] == SETUP_NETWORK)
        .collect();
    assert_eq!(failed.len() as i64, 1 + NETWORK_RETRIES, "{all:?}");
    assert!(all.iter().all(|i| i["state"] == "failed"), "{all:?}");
    assert_eq!(host.0.lock().unwrap().creates, 3, "one builder per attempt");
    // Each rebuild is queued as its predecessor fails; the second waits twice as long.
    for (earlier, later, wait) in [(0, 1, NETWORK_RETRY_MS), (1, 2, 2 * NETWORK_RETRY_MS)] {
        let failed_at = all[earlier]["updated_at"].as_i64().unwrap();
        assert_eq!(all[later]["created_at"].as_i64().unwrap(), failed_at);
        assert!(all[later]["started_at"].as_i64().unwrap() >= failed_at + wait);
    }

    // A blip that clears: the quick rebuild publishes the image.
    host.0.lock().unwrap().guest.setup_log =
        "curl: (7) Failed to connect to sh.rustup.rs port 443: Network is unreachable\n".into();
    save(
        &pool,
        "user-alice",
        1,
        "curl -fsSL https://sh.rustup.rs | sh",
        now,
    )
    .await;
    let mut now = run(&control, now + SAVE_DEBOUNCE_MS, 1).await;
    for _ in 0..40 {
        now = run(&control, now, 1).await;
        let queued: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM cloud_machine_images WHERE state='queued')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        if queued {
            break;
        }
    }
    host.0.lock().unwrap().guest.setup_exit = 0;
    run(&control, now, 60).await;
    let all = images(&pool).await;
    let last = all.last().unwrap();
    assert_eq!(last["state"], "ready", "{all:?}");
    assert_eq!(
        last["plan"]["setupScript"],
        "curl -fsSL https://sh.rustup.rs | sh"
    );
    db.drop().await;
}

fn workspace_access(role: &str, user: &str) -> crate::access::Access {
    crate::access::Access {
        actor: crate::auth::Principal {
            account_id: user.into(),
        },
        scope: crate::access::Scope::Organization {
            organization_id: "team".into(),
        },
        owner_id: "organization:team".into(),
        membership: Some(crate::auth::Membership {
            id: format!("membership-{user}"),
            user_id: user.into(),
            organization_id: "team".into(),
            status: "active".into(),
            role: crate::auth::MembershipRole { slug: role.into() },
        }),
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn workspace_recipe_editors_versions_rollback_and_personal_delivery() {
    use zuse_protocol::cloud_computers::{MachineScope, MachineSkill};
    let db = Database::new("ws_machine").await;
    sqlx::raw_sql(include_str!(
        "../../../migrations/0077_workspace_environment.sql"
    ))
    .execute(&db.pool)
    .await
    .unwrap();
    let owner = "organization:team";
    let control = crate::computers::ComputerControl::from_pool(db.pool.clone(), vec![owner.into()]);
    let recipe = |instructions: &str| MachineRecipe {
        instructions: instructions.into(),
        skills: vec![MachineSkill {
            name: "review".into(),
            content: "workspace review".into(),
        }],
        ..Default::default()
    };
    let save = |expected, recipe| SaveMachine {
        expected_revision: expected,
        recipe,
        ..Default::default()
    };
    // Members and billing roles cannot change the shared recipe.
    for role in ["member", "billing"] {
        assert_eq!(
            control
                .save_machine_scoped(&workspace_access(role, "chen"), save(0, recipe("x")), 1)
                .await
                .unwrap_err()
                .code,
            "workspace_environment_editor_required"
        );
    }
    let developer = workspace_access("developer", "dana");
    control
        .save_machine_scoped(&developer, save(0, recipe("Use pnpm.")), 10)
        .await
        .unwrap();
    control
        .save_machine_scoped(
            &workspace_access("admin", "bruno"),
            save(1, recipe("Use npm.")),
            20,
        )
        .await
        .unwrap();
    // Rollback saves version 1 again as version 3.
    let restored = control
        .save_machine_scoped(
            &developer,
            SaveMachine {
                expected_revision: 2,
                recipe: MachineRecipe::default(),
                restore_revision: Some(1),
                ..Default::default()
            },
            30,
        )
        .await
        .unwrap();
    assert_eq!(restored.revision, 3);
    assert_eq!(restored.recipe.instructions, "Use pnpm.");
    let (actor, metadata): (String, Value) = sqlx::query_as(
        "SELECT actor_id,actor FROM cloud_machine_versions WHERE owner_id=$1 AND revision=3",
    )
    .bind(owner)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(actor, "dana");
    assert_eq!(metadata["restoredFrom"], 1);
    // A revision that doesn't exist yet can't be restored.
    assert!(
        control
            .save_machine_scoped(
                &developer,
                SaveMachine {
                    expected_revision: 3,
                    recipe: MachineRecipe::default(),
                    restore_revision: Some(3),
                    ..Default::default()
                },
                40,
            )
            .await
            .is_err()
    );
    // Any member keeps personal skills and instructions; no setup scripts.
    let member = workspace_access("member", "chen");
    assert!(
        control
            .save_machine_scoped(
                &member,
                SaveMachine {
                    expected_revision: 0,
                    recipe: MachineRecipe {
                        setup_script: "apt-get install jq".into(),
                        ..Default::default()
                    },
                    scope: MachineScope::Personal,
                    ..Default::default()
                },
                50,
            )
            .await
            .is_err()
    );
    control
        .save_machine_scoped(
            &member,
            SaveMachine {
                expected_revision: 0,
                recipe: MachineRecipe {
                    instructions: "Answer briefly.".into(),
                    skills: vec![MachineSkill {
                        name: "review".into(),
                        content: "my review".into(),
                    }],
                    ..Default::default()
                },
                scope: MachineScope::Personal,
                ..Default::default()
            },
            60,
        )
        .await
        .unwrap();
    let mut connection = db.pool.acquire().await.unwrap();
    // Chen's chats get the workspace recipe with Chen's settings on top.
    let chen = crate::computers::machine::delivery(&mut connection, owner, Some("membership-chen"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(chen.revision, 3);
    assert!(chen.instructions.starts_with("Use pnpm."));
    assert!(chen.instructions.contains("Answer briefly."));
    assert_eq!(chen.skills.len(), 1);
    assert_eq!(chen.skills[0].content, "my review");
    // Someone else's chats never get them.
    let dana = crate::computers::machine::delivery(&mut connection, owner, Some("membership-dana"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(dana.instructions, "Use pnpm.");
    assert_eq!(dana.skills[0].content, "workspace review");
    // "New chats start": private until an owner or admin picks shared-read.
    assert!(
        !crate::runtime::creation::new_chats_shared(&mut connection, "team")
            .await
            .unwrap()
    );
    sqlx::query("INSERT INTO zuse_workspace_settings(organization_id,revision,new_chat_sharing,updated_by,updated_at) VALUES('team',1,'workspace-view','alice',1)")
        .execute(&mut *connection)
        .await
        .unwrap();
    assert!(
        crate::runtime::creation::new_chats_shared(&mut connection, "team")
            .await
            .unwrap()
    );
    assert!(
        !crate::runtime::creation::new_chats_shared(&mut connection, "other")
            .await
            .unwrap()
    );
    drop(connection);
    db.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_unchanged_base_computer_is_answered_from_memory() {
    let db = Database::new("uimg_held").await;
    let access = workspace_access("developer", "dana");
    let owner = access.owner_id.clone();
    let store = crate::store::Store::from_pool(db.pool.clone());
    let held = || store.machines.get(&owner);
    save(&db.pool, &owner, 0, "echo one", 10).await;
    assert_eq!(store.machine_for(&access).await.unwrap().revision, 1);
    let first = held().expect("held after the first read");
    store.machine_for(&access).await.unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &held().unwrap()));
    // Whoever reads it sees which versions are theirs.
    let saver = workspace_access("developer", &owner);
    assert!(store.machine_for(&saver).await.unwrap().history[0].by_you);
    assert!(!store.machine_for(&access).await.unwrap().history[0].by_you);
    // A new version, and a build that moved without one.
    save(&db.pool, &owner, 1, "echo two", 20).await;
    let second = store.machine_for(&access).await.unwrap();
    assert_eq!((second.revision, second.history.len()), (2, 2));
    let images = sqlx::query("UPDATE cloud_machine_images SET state='failed',error_code='broken',identity_key=recipe_digest WHERE owner_id=$1 AND state='queued'")
        .bind(&owner)
        .execute(&db.pool)
        .await
        .unwrap()
        .rows_affected();
    let third = store.machine_for(&access).await.unwrap();
    assert_eq!(images, 1);
    assert_eq!(third.image_error.as_deref(), Some("broken"));
    db.drop().await;
}
