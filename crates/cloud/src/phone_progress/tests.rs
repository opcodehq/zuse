//! The service and its worker on a real database, with phones that record
//! what reaches them.
use super::*;
use crate::auth::{Identity, Membership, Principal};
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use plan::{Push, Step};
use sqlx::postgres::PgPoolOptions;
use std::{collections::VecDeque, sync::Mutex};
use tower::ServiceExt;
use zuse_protocol::{
    TodoItem, TodoStatus,
    phone_progress::{
        CloudRuns, NamedRun,
        ProgressState::{self, *},
    },
};

/// Who asks is the token itself.
struct Anyone;
#[async_trait::async_trait]
impl Identity for Anyone {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        Ok(Principal {
            account_id: token.into(),
        })
    }
    async fn membership(&self, _: &str, _: &str) -> Result<Membership, ApiError> {
        Err(ApiError::forbidden("membership_revoked"))
    }
}

#[derive(Default)]
struct Recorder {
    told: Mutex<Vec<(String, Push)>>,
    /// What happens to the next pushes; they arrive once it is empty.
    next: Mutex<VecDeque<Delivered>>,
}
#[async_trait::async_trait]
impl Carrier for Recorder {
    async fn deliver(&self, phone: &Phone, push: &Push, _: i64) -> Delivered {
        let told = (phone.push_token.clone(), push.clone());
        self.told.lock().unwrap().push(told);
        self.next.lock().unwrap().pop_front().unwrap_or_default()
    }
}

struct Fixture {
    admin: PgPool,
    schema: String,
    service: PhoneProgress,
    phones: Arc<Recorder>,
}

