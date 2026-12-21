use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
struct FakeDirectory {
    members: Mutex<Vec<Member>>,
    invites: AtomicUsize,
    calls: AtomicUsize,
    lose: AtomicBool,
}
impl FakeDirectory {
    fn new(count: usize) -> Self {
        Self {
            members: Mutex::new(
                (0..count)
                    .map(|i| member(&format!("existing-{i}")))
                    .collect(),
            ),
            invites: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
            lose: AtomicBool::new(false),
        }
    }
}
fn member(actor: &str) -> Member {
    Member {
        id: format!("membership-{actor}"),
        user_id: actor.into(),
        organization_id: "team".into(),
        status: "active".into(),
        directory_managed: false,
        role: crate::auth::MembershipRole {
            slug: "member".into(),
        },
    }
}
#[async_trait]
impl Directory for FakeDirectory {
    async fn members(&self, _: &str) -> Result<Vec<Member>, ApiError> {
        Ok(self.members.lock().unwrap().clone())
    }
    async fn invitations(&self, _: &str) -> Result<Vec<Invitation>, ApiError> {
        Ok((0..self.invites.load(Ordering::SeqCst))
            .map(|_| Invitation {
                organization_id: Some("team".into()),
                state: "pending".into(),
                expires_at: "2099-01-01T00:00:00Z".into(),
            })
            .collect())
    }
    async fn admit(
        &self,
        _: &str,
        actor: &str,
        previous: Option<&str>,
    ) -> Result<Member, ApiError> {
        let generation = self.calls.fetch_add(1, Ordering::SeqCst);
        let mut member = member(actor);
        member.id = format!("membership-{actor}-{generation}");
        if let Some(id) = previous {
            self.members
                .lock()
                .unwrap()
                .retain(|member| member.id != id);
        }
        let mut members = self.members.lock().unwrap();
        members.retain(|m| m.user_id != actor);
        members.push(member.clone());
        if self.lose.swap(false, Ordering::SeqCst) {
            return Err(ApiError::unavailable("organizations_unavailable"));
        }
        Ok(member)
    }
    async fn remove(&self, id: &str) -> Result<(), ApiError> {
        self.members
            .lock()
            .unwrap()
            .retain(|member| member.id != id);
        Ok(())
    }
}
struct FakeRoster;
#[async_trait]
impl Roster for FakeRoster {
    async fn members(&self, _: &Policy) -> Result<BTreeSet<i64>, ApiError> {
        Ok([41, 42, 43, 44, 45, 46].into_iter().collect())
    }
}
async fn database() -> (PgPool, PgPool, String) {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("explicit isolated DB");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("join_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let scope = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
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
    for migration in [
        include_str!("../../../../migrations/0000_application.sql"),
        include_str!("../../../../migrations/0015_github.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await.unwrap();
    }
    let policy = Policy {
        organization_id: "team".into(),
        installation_id: 9,
        github_org_id: 81,
        login: "team".into(),
        enabled: true,
        revision: "policy-one".into(),
    };
    sqlx::query("INSERT INTO api_github_join_policies VALUES('team',9,81,$1)")
        .bind(json!(policy))
        .execute(&pool)
        .await
        .unwrap();
    (admin, pool, schema)
}
#[tokio::test]
#[ignore = "explicit isolated localhost PostgreSQL"]
async fn durable_join_seats_invitations_races_and_uncertain_workos_recovery() {
    let (admin, pool, schema) = database().await;
    let directory = Arc::new(FakeDirectory::new(3));
    directory.invites.store(1, Ordering::SeqCst);
    let joining = Joining::new(
        pool.clone(),
        directory.clone(),
        Arc::new(FakeRoster),
        crate::access_policy::Accounts::listed(["organization:team".to_owned()]),
    );
    let now = chrono::Utc::now().timestamp_millis();
    let (a, b) = tokio::join!(
        joining.join("one", 41, "team", 9, now),
        joining.join("two", 42, "team", 9, now)
    );
    assert_eq!(
        usize::from(a.as_ref().is_ok_and(|created| *created))
            + usize::from(b.as_ref().is_ok_and(|created| *created)),
        1
    );
    let error = if a.is_err() {
        a.unwrap_err()
    } else {
        b.unwrap_err()
    };
    assert_eq!(error.code, "organization_member_limit_reached");
    assert_eq!(directory.calls.load(Ordering::SeqCst), 1);
    directory.invites.store(0, Ordering::SeqCst);
    directory.lose.store(true, Ordering::SeqCst);
    assert_eq!(
        joining
            .join("lost", 43, "team", 9, now)
            .await
            .unwrap_err()
            .code,
        "organizations_unavailable"
    );
    assert!(!joining.join("lost", 43, "team", 9, now + 1).await.unwrap());
    let e:Value=sqlx::query_scalar("SELECT data FROM api_github_enrollments WHERE organization_id='team' AND account_id='lost'").fetch_one(&pool).await.unwrap();
    assert!(
        e["memberId"]
            .as_str()
            .unwrap()
            .starts_with("membership-lost-")
    );
    assert_eq!(e["reservedUntil"], 0);
    assert_eq!(directory.calls.load(Ordering::SeqCst), 2);
    let identity = VerifiedIdentity {
        account_id: "one".into(),
        github_user_id: 41,
        login: "one".into(),
        organization_ids: vec![81],
        verification_id: "verified-browser".into(),
    };
    joining.save_verified_identity(&identity).await.unwrap();
    let mut collision = identity.clone();
    collision.account_id = "different-account".into();
    assert_eq!(
        joining
            .save_verified_identity(&collision)
            .await
            .unwrap_err()
            .code,
        "github_identity_already_linked"
    );
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
fn access(actor: &str, role: &str) -> Access {
    Access {
        actor: crate::auth::Principal {
            account_id: actor.into(),
        },
        scope: crate::access::Scope::Organization {
            organization_id: "team".into(),
        },
        owner_id: "organization:team".into(),
        membership: Some(crate::auth::Membership {
            id: format!("membership-{actor}"),
            user_id: actor.into(),
            organization_id: "team".into(),
            status: "active".into(),
            role: crate::auth::MembershipRole { slug: role.into() },
        }),
    }
}
#[tokio::test]
#[ignore = "explicit isolated localhost PostgreSQL"]
async fn managed_rejoin_and_admin_block_restore_preserve_original_membership_rules() {
    let (admin, pool, schema) = database().await;
    let directory = Arc::new(FakeDirectory::new(0));
    let joining = Joining::new(
        pool.clone(),
        directory.clone(),
        Arc::new(FakeRoster),
        crate::access_policy::Accounts::listed(["organization:team".to_owned()]),
    );
    let now = chrono::Utc::now().timestamp_millis();
    let mut prior = member("returning");
    prior.id = "original-membership".into();
    prior.status = "inactive".into();
    directory.members.lock().unwrap().push(prior.clone());
    assert_eq!(
        joining
            .join("returning", 44, "team", 9, now)
            .await
            .unwrap_err()
            .code,
        "organization_access_denied",
        "never self-reactivate a manually removed non-managed membership"
    );
    let e = Enrollment {
        organization_id: "team".into(),
        account_id: "returning".into(),
        github_user_id: 44,
        installation_id: 9,
        github_org_id: 81,
        blocked: false,
        member_id: Some(prior.id.clone()),
        reserved_until: 0,
        revision: "old-enrollment".into(),
    };
    let mut tx = pool.begin().await.unwrap();
    Joining::save(&mut tx, &e).await.unwrap();
    tx.commit().await.unwrap();
    assert!(joining.join("returning", 44, "team", 9, now).await.unwrap());
    let members = directory.members.lock().unwrap().clone();
    assert_eq!(members.len(), 1);
    assert_ne!(members[0].id, "original-membership");
    assert_eq!(
        joining
            .block(&access("ordinary", "member"), "returning")
            .await
            .unwrap_err()
            .code,
        "organization_admin_required"
    );
    let first_incarnation = members[0].id.clone();
    joining
        .block(&access("administrator", "admin"), "returning")
        .await
        .unwrap();
    assert!(
        !directory
            .members
            .lock()
            .unwrap()
            .iter()
            .any(|m| m.id == first_incarnation)
    );
    assert_eq!(
        joining
            .join("returning", 44, "team", 9, now)
            .await
            .unwrap_err()
            .code,
        "organization_access_denied"
    );
    joining
        .restore(&access("administrator", "admin"), "returning")
        .await
        .unwrap();
    assert!(joining.join("returning", 44, "team", 9, now).await.unwrap());
    let rejoined = directory
        .members
        .lock()
        .unwrap()
        .iter()
        .find(|m| m.user_id == "returning")
        .unwrap()
        .clone();
    assert_ne!(
        rejoined.id, first_incarnation,
        "reinviting the same user never restores the previous private-chat binding"
    );
    let mut directory_member = member("directory-user");
    directory_member.status = "inactive".into();
    directory_member.directory_managed = true;
    directory
        .members
        .lock()
        .unwrap()
        .push(directory_member.clone());
    let mut directory_enrollment = e.clone();
    directory_enrollment.account_id = "directory-user".into();
    directory_enrollment.github_user_id = 45;
    directory_enrollment.member_id = Some(directory_member.id);
    let mut tx = pool.begin().await.unwrap();
    Joining::save(&mut tx, &directory_enrollment).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        joining
            .join("directory-user", 45, "team", 9, now)
            .await
            .unwrap_err()
            .code,
        "organization_access_denied"
    );
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
