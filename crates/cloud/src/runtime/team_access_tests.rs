//! TEAM-1 for the runtime's own gates: commands from a member (`scope_actor`)
//! and cloud previews (`preview_subjects`) admit every team the member
//! actively belongs to. No static organization list exists to consult.
use super::*;
use crate::auth::{Identity, Membership, MembershipRole, Principal};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};

struct Directory;
fn row(user: &str, org: &str) -> Membership {
    Membership {
        id: format!("m-{user}-{org}"),
        user_id: user.into(),
        organization_id: org.into(),
        status: "active".into(),
        role: MembershipRole {
            slug: "member".into(),
        },
    }
}
fn rows() -> Vec<Membership> {
    vec![
        row("alice", "team-setup"),
        row("alice", "team-workos"),
        row("carol", "team-workos"),
    ]
}
#[async_trait::async_trait]
impl Identity for Directory {
    async fn verify(&self, _: &str) -> Result<Principal, ApiError> {
        unreachable!()
    }
    async fn membership(&self, actor: &str, org: &str) -> Result<Membership, ApiError> {
        rows()
            .into_iter()
            .find(|m| m.user_id == actor && m.organization_id == org)
            .ok_or_else(|| ApiError::forbidden("organization_access_denied"))
    }
    async fn organization_members(&self, org: &str) -> Result<Vec<Membership>, ApiError> {
        Ok(rows()
            .into_iter()
            .filter(|m| m.organization_id == org)
            .collect())
    }
}

async fn control(enabled: bool) -> (PgPool, PgPool, String, RuntimeControl) {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("team_access_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let search = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .after_connect(move |c, _| {
            let search = search.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={search}"))
                    .execute(c)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    // Deliberately no `zuse_workspace_provisioning`: access must not depend
    // on whether the team was created through setup.
    sqlx::raw_sql("CREATE TABLE api_github_enrollments(organization_id text,account_id text,installation_id bigint,data jsonb);CREATE TABLE api_github_join_policies(organization_id text,installation_id bigint,data jsonb)").execute(&pool).await.unwrap();
    let signer = ed25519_dalek::SigningKey::from_bytes(&[72; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([72;32]),"x":B64.encode(signer.verifying_key().as_bytes())});
    let control = RuntimeControl::from_pool(
        pool.clone(),
        MasterKey::parse(&B64.encode([71; 32])).unwrap(),
        TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test").unwrap(),
    );
    control
        .configure_scope_authority(Arc::new(Directory), None, enabled)
        .unwrap();
    (admin, pool, schema, control)
}

fn shared_with_team(org: &str) -> Value {
    json!({"account_id":format!("organization:{org}"),"request_config":{"sharingPolicy":{"audience":"organization","permission":"view","creatorSubject":"alice","creatorMembershipId":format!("m-alice-{org}"),"grants":[],"revision":1}}})
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn runtime_gates_admit_every_team_the_member_belongs_to() {
    let (admin, pool, schema, control) = control(true).await;
    for org in ["team-setup", "team-workos"] {
        let owner = format!("organization:{org}");
        let access = control
            .scope_actor(&owner, "alice")
            .await
            .unwrap_or_else(|e| panic!("{org}: {}", e.code));
        assert_eq!(access.owner_id, owner);
        let subjects = control
            .preview_subjects(&shared_with_team(org))
            .await
            .unwrap_or_else(|e| panic!("{org}: {}", e.code));
        assert!(
            subjects.contains(&"alice".to_owned()),
            "{org}: {subjects:?}"
        );
    }
    let subjects = control
        .preview_subjects(&shared_with_team("team-workos"))
        .await
        .unwrap();
    assert_eq!(subjects, ["alice", "carol"]);
    // Not a member: refused.
    let error = control
        .scope_actor("organization:team-setup", "carol")
        .await
        .err()
        .unwrap();
    assert_eq!(error.code, "organization_access_denied");
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn runtime_gates_refuse_every_team_while_organization_workspaces_are_off() {
    let (admin, pool, schema, control) = control(false).await;
    for org in ["team-setup", "team-workos"] {
        let owner = format!("organization:{org}");
        let error = control.scope_actor(&owner, "alice").await.err().unwrap();
        assert_eq!(error.code, "organization_workspaces_disabled");
        let error = control
            .preview_subjects(&shared_with_team(org))
            .await
            .err()
            .unwrap();
        assert_eq!(error.code, "organization_workspaces_disabled");
    }
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}