impl Fixture {
    async fn new() -> Self {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
            .expect("explicit localhost PostgreSQL URL required");
        let host = reqwest::Url::parse(&url).unwrap();
        assert!(matches!(host.host_str(), Some("127.0.0.1" | "localhost")));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("phone_progress_{}", uuid::Uuid::new_v4().simple());
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let search = format!("SET search_path TO {schema}");
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |connection, _| {
                let search = search.clone();
                Box::pin(async move {
                    sqlx::query(&search).execute(connection).await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        let (notify, _) = include_str!("../../migrations/0043_work_wakeups.sql")
            .split_once("CREATE TRIGGER")
            .unwrap();
        for sql in [
            include_str!("../../migrations/0000_application.sql"),
            include_str!("../../migrations/0001_control_plane.sql"),
            include_str!("../../migrations/0003_command_mailbox.sql"),
            include_str!("../../migrations/0004_allocations.sql"),
            include_str!("../../migrations/0005_lifecycle.sql"),
            include_str!("../../migrations/0008_launch_assets.sql"),
            include_str!("../../migrations/0009_computers.sql"),
            include_str!("../../migrations/0015_github.sql"),
            include_str!("../../migrations/0017_account_events.sql"),
            include_str!("../../migrations/0026_task_command_admission.sql"),
            notify,
            include_str!("../../migrations/0065_account_deletions.sql"),
            include_str!("../../migrations/0072_workspace_memberships.sql"),
            include_str!("../../migrations/0116_message_record.sql"),
            include_str!("../../migrations/0125_phone_progress.sql"),
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        let runtime = crate::runtime::RuntimeControl::for_phone_progress(pool.clone());
        let phones = Arc::new(Recorder::default());
        let service = PhoneProgress {
            app: AppState {
                store: crate::store::Store::from_pool(pool.clone()),
                identity: Arc::new(Anyone),
                organizations_enabled: true,
                runtime: Some(Arc::new(runtime)),
                gateway: Arc::new(crate::gateway::Hub::default()),
            },
            apple: Some(phones.clone()),
            google: None,
            setup: Setup {
                ios: true,
                android: None,
            },
            locks: crate::db::session_lock::SessionLocks::shared(&pool),
            lock_key: Default::default(),
            pool,
        };
        Self {
            admin,
            schema,
            service,
            phones,
        }
    }

    async fn sql(&self, sql: &str) {
        sqlx::raw_sql(sql)
            .execute(&self.service.pool)
            .await
            .unwrap();
    }

    async fn call(&self, method: &str, path: &str, who: &str, body: Value) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(format!("/v1/cloud/phone-progress{path}"))
            .header("authorization", format!("Bearer {who}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let answer = self.service.router().oneshot(request).await.unwrap();
        let status = answer.status();
        let bytes = to_bytes(answer.into_body(), 256 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    /// `person`'s iPhone `id` registers and gets the picture as it is. The
    /// phone called "two" hides names.
    async fn follow(&self, person: &str, id: &str) -> Value {
        let phone = json!({"platform": "ios", "pushToken": format!("token-{id}"), "startToken": "start", "hideNames": id == "two"});
        let (status, picture) = self
            .call("PUT", &format!("/phones/{id}"), person, phone)
            .await;
        assert_eq!(status, StatusCode::OK);
        picture["picture"].clone()
    }

    async fn report(&self, person: &str, computer: &str, chats: &[(&str, ProgressState, i64)]) {
        let chats = chats.iter().map(|(id, state, since)| ReportedChat {
            id: (*id).into(),
            state: *state,
            since: *since,
            run: None,
            texts: ["one", "two"]
                .map(|phone| {
                    let title = format!("{id} for {phone}");
                    (phone.into(), Texts::of(Some(&title), &[]))
                })
                .into(),
        });
        let report = Report {
            computer: computer.into(),
            chats: chats.collect(),
        };
        self.service.report(person, report).await.unwrap();
    }

    /// What reached phones by `now`, as (token, step, chats, buzz).
    async fn told(&self, now: i64) -> Vec<(String, Step, Vec<ProgressState>, Option<String>)> {
        while self.service.work_once(now).await.unwrap() {}
        let told = std::mem::take(&mut *self.phones.told.lock().unwrap());
        let told = told.into_iter().map(|(token, push)| {
            let states = push.picture.chats.iter().map(|chat| chat.state).collect();
            (token, push.step, states, push.buzz.map(|chat| chat.id))
        });
        told.collect()
    }

    async fn close(self) {
        self.service.pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_run_on_an_own_computer_reaches_the_phone_until_it_ends() {
    let f = Fixture::new().await;
    let t = now();
    // Nobody follows: nothing is kept.
    f.report("ada", "desk", &[("a", Working, t)]).await;
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_rust_progress_reports")
        .fetch_one(&f.service.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0);

    assert_eq!(f.follow("ada", "one").await["working"], 0);
    assert_eq!(f.told(t).await, []);
    f.report("ada", "desk", &[("a", Working, t)]).await;
    let token = || "token-one".to_owned();
    assert_eq!(
        f.told(t).await,
        [(token(), Step::Start, vec![Working], None)]
    );
    // A repeated report is no news.
    f.report("ada", "desk", &[("a", Working, t)]).await;
    assert_eq!(f.told(t + 1000).await, []);

    f.report("ada", "desk", &[("a", Waiting, t)]).await;
    let waiting = (token(), Step::Update, vec![Waiting], Some("a".into()));
    assert_eq!(f.told(t + 2000).await, [waiting]);
    f.report("ada", "desk", &[("a", Done, t)]).await;
    let done = (token(), Step::End, vec![Done], Some("a".into()));
    assert_eq!(f.told(t + 3000).await, [done]);
    assert_eq!(f.told(t + 4000).await, []);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_computer_that_goes_away_is_not_shown_as_running() {
    let f = Fixture::new().await;
    f.follow("ada", "one").await;
    let t = now();
    f.report("ada", "desk", &[("a", Working, t)]).await;
    f.report("ada", "lap", &[("b", Working, t)]).await;
    assert_eq!(f.told(t).await[0].2, [Working, Working]);
    // Both fell silent. Nobody has to report for the phone to hear of it.
    let lost = f.told(now() + LOST_MS).await;
    assert_eq!(lost, [("token-one".into(), Step::End, vec![], None)]);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn each_phone_gets_its_own_titles_and_no_one_elses_chats() {
    let f = Fixture::new().await;
    f.follow("ada", "one").await;
    f.follow("ada", "two").await;
    f.follow("bea", "other").await;
    f.report("ada", "desk", &[("a", Working, now())]).await;
    assert_eq!(
        f.follow("ada", "one").await["chats"][0]["title"],
        "a for one"
    );
    let hidden = f.follow("ada", "two").await;
    assert_eq!(hidden["chats"][0]["state"], "working");
    assert_eq!(hidden["chats"][0].get("title"), None);
    assert_eq!(f.follow("bea", "other").await["chats"], json!([]));

    let mut told = f.told(now()).await;
    told.sort_by(|a, b| a.0.cmp(&b.0));
    let tokens: Vec<_> = told.iter().map(|told| told.0.as_str()).collect();
    assert_eq!(tokens, ["token-one", "token-two"]);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_phone_that_changes_hands_leaves_the_first_account() {
    let f = Fixture::new().await;
    f.follow("ada", "one").await;
    f.follow("bea", "one").await;
    f.report("ada", "desk", &[("a", Working, now())]).await;
    assert_eq!(f.told(now()).await, []);
    f.report("bea", "home", &[("b", Working, now())]).await;
    assert_eq!(f.told(now()).await.len(), 1);

    let (status, _) = f.call("DELETE", "/phones/one", "bea", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    f.report("bea", "home", &[("b", Waiting, now())]).await;
    assert_eq!(f.told(now()).await, []);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn a_push_that_does_not_go_out_is_tried_again_with_the_latest() {
    let f = Fixture::new().await;
    f.follow("ada", "one").await;
    let t = now();
    f.report("ada", "desk", &[("a", Working, t)]).await;
    f.phones.next.lock().unwrap().push_back(Delivered {
        later: true,
        ..Delivered::default()
    });
    assert_eq!(f.told(t).await.len(), 1);
    assert_eq!(f.told(t + 1000).await, []);
    let again = f.told(t + 5000).await;
    assert_eq!(again[0].1, Step::Start);

    // Apple says the app is gone: the phone is forgotten.
    f.phones.next.lock().unwrap().push_back(Delivered {
        lost: vec![Target::App],
        later: false,
    });
    f.report("ada", "desk", &[("a", Waiting, t)]).await;
    f.told(t + 6000).await;
    let report = Report {
        computer: "desk".into(),
        chats: vec![],
    };
    let answer = f.service.report("ada", report).await.unwrap();
    assert!(answer.phones.is_empty());
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn cloud_chats_are_followed_by_their_turns() {
    let f = Fixture::new().await;
    f.sql("SET session_replication_role=replica;
        INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,runtime_state,request_config,revision,created_at,updated_at,last_activity_at,next_action_at,idempotency_key)
         SELECT id,owner,'project','build','boxd',id,id,id,'main','ready','ready','ready','online',jsonb_build_object('rustActorId','ada','rustChatTitle','Fix the login page')||extra,1,1,1,1,0,id
         FROM (VALUES('mine','ada','{}'::jsonb),('team','organization:team','{}'),('intern','ada','{\"computerPurpose\":\"zapper\"}')) w(id,owner,extra);
        INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,created_at) SELECT workspace_id,workspace_id,workspace_id,'active',1 FROM api_cloud_workspaces;
        INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,fingerprint,state,presentation_ciphertext,created_at,updated_at) SELECT workspace_id,'turn',workspace_id,'message','','queued','',1,1 FROM api_cloud_workspaces;
        SET session_replication_role=DEFAULT;").await;
    f.follow("ada", "one").await;
    let t = now();
    assert_eq!(f.told(t).await, []);
    let turn = async |chat: &str, state: &str| {
        let ended = matches!(state, "completed" | "cancelled").then_some(t);
        sqlx::query("UPDATE zuse_rust_task_command_execution SET state=$2,started_at=$3,finished_at=$4 WHERE workspace_id=$1")
            .bind(chat).bind(state).bind(t).bind(ended)
            .execute(&f.service.pool).await.unwrap();
    };
    turn("intern", "running").await;
    assert_eq!(f.told(t).await, []);
    turn("mine", "running").await;
    turn("team", "running").await;
    assert_eq!(f.told(t).await[0].2, [Working, Working]);
    let picture = f.follow("ada", "one").await;
    assert_eq!(picture["chats"][0]["title"], "Fix the login page");

    // How far a run has come, as its computer tells.
    let runtime = f.service.app.runtime.clone().unwrap();
    f.sql("UPDATE api_cloud_workspaces SET runtime_credential_hash=encode(sha256('credential'),'hex'),request_config=request_config||jsonb_build_object('runtimeCredentialExpiresAtMs',9999999999999,'runtimeRpcProtocol','zuse-rpc-v1','runtimeBootstrapReceipt',jsonb_build_object('workspaceId','mine','generation',1,'gatewayEpoch',1),'rustRuntimeStorage',jsonb_build_object('storageIncarnationId','disk')) WHERE workspace_id='mine'").await;
    let further = |disk: &str, chat: &str| {
        let mut run = NamedRun::default();
        run.plan(&[
            TodoItem::new("Read the code", TodoStatus::Completed),
            TodoItem::new("Run the tests", TodoStatus::InProgress),
        ]);
        CloudRuns {
            storage_incarnation_id: disk.into(),
            runs: [(chat.into(), run)].into(),
        }
    };
    let tell = async |credential: &str, disk: &str, chat: &str| {
        runtime
            .runs_came_further("mine", credential, &further(disk, chat), t)
            .await
    };
    assert!(tell("stolen", "disk", "mine").await.is_err());
    assert!(tell("credential", "another", "mine").await.is_err());
    // It speaks for its own chats only.
    assert!(tell("credential", "disk", "team").await.unwrap());
    assert!(tell("credential", "disk", "mine").await.unwrap());
    assert_eq!(f.told(t).await.len(), 1);
    let chats = f.follow("ada", "one").await["chats"].clone();
    let mine = chats.as_array().unwrap().iter().find(|c| c["id"] == "mine");
    let mine = mine.unwrap();
    assert_eq!(
        (&mine["run"]["done"], &mine["run"]["steps"]),
        (&json!(1), &json!(2))
    );
    assert_eq!(mine["steps"], "Read the code\nRun the tests");
    let team = chats.as_array().unwrap().iter().find(|c| c["id"] == "team");
    assert_eq!(team.unwrap().get("run"), None);

    // Someone who left a workspace hears no more of its chats.
    f.sql("INSERT INTO zuse_workspace_member_changes(organization_id,membership_id,actor_id,target_user_id,updated_at) VALUES('team','membership','owner','ada',1)").await;
    turn("mine", "waiting-input").await;
    let told = f.told(t).await;
    assert_eq!(
        (&told[0].2, &told[0].3),
        (&vec![Waiting], &Some("mine".into()))
    );
    turn("mine", "cancelled").await;
    assert_eq!(f.told(t).await[0].1, Step::End);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn what_does_not_belong_is_refused() {
    let f = Fixture::new().await;
    let phone = |platform: &str, token: &str| json!({"platform": platform, "pushToken": token});
    let refused = [
        ("/phones/one", phone("ios", "../../evil")),
        ("/phones/one", phone("ios", "")),
        ("/phones/one%2Ftwo", phone("ios", "token")),
    ];
    for (path, body) in refused {
        let (status, _) = f.call("PUT", path, "ada", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
    }
    // This server has no key for Google's service.
    let (status, _) = f
        .call("PUT", "/phones/one", "ada", phone("android", "token"))
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (_, setup) = f.call("GET", "", "ada", Value::Null).await;
    assert_eq!(setup, json!({"ios": true}));
    let (status, _) = f
        .call(
            "POST",
            "/report",
            "ada",
            json!({"computer": "", "chats": []}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    f.close().await;
}
