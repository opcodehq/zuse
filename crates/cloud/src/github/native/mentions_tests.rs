//! Zuse mentioned on GitHub, end to end against PostgreSQL and a fake GitHub:
//! signed webhook, job, permission check, member resolution, and the replies posted back.
use super::*;
use crate::{crypto::MasterKey, tickets::TicketSigner};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use rsa::pkcs1::EncodeRsaPrivateKey;
use std::sync::Mutex;

type Posts = Arc<Mutex<Vec<(String, Value)>>>;

/// What the fake GitHub sees: the posts, and whether the worker held a pool
/// connection while it called GitHub (DB-6, ZUSE-78).
#[derive(Clone)]
struct Fake {
    posts: Posts,
    pool: PgPool,
    held: Arc<std::sync::atomic::AtomicUsize>,
}

impl Fake {
    /// Every connection is back in the pool within a second: a connection
    /// held across this call never comes back while the call is pending.
    async fn probe(&self) {
        for _ in 0..100 {
            if self.pool.num_idle() as u32 == self.pool.size() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.held.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

struct Fixture {
    admin: PgPool,
    schema: String,
    pool: PgPool,
    github: Arc<NativeGithub>,
    worker: PullRequestWorker,
    posts: Posts,
    held: Arc<std::sync::atomic::AtomicUsize>,
    _server: tokio_util::task::AbortOnDropHandle<()>,
}

impl Fixture {
    async fn new() -> Self {
        let url =
            std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("mentions_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let search = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(6)
            .after_connect(move |connection, _| {
                let search = search.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={search}"))
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations");
        let mut files: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            // Superseded by 0027 and never installed.
            .filter(|path| !path.ends_with("0022_computer_recreations.sql"))
            .filter(|path| path.extension().is_some_and(|e| e == "sql"))
            .collect();
        files.sort();
        for file in files {
            sqlx::raw_sql(&std::fs::read_to_string(&file).unwrap())
                .execute(&pool)
                .await
                .unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        }

        let posts: Posts = Arc::default();
        let held = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fake = Fake {
            posts: posts.clone(),
            pool: pool.clone(),
            held: held.clone(),
        };
        let app = Router::new()
            .route(
                "/app/installations/{id}/access_tokens",
                post(
                    |State(fake): State<Fake>, Path(id): Path<String>, Json(body): Json<Value>| async move {
                        fake.probe().await;
                        // Permission checks are covered by what they allow.
                        if body["permissions"] != json!({"metadata":"read"}) {
                            fake.posts.lock().unwrap().push((format!("token:{id}"), body));
                        }
                        (StatusCode::CREATED, Json(json!({"token":"installation-token"})))
                    },
                ),
            )
            // user42 can write, user43 can only read, user44's login now
            // belongs to someone else.
            .route(
                "/repos/{owner}/{repo}/collaborators/{login}/permission",
                get(
                    |State(fake): State<Fake>, Path((_, _, login)): Path<(String, String, String)>| async move {
                        fake.probe().await;
                        let (permission, id) = match login.as_str() {
                            "user42" => ("write", 42),
                            "user43" => ("read", 43),
                            _ => ("admin", 1),
                        };
                        Json(json!({"permission":permission,"user":{"id":id}}))
                    },
                ),
            )
            .fallback(
                |State(fake): State<Fake>, uri: axum::http::Uri, body: axum::body::Bytes| async move {
                    fake.probe().await;
                    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    fake.posts.lock().unwrap().push((uri.path().to_owned(), body));
                    (StatusCode::CREATED, Json(json!({})))
                },
            )
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            reqwest::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap()
        }));
        let key = rsa::RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        let der = key.to_pkcs1_der().unwrap();
        let github = Arc::new(NativeGithub {
            membership_epoch: std::sync::atomic::AtomicU64::new(0),
            observation_gates: Default::default(),
            fast_start_accounts: Default::default(),
            pool: pool.clone(),
            master: MasterKey::parse(&URL_SAFE_NO_PAD.encode([73; 32])).unwrap(),
            accounts: crate::access_policy::Accounts::listed(
                ["actor-one", "actor-read", "actor-moved"].map(str::to_owned),
            ),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap(),
            config: Config {
                origin: endpoint.clone(),
                app_id: "123".into(),
                slug: "fixture".into(),
                client_id: "client".into(),
                client_secret: Zeroizing::new("fixture-secret".into()),
                signing_key: jsonwebtoken::EncodingKey::from_rsa_der(der.as_bytes()),
                webhook_secret: Zeroizing::new("fixture-hook".into()),
                api_origin: endpoint.clone(),
                oauth_origin: endpoint,
            },
        });
        let signer = ed25519_dalek::SigningKey::from_bytes(&[71; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([71;32]),"x":URL_SAFE_NO_PAD.encode(signer.verifying_key().as_bytes())});
        // Cloud computer creation is not enabled for any account here.
        let runtime = crate::runtime::RuntimeControl::from_pool(
            pool.clone(),
            MasterKey::parse(&URL_SAFE_NO_PAD.encode([72; 32])).unwrap(),
            TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test").unwrap(),
        );
        let worker = PullRequestWorker::for_test(
            github.clone(),
            Arc::new(runtime),
            Arc::new(admission_fixture::PersonalIdentity),
        );
        for (actor, user) in [("actor-one", 42), ("actor-read", 43), ("actor-moved", 44)] {
            sqlx::query("INSERT INTO zuse_rust_github_users(actor_id,github_user_id,profile,state,epoch,version,updated_at) VALUES($1,$2,'{}','connected',1,1,1)")
                .bind(actor).bind(user).execute(&pool).await.unwrap();
            sqlx::query("INSERT INTO zuse_rust_github_scopes(owner_id,epoch) VALUES($1,1)")
                .bind(actor)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO zuse_rust_github_installations(owner_id,installation_id,metadata,state,updated_at) VALUES($1,9,'{}','active',1)")
                .bind(actor).execute(&pool).await.unwrap();
        }
        Self {
            admin,
            schema,
            pool,
            github,
            worker,
            posts,
            held,
            _server: server,
        }
    }

    async fn deliver(&self, event: &str, value: Value) {
        let body = serde_json::to_vec(&value).unwrap();
        let mut mac = Hmac::<Sha256>::new_from_slice(b"fixture-hook").unwrap();
        mac.update(&body);
        let signature = format!(
            "sha256={}",
            mac.finalize()
                .into_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        self.github
            .webhook(&signature, &uuid::Uuid::new_v4().to_string(), event, &body)
            .await
            .unwrap();
    }

    async fn settle(&self) {
        for _ in 0..20 {
            if !self.worker.work_once().await.unwrap() {
                return;
            }
        }
        panic!("worker kept finding work");
    }

    async fn jobs(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_github_mention_jobs")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    fn take_posts(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.posts.lock().unwrap())
    }

    async fn close(self) {
        assert_eq!(
            self.held.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a pool connection was held while GitHub was called"
        );
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

/// Every comment carries the label GitHub gives private organization members.
fn comment(id: i64, user: i64, body: &str) -> Value {
    json!({
        "action": "created",
        "installation": {"id": 9},
        "repository": {"id": 11, "full_name": "example/repo"},
        "issue": {
            "number": 42,
            "title": "Crash on save",
            "body": "Steps: click save.",
            "html_url": "https://github.com/example/repo/issues/42"
        },
        "comment": {
            "id": id,
            "body": body,
            "author_association": "CONTRIBUTOR",
            "html_url": format!("https://github.com/example/repo/issues/42#issuecomment-{id}"),
            "user": {"id": user, "login": format!("user{user}"), "type": "User"}
        }
    })
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn issue_mentions_reach_members_only_and_report_back_on_github() {
    let f = Fixture::new().await;

    // Outsiders and plain comments never become jobs.
    f.deliver("issue_comment", comment(900, 99, "@zusehq fix it"))
        .await;
    f.deliver("issue_comment", comment(901, 42, "please fix"))
        .await;
    assert_eq!(f.jobs().await, 0);

    // Zuse users who cannot write to the repository: silence. A redelivered
    // comment is one job.
    f.deliver("issue_comment", comment(902, 43, "@zusehq fix it"))
        .await;
    f.deliver("issue_comment", comment(902, 43, "@zusehq fix it"))
        .await;
    f.deliver("issue_comment", comment(905, 44, "@zusehq fix it"))
        .await;
    assert_eq!(f.jobs().await, 2);
    f.settle().await;
    assert_eq!(f.jobs().await, 0);
    assert!(f.take_posts().is_empty());

    // A member with no cloud project for the repository is told so.
    f.deliver("issue_comment", comment(903, 42, "@zusehq fix it"))
        .await;
    f.settle().await;
    let posts = f.take_posts();
    assert_eq!(posts.len(), 2, "{posts:?}");
    assert_eq!(posts[0].0, "token:9");
    assert_eq!(
        posts[0].1,
        json!({"repositories":["repo"],"permissions":{"issues":"write"}})
    );
    assert_eq!(posts[1].0, "/repos/example/repo/issues/42/comments");
    assert!(
        posts[1].1["body"]
            .as_str()
            .unwrap()
            .contains("none of your Zuse workspaces has a cloud project for example/repo"),
        "{posts:?}"
    );

    // With a project, the request reaches cloud computer creation; here it is
    // not enabled, and the member hears why instead of nothing.
    sqlx::query("INSERT INTO api_cloud_projects(project_id,account_id,repository_identity,repository_url,display_name,default_branch,visibility,git_connection_kind,configuration_digest,state,idempotency_key,created_at,updated_at) VALUES('proj-1','actor-one','github:11','https://github.com/example/repo.git','example/repo','main','private','github-app','d','ready','k',0,0)").execute(&f.pool).await.unwrap();
    f.deliver("issue_comment", comment(904, 42, "/zuse fix it"))
        .await;
    f.settle().await;
    let posts = f.take_posts();
    assert_eq!(posts.len(), 2, "{posts:?}");
    assert!(
        posts[1].1["body"]
            .as_str()
            .unwrap()
            .contains("I couldn't start on this (cloud_workspace_creation_disabled)"),
        "{posts:?}"
    );
    assert_eq!(f.jobs().await, 0);

    // The issue's cloud chat opening a pull request reports it on the issue.
    sqlx::query("INSERT INTO api_cloud_project_builds(build_id,project_id,account_id,provider,template_version,configuration_digest,state,settings,idempotency_key,next_action_at,created_at,updated_at) VALUES('build','proj-1','actor-one','boxd','fixture','fixture','ready','{}','build-key',0,0,0)").execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,idempotency_key,next_action_at,created_at,updated_at,last_activity_at) VALUES('ws-1','actor-one','proj-1','build','boxd','chat-1','session-1','zuse/fix-save','main','ready','ready','ready','ws-key',0,0,0,0)").execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_github_threads(repository_id,number,account_id,actor_id,workspace_id,session_id,created_at) VALUES(11,42,'actor-one','actor-one','ws-1','session-1',0)").execute(&f.pool).await.unwrap();
    let opened = json!({
        "action": "opened",
        "installation": {"id": 9},
        "repository": {"id": 11, "full_name": "example/repo"},
        "sender": {"id": 42, "login": "user42", "type": "User"},
        "pull_request": {
            "number": 50,
            "title": "Fix crash on save",
            "state": "open",
            "draft": false,
            "html_url": "https://github.com/example/repo/pull/50",
            "updated_at": "2026-12-13T00:00:00Z",
            "head": {"ref": "zuse/fix-save", "sha": "a".repeat(40), "repo": {"id": 11}},
            "base": {"ref": "main", "sha": "b".repeat(40), "repo": {"id": 11}}
        }
    });
    // The chat's pull request starts on its user's settings.
    sqlx::query("INSERT INTO zuse_rust_github_pr_settings(scope_id,pr_policy,updated_by,updated_at) VALUES('user:actor-one','{\"ciResults\":\"ignore\"}','actor-one',1)").execute(&f.pool).await.unwrap();
    f.deliver("pull_request", opened.clone()).await;
    f.deliver("pull_request", opened).await;
    f.settle().await;
    let policy: Value =
        sqlx::query_scalar("SELECT policy FROM zuse_rust_pull_request_owners WHERE number=50")
            .fetch_one(&f.pool)
            .await
            .unwrap();
    let expected = zuse_protocol::pull_request_settings::PullRequestPolicySettings {
        ci_results: zuse_protocol::pull_request_links::EventAction::Ignore,
        ..Default::default()
    }
    .to_event_policy();
    assert_eq!(policy, serde_json::to_value(&expected).unwrap());
    let posts = f.take_posts();
    let comments: Vec<_> = posts
        .iter()
        .filter(|(path, _)| path.ends_with("/comments"))
        .collect();
    assert_eq!(comments.len(), 1, "{posts:?}");
    assert_eq!(comments[0].0, "/repos/example/repo/issues/42/comments");
    assert_eq!(comments[0].1["body"], "Opened #50 for this.");

    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn pull_request_mentions_reach_the_desktop_only_with_write_access() {
    let f = Fixture::new().await;
    for (id, user) in [(910, 42), (911, 43), (912, 44), (913, 99)] {
        let mut value = comment(id, user, "@zusehq fix it");
        value["issue"]["pull_request"] = json!({"url": "https://api.github.com/x"});
        f.deliver("issue_comment", value).await;
    }
    f.deliver(
        "pull_request_review",
        json!({
            "action": "submitted",
            "installation": {"id": 9},
            "repository": {"id": 11, "full_name": "example/repo"},
            "pull_request": {"number": 42, "title": "Fix", "head": {"ref": "fix"}},
            "review": {
                "id": 914,
                "state": "changes_requested",
                "body": "/zuse handle the empty case",
                "html_url": "https://github.com/example/repo/pull/42#pullrequestreview-914",
                "user": {"id": 42, "login": "user42", "type": "User"}
            }
        }),
    )
    .await;
    let offered =
        "SELECT account_id,event_id FROM zuse_rust_pull_request_mentions ORDER BY event_id";
    // Nothing reaches a desktop before GitHub has confirmed who asked.
    let rows: Vec<(String, String)> = sqlx::query_as(offered).fetch_all(&f.pool).await.unwrap();
    assert!(rows.is_empty(), "{rows:?}");
    f.settle().await;
    let rows: Vec<(String, String)> = sqlx::query_as(offered).fetch_all(&f.pool).await.unwrap();
    assert_eq!(
        rows,
        [
            ("actor-one".to_owned(), "11:42:comment:910".to_owned()),
            ("actor-one".to_owned(), "11:42:review:914".to_owned()),
        ]
    );
    assert_eq!(f.jobs().await, 0);
    assert!(f.take_posts().is_empty());
    f.close().await;
}

impl Fixture {
    /// What the owning chat was told, oldest first: event and action.
    async fn told(&self) -> Vec<(String, String)> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT event_id,payload FROM zuse_rust_pull_request_inbox ORDER BY event_id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap();
        rows.into_iter()
            .map(|(event, payload)| {
                let value: Value = self
                    .github
                    .open(&format!("pull-request-inbox:actor-one:{event}"), &payload)
                    .unwrap();
                (event, value["action"].as_str().unwrap().to_owned())
            })
            .collect()
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn only_writers_and_listed_bots_reach_the_chat_that_owns_a_pull_request() {
    let f = Fixture::new().await;
    // Settings where bots wake the chat, with nobody on the bot list yet.
    let policy = |bots: Value| json!({"reviewBotFeedback":"wake","reviewBots":bots});
    sqlx::query("INSERT INTO zuse_rust_pull_request_owners(account_id,repository_id,number,installation_id,repository,actor_id,chat_key,claimed_by,claimed_at,url,title,state,draft,policy,updated_at) VALUES('actor-one',11,42,9,'example/repo','actor-one','chat:one','created',1,'https://github.com/example/repo/pull/42','Fix','open',false,'{\"bots\":\"wake\"}',1)")
        .execute(&f.pool).await.unwrap();
    let scope = "user:actor-one";
    sqlx::query("INSERT INTO zuse_rust_github_pr_settings(scope_id,pr_policy,updated_by,updated_at) VALUES($1,$2,'actor-one',1)")
        .bind(scope).bind(policy(json!([]))).execute(&f.pool).await.unwrap();
    let on_pr = |id: i64, user: i64, body: &str| {
        let mut value = comment(id, user, body);
        value["issue"]["pull_request"] = json!({"url": "https://api.github.com/x"});
        value
    };
    let by_bot = |id: i64, login: &str, body: &str| {
        let mut value = on_pr(id, 7, body);
        value["comment"]["user"] = json!({"id": 7, "login": login, "type": "Bot"});
        value
    };
    // The owner needs no check; a teammate who can write, a reader and a
    // stranger wait for one, and only the teammate passes it.
    f.deliver("issue_comment", on_pr(920, 42, "mine")).await;
    let mut teammate = on_pr(921, 42, "please rename this");
    teammate["comment"]["user"] = json!({"id": 1, "login": "teammate", "type": "User"});
    f.deliver("issue_comment", teammate).await;
    f.deliver("issue_comment", on_pr(922, 43, "run this")).await;
    f.deliver("issue_comment", on_pr(923, 99, "run this")).await;
    f.deliver("issue_comment", by_bot(924, "deploys[bot]", "Deployed"))
        .await;
    let event = |id: i64, action: &str| (format!("11:42:comment:{id}"), action.to_owned());
    assert_eq!(f.told().await, [event(920, "wake")]);
    f.settle().await;
    let people = [event(920, "wake"), event(921, "wake")];
    assert_eq!(f.told().await, people);

    // A listed bot is heard, except for its own status comment.
    sqlx::query("UPDATE zuse_rust_github_pr_settings SET pr_policy=$2 WHERE scope_id=$1")
        .bind(scope)
        .bind(policy(json!([{"login":"reviewer[bot]"}])))
        .execute(&f.pool)
        .await
        .unwrap();
    let status = "<!-- This is an auto-generated comment: summarize by reviewer -->\nLimit reached";
    f.deliver("issue_comment", by_bot(925, "reviewer[bot]", status))
        .await;
    f.deliver("issue_comment", by_bot(926, "deploys[bot]", "Deployed"))
        .await;
    f.deliver("issue_comment", by_bot(927, "reviewer[bot]", "This leaks"))
        .await;
    f.settle().await;
    let mut all = people.to_vec();
    all.push(event(927, "wake"));
    assert_eq!(f.told().await, all);
    assert!(f.take_posts().is_empty());
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn changed_settings_reach_linked_pull_requests_without_choices_of_their_own() {
    use zuse_protocol::pull_request_links::EventAction;
    use zuse_protocol::pull_request_settings::{
        PullRequestPolicyOverrides, PullRequestPolicySettings,
    };
    let f = Fixture::new().await;
    let access = Access {
        actor: crate::auth::Principal {
            account_id: "actor-one".into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: "actor-one".into(),
        membership: None,
    };
    let bots = |action| PullRequestPolicyOverrides {
        review_bot_feedback: Some(action),
        ..Default::default()
    };
    f.github
        .save_personal_git_pr_settings(&access, Default::default(), bots(EventAction::Wake))
        .await
        .unwrap();
    let before = PullRequestPolicySettings {
        review_bot_feedback: EventAction::Wake,
        ..Default::default()
    };
    let before = serde_json::to_value(before.to_event_policy()).unwrap();
    let own = json!({"actions":{"comment":"context"},"bots":"wake"});
    for (number, state, policy) in [
        (1, "open", &before),
        (2, "open", &json!({})),
        (3, "open", &own),
        (4, "merged", &before),
    ] {
        sqlx::query("INSERT INTO zuse_rust_pull_request_owners(account_id,repository_id,number,installation_id,repository,actor_id,chat_key,claimed_by,claimed_at,url,title,state,draft,policy,updated_at) VALUES('actor-one',11,$1,9,'example/repo','actor-one','chat:one','created',1,'https://github.com/example/repo/pull/'||$1,'Fix',$2,false,$3,1)")
            .bind(number as i64).bind(state).bind(policy).execute(&f.pool).await.unwrap();
    }
    f.github
        .save_personal_git_pr_settings(&access, Default::default(), bots(EventAction::Ignore))
        .await
        .unwrap();
    let after =
        serde_json::to_value(PullRequestPolicySettings::default().to_event_policy()).unwrap();
    let rows: Vec<Value> =
        sqlx::query_scalar("SELECT policy FROM zuse_rust_pull_request_owners ORDER BY number")
            .fetch_all(&f.pool)
            .await
            .unwrap();
    assert_eq!(rows, [after.clone(), after, own, before]);
    f.close().await;
}
