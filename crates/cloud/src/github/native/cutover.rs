//! Explicit installation handoff; personal OAuth identity stays personal.
use super::*;
pub(crate) struct CutoverProof {
    source: String,
    target: String,
    actor: String,
    actor_epoch: i64,
    actor_version: i64,
    source_epoch: i64,
    target_epoch: Option<i64>,
    installations: Vec<(i64, i64)>,
    verified_at: i64,
}
impl NativeGithub {
    /// Read-only provider verification: never refresh a token while previewing a
    /// cutover, and never mutate authority before every cutover blocker clears.
    pub(crate) async fn prepare_workspace_cutover(
        &self,
        source: &str,
        target: &Access,
    ) -> Result<CutoverProof, ApiError> {
        target.require_workspace_administration()?;
        if source != target.actor.account_id
            || !self.accounts.contains(source)
            || !self.accounts.contains(&target.owner_id)
        {
            return Err(ApiError::forbidden("github_cutover_authority_required"));
        }
        let row=sqlx::query("SELECT epoch,version,sealed_credentials,github_user_id FROM zuse_rust_github_users WHERE actor_id=$1 AND state='connected' AND NOT refresh_uncertain").bind(source).fetch_optional(&self.pool).await?.ok_or_else(reconnect)?;
        let epoch: i64 = row.try_get("epoch")?;
        let version: i64 = row.try_get("version")?;
        let credentials: Credentials = self.open(
            &format!("github-user:{source}:{epoch}"),
            row.try_get("sealed_credentials")?,
        )?;
        if credentials
            .expires_at
            .is_some_and(|end| end <= now() + 60_000)
        {
            return Err(ApiError::conflict("github_cutover_fresh_login_required"));
        }
        let profile = self.get("/user", &credentials.access_token).await?;
        if profile["id"].as_i64().filter(|id| *id > 0).is_none()
            || profile["id"].as_i64() != row.try_get::<Option<i64>, _>("github_user_id")?
        {
            return Err(reconnect());
        }
        let source_access = Access {
            actor: target.actor.clone(),
            scope: crate::access::Scope::Personal,
            owner_id: source.into(),
            membership: None,
        };
        let installations:Vec<(i64,i64)>=sqlx::query_as("SELECT installation_id,revision FROM zuse_rust_github_installations WHERE owner_id=$1 ORDER BY installation_id").bind(source).fetch_all(&self.pool).await?;
        for (id, _) in &installations {
            let state:String=sqlx::query_scalar("SELECT state FROM zuse_rust_github_installations WHERE owner_id=$1 AND installation_id=$2").bind(source).bind(id).fetch_one(&self.pool).await?;
            if state == "removed" {
                continue;
            }
            let metadata = self
                .installation(*id)
                .await?
                .ok_or_else(|| ApiError::conflict("github_cutover_installation_unavailable"))?;
            if self
                .installation_access(
                    &source_access,
                    &metadata,
                    &profile,
                    &credentials.access_token,
                )
                .await?
                .is_some()
            {
                return Err(ApiError::forbidden(
                    "github_cutover_installation_admin_required",
                ));
            }
        }
        let destination: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM zuse_rust_github_installations WHERE owner_id=$1",
        )
        .bind(&target.owner_id)
        .fetch_one(&self.pool)
        .await?;
        if destination > 0 {
            return Err(ApiError::conflict("github_cutover_destination_not_empty"));
        }
        let source_epoch: i64 =
            sqlx::query_scalar("SELECT epoch FROM zuse_rust_github_scopes WHERE owner_id=$1")
                .bind(source)
                .fetch_one(&self.pool)
                .await?;
        let target_epoch: Option<i64> =
            sqlx::query_scalar("SELECT epoch FROM zuse_rust_github_scopes WHERE owner_id=$1")
                .bind(&target.owner_id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(CutoverProof {
            source: source.into(),
            target: target.owner_id.clone(),
            actor: source.into(),
            actor_epoch: epoch,
            actor_version: version,
            source_epoch,
            target_epoch,
            installations,
            verified_at: now(),
        })
    }
}
impl CutoverProof {
    pub(crate) fn installation_ids(&self) -> Vec<i64> {
        self.installations.iter().map(|(id, _)| *id).collect()
    }
    pub(crate) async fn apply(
        self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    ) -> Result<(), ApiError> {
        if now() - self.verified_at > 60_000 {
            return Err(ApiError::conflict("github_cutover_verification_expired"));
        }
        for owner in [&self.source, &self.target] {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("github-scope:{owner}"))
                .execute(&mut **tx)
                .await?;
        }
        let scopes:Vec<(String,i64)>=sqlx::query_as("SELECT owner_id,epoch FROM zuse_rust_github_scopes WHERE owner_id=ANY($1) ORDER BY owner_id FOR UPDATE").bind(vec![&self.source,&self.target]).fetch_all(&mut **tx).await?;
        if scopes
            .iter()
            .find(|(o, _)| o == &self.source)
            .map(|(_, e)| *e)
            != Some(self.source_epoch)
            || scopes
                .iter()
                .find(|(o, _)| o == &self.target)
                .map(|(_, e)| *e)
                != self.target_epoch
        {
            return Err(ApiError::conflict("github_cutover_authority_changed"));
        }
        let actor:Option<(i64,i64,String,bool)>=sqlx::query_as("SELECT epoch,version,state,refresh_uncertain FROM zuse_rust_github_users WHERE actor_id=$1 FOR UPDATE").bind(&self.actor).fetch_optional(&mut **tx).await?;
        let source:Vec<(i64,i64)>=sqlx::query_as("SELECT installation_id,revision FROM zuse_rust_github_installations WHERE owner_id=$1 ORDER BY installation_id FOR UPDATE").bind(&self.source).fetch_all(&mut **tx).await?;
        let target: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM zuse_rust_github_installations WHERE owner_id=$1",
        )
        .bind(&self.target)
        .fetch_one(&mut **tx)
        .await?;
        if actor
            != Some((
                self.actor_epoch,
                self.actor_version,
                "connected".into(),
                false,
            ))
            || source != self.installations
            || target != 0
        {
            return Err(ApiError::conflict("github_cutover_authority_changed"));
        }
        let inserted=sqlx::query("INSERT INTO zuse_rust_github_scopes(owner_id,epoch) VALUES($1,0) ON CONFLICT DO NOTHING").bind(&self.target).execute(&mut **tx).await?;
        if self.target_epoch.is_none() && inserted.rows_affected() != 1 {
            return Err(ApiError::conflict("github_cutover_authority_changed"));
        }
        sqlx::query("UPDATE zuse_rust_github_installations SET owner_id=$2,revision=revision+1,observation_id=NULL,updated_at=$3 WHERE owner_id=$1").bind(&self.source).bind(&self.target).bind(now()).execute(&mut **tx).await?;
        sqlx::query("UPDATE zuse_rust_github_scopes SET epoch=epoch+1 WHERE owner_id=ANY($1)")
            .bind(vec![&self.source, &self.target])
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE zuse_rust_github_operations SET phase='cancelled',sealed_pending=NULL WHERE owner_id=ANY($1) AND phase NOT IN ('complete','cancelled','failed')").bind(vec![&self.source,&self.target]).execute(&mut **tx).await?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn github_cutover_checks_fresh_admin_epochs_and_keeps_personal_oauth() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("github_cutover_{}", uuid::Uuid::new_v4().simple());
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let mut url = reqwest::Url::parse(&url).unwrap();
        url.query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        let pool = PgPool::connect(url.as_str()).await.unwrap();
        sqlx::raw_sql(include_str!("../../../migrations/0015_github.sql"))
            .execute(&pool)
            .await
            .unwrap();
        let mut fixture = super::super::admission_fixture::connected(&pool, "alice", "alice").await;
        Arc::get_mut(&mut fixture.github).unwrap().accounts =
            crate::access_policy::Accounts::listed(["alice".into(), "organization:team".into()]);
        let access = Access {
            actor: crate::auth::Principal {
                account_id: "alice".into(),
            },
            scope: crate::access::Scope::Organization {
                organization_id: "team".into(),
            },
            owner_id: "organization:team".into(),
            membership: Some(crate::auth::Membership {
                id: "member-one".into(),
                user_id: "alice".into(),
                organization_id: "team".into(),
                status: "active".into(),
                role: crate::auth::MembershipRole {
                    slug: "admin".into(),
                },
            }),
        };
        let original: String = sqlx::query_scalar(
            "SELECT sealed_credentials FROM zuse_rust_github_users WHERE actor_id='alice'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut member = access.clone();
        member.membership.as_mut().unwrap().role.slug = "member".into();
        assert!(
            fixture
                .github
                .prepare_workspace_cutover("alice", &member)
                .await
                .is_err()
        );
        let proof = fixture
            .github
            .prepare_workspace_cutover("alice", &access)
            .await
            .unwrap();
        sqlx::query("UPDATE zuse_rust_github_users SET version=version+1 WHERE actor_id='alice'")
            .execute(&pool)
            .await
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        assert!(proof.apply(&mut tx).await.is_err());
        tx.rollback().await.unwrap();
        let source: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM zuse_rust_github_installations WHERE owner_id='alice'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(source, 1);
        let proof = fixture
            .github
            .prepare_workspace_cutover("alice", &access)
            .await
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        proof.apply(&mut tx).await.unwrap();
        tx.commit().await.unwrap();
        let target: (String, i64) =
            sqlx::query_as("SELECT owner_id,revision FROM zuse_rust_github_installations")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(target, ("organization:team".into(), 2));
        let preserved: String = sqlx::query_scalar(
            "SELECT sealed_credentials FROM zuse_rust_github_users WHERE actor_id='alice'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(preserved, original);
        drop(fixture);
        pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
}
