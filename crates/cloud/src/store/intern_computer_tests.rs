//! An Intern's computer belongs to its Intern: chat lists leave it out, the
//! people who may talk to the Intern find it by Intern, and its row says
//! whose it is.
use super::computers::Which;
use super::*;
use crate::auth::{Membership, MembershipRole, Principal};

fn personal(account: &str) -> Access {
    Access {
        actor: Principal {
            account_id: account.into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: account.into(),
        membership: None,
    }
}
fn member(account: &str) -> Access {
    Access {
        actor: Principal {
            account_id: account.into(),
        },
        scope: crate::access::Scope::Organization {
            organization_id: "team".into(),
        },
        owner_id: "organization:team".into(),
        membership: Some(Membership {
            id: format!("m-{account}"),
            user_id: account.into(),
            organization_id: "team".into(),
            status: "active".into(),
            role: MembershipRole {
                slug: "member".into(),
            },
        }),
    }
}
fn launch(intern: &str) -> Value {
    json!({"commandId": format!("zapper-launch-{intern}"), "zapperId": intern,
        "action": {"type": "create", "config": {"name": "Captain"}}})
}
fn intern_row(owner: &str, workspace: &str, intern: &str, config: Value) -> Value {
    json!({"workspace_id": workspace, "account_id": owner, "project_id": "p", "state": "ready",
        "desired_state": "ready", "chat_id": format!("chat-{workspace}"), "created_at": 2,
        "idempotency_key": format!("zapper:{intern}"), "request_config": config})
}

#[test]
fn a_intern_computer_row_names_its_intern() {
    let launched = intern_row(
        "alice",
        "w1",
        "captain",
        json!({"computerPurpose": "zapper", "zapperLaunch": launch("captain")}),
    );
    let public = Workspace { row: launched }.public();
    assert_eq!(public["computerPurpose"], "zapper");
    assert_eq!(public["zapperId"], "captain");
    // A computer from before the launch carried its Intern keeps it in its key.
    let older = intern_row("alice", "w2", "scout", json!({"computerPurpose": "zapper"}));
    assert_eq!(Workspace::intern_id(&older), Some("scout"));
    let chat = json!({"workspace_id": "w3", "idempotency_key": "chat-key", "request_config": {}});
    assert!(!Workspace::intern_computer(&chat));
    let public = Workspace { row: chat }.public();
    assert!(public.get("computerPurpose").is_none() && public.get("zapperId").is_none());
}

/// A computer an Intern started for a thread lists with its Intern link, so
/// apps show it under the Intern and never as a project chat; it is no
/// Intern computer itself.
#[test]
fn a_intern_thread_computer_row_carries_its_intern_link() {
    let link = json!({"zapperId": "seo", "coordinatorChatId": "zapper-seo-0",
        "workerChatId": "zapper-worker-1", "name": "Audit titles"});
    let thread = json!({"workspace_id": "w4", "idempotency_key": "agent-thread:x",
        "request_config": {"computerPurpose": "zapper-thread", "zapperThread": link}});
    assert!(!Workspace::intern_computer(&thread) && Workspace::intern_id(&thread).is_none());
    let public = Workspace { row: thread }.public();
    assert_eq!(public["computerPurpose"], "zapper-thread");
    assert_eq!(public["zapperThread"], link);
    assert!(public.get("zapperId").is_none());
    assert!(zuse_protocol::interns::intern_owned_row(&public));
    // A link without its purpose is not trusted.
    let stray = json!({"workspace_id": "w5", "request_config": {"zapperThread": link}});
    assert!(
        Workspace { row: stray }
            .public()
            .get("zapperThread")
            .is_none()
    );
}

#[test]
fn a_team_intern_is_listed_for_every_member_and_a_personal_one_for_its_owner() {
    let row = intern_row(
        "alice",
        "w1",
        "captain",
        json!({"computerPurpose": "zapper", "zapperLaunch": launch("captain")}),
    );
    let entry = intern_computer_entry(&personal("alice"), row.clone()).unwrap();
    assert_eq!(entry["zapperId"], "captain");
    assert_eq!(entry["workspace"]["workspaceId"], "w1");
    assert_eq!(entry["launch"]["zapperId"], "captain");
    assert_eq!(entry["owned"], true);
    // A personal Intern stays private: another account never sees it.
    assert!(intern_computer_entry(&personal("bob"), row).is_none());
    // In a team, every member sees the Intern; only its creator owns it.
    let policy = json!({"audience": "private", "permission": "view", "creatorSubject": "alice",
        "creatorMembershipId": "m-alice", "grants": [], "revision": 1});
    let team = intern_row(
        "organization:team",
        "w2",
        "captain",
        json!({"computerPurpose": "zapper", "zapperLaunch": launch("captain"), "sharingPolicy": policy}),
    );
    assert_eq!(
        intern_computer_entry(&member("alice"), team.clone()).unwrap()["owned"],
        true
    );
    assert_eq!(
        intern_computer_entry(&member("bob"), team.clone()).unwrap()["owned"],
        false
    );
    // Someone outside the team does not.
    let mut outsider = member("eve");
    outsider.owner_id = "organization:other".into();
    outsider.scope = crate::access::Scope::Organization {
        organization_id: "other".into(),
    };
    outsider.membership.as_mut().unwrap().organization_id = "other".into();
    assert!(intern_computer_entry(&outsider, team).is_none());
}

/// Chat lists never hold an Intern computer, and hold an Intern thread
/// computer only for apps that ask for chats only: an app from before them
/// (which doesn't ask) would show either as a plain chat.
#[tokio::test]
#[ignore = "requires isolated PostgreSQL"]
async fn chat_lists_leave_intern_computers_out() {
    let (store, admin, schema) = fixture().await;
    for row in [
        json!({"workspace_id": "chat", "account_id": "alice", "state": "ready", "created_at": 1,
            "idempotency_key": "chat-key", "request_config": {}}),
        intern_row(
            "alice",
            "zapper-computer",
            "captain",
            json!({"computerPurpose": "zapper", "zapperLaunch": launch("captain")}),
        ),
        intern_row("bob", "bobs", "scout", json!({"computerPurpose": "zapper"})),
        json!({"workspace_id": "thread", "account_id": "alice", "state": "ready", "created_at": 2,
            "idempotency_key": "agent-thread:x", "request_config": {"computerPurpose": "zapper-thread",
            "zapperThread": {"zapperId": "captain", "coordinatorChatId": "c", "workerChatId": "w", "name": "Audit"}}}),
    ] {
        sqlx::query("INSERT INTO api_cloud_workspaces SELECT * FROM jsonb_populate_record(NULL::api_cloud_workspaces, $1)")
            .bind(row)
            .execute(&store.pool)
            .await
            .unwrap();
    }
    let alice = personal("alice");
    let ids = |rows: Vec<Value>| -> Vec<String> {
        rows.iter()
            .map(|row| row["workspaceId"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        ids(store
            .workspaces(&alice, None, true, Which::Open)
            .await
            .unwrap()),
        ["chat", "thread"]
    );
    assert_eq!(
        ids(store
            .workspaces(&alice, None, false, Which::Open)
            .await
            .unwrap()),
        ["chat"]
    );
    let computers = store.intern_computers(&alice).await.unwrap();
    assert_eq!(computers.len(), 1);
    assert_eq!(computers[0]["zapperId"], "captain");
    assert_eq!(computers[0]["workspace"]["zapperId"], "captain");
    assert!(
        store
            .intern_computer(&alice, "captain")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .intern_computer(&alice, "scout")
            .await
            .unwrap()
            .is_none()
    );
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

/// An isolated schema with the workspace columns these reads use.
pub(crate) async fn fixture() -> (Store, PgPool, String) {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("zapper_computers_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = PgPool::connect(scoped.as_str()).await.unwrap();
    sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,account_id text NOT NULL,project_id text,chat_id text,state text NOT NULL,desired_state text,created_at bigint NOT NULL DEFAULT 0,idempotency_key text,deletion_tombstone_expires_at bigint,request_config jsonb NOT NULL DEFAULT '{}')")
        .execute(&pool)
        .await
        .unwrap();
    (Store::from_pool(pool), admin, schema)
}
