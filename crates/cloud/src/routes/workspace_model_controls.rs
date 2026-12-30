//! Model routing preferences contain no secrets. Gateway requests pin freshly
//! validated public DNS answers and never follow redirects or use ambient proxies.
use super::*;
use std::net::{IpAddr, SocketAddr};
pub(crate) fn public_gateway_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 192 && b == 88 && c == 99)
                || (a == 198 && (b == 18 || b == 19)))
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            (0x2000..0x4000).contains(&s[0])
                && s[0] != 0x2002
                && s[0] != 0x3ffe
                && s[0] != 0x3fff
                && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
        }
    }
}
pub(crate) async fn gateway(
    endpoint: &str,
    op: &str,
) -> Result<(reqwest::Client, String), ApiError> {
    let mut url = reqwest::Url::parse(endpoint)
        .map_err(|_| ApiError::bad_request("invalid_model_gateway"))?;
    if endpoint.len() > 2048
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return Err(ApiError::bad_request("invalid_model_gateway"));
    }
    let host = url
        .host_str()
        .ok_or_else(|| ApiError::bad_request("invalid_model_gateway"))?
        .to_owned();
    let addresses: Vec<SocketAddr> = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio::net::lookup_host((host.as_str(), 443)),
    )
    .await
    .map_err(|_| ApiError::unavailable("model_gateway_dns_unavailable"))?
    .map_err(|_| ApiError::unavailable("model_gateway_dns_unavailable"))?
    .take(32)
    .collect();
    if addresses.is_empty()
        || addresses
            .iter()
            .any(|address| !public_gateway_ip(address.ip()))
    {
        return Err(ApiError::forbidden("model_gateway_private_destination"));
    }
    let suffix = match op {
        "messages" => "messages",
        "count-tokens" => "messages/count_tokens",
        "responses" => "responses",
        "chat-completions" => "chat/completions",
        "models" => "models",
        _ => return Err(ApiError::bad_request("invalid_native_model_operation")),
    };
    url.set_path(&format!("{}/{}", url.path().trim_end_matches('/'), suffix));
    let http = reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&host, &addresses)
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(1800))
        .build()
        .map_err(|_| ApiError::unavailable("model_gateway_unavailable"))?;
    Ok((http, url.into()))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PolicyUpdate {
    expected_revision: i64,
    allow_personal_keys: bool,
    allowed_models: Vec<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PreferenceUpdate {
    scope: String,
    priority: i32,
    allowed_models: Vec<String>,
    endpoint: Option<String>,
    protocol: Option<String>,
}
fn valid_models(models: &[String]) -> bool {
    models.len() <= 256
        && models.iter().all(|model| {
            !model.is_empty()
                && model.len() <= 200
                && model.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/')
                })
        })
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/workspace/model-policy",
            get(policy_get).put(policy_put),
        )
        .route("/v1/workspace/model-preferences", get(preferences_get))
        .route(
            "/v1/workspace/model-preferences/{connection}",
            axum::routing::put(preferences_put),
        )
        .layer(DefaultBodyLimit::max(32 * 1024))
}
async fn policy_get(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let org = access
        .owner_id
        .strip_prefix("organization:")
        .ok_or_else(|| ApiError::bad_request("workspace_scope_required"))?;
    Ok(Json(policy_read(&state.store, &access, org).await?))
}
/// The saved policy. Callers who may edit it also get `creditCatalog`: every
/// Zuse-credit model the plan offers, in the `CLOUD_CONTEXT` catalog shape.
/// The run-time catalogs are already narrowed by this policy, so without it
/// an editor could never allow an excluded credit model again.
pub(crate) async fn policy_read(
    store: &crate::store::Store,
    access: &crate::access::Access,
    org: &str,
) -> Result<Value, ApiError> {
    let editor = access
        .workspace_role()
        .is_some_and(zuse_protocol::workspace_account::WorkspaceRole::can_manage);
    let offer = match store.inference.as_ref().filter(|_| editor) {
        Some(inference) => Some((inference, inference.covered(&access.owner_id).await)),
        None => None,
    };
    let mut connection = store.pool.acquire().await?;
    let mut policy = policy_in(&mut connection, org).await?;
    if let Some((inference, plan)) = offer
        && let Some(credits) = inference
            .policy_catalog(&mut connection, &access.owner_id, &plan)
            .await?
    {
        policy["creditCatalog"] = json!({ "providers": [credits] });
    }
    Ok(policy)
}
pub(crate) async fn policy(pool: &sqlx::PgPool, org: &str) -> Result<Value, ApiError> {
    policy_in(&mut *pool.acquire().await?, org).await
}
pub(crate) async fn policy_in(
    connection: &mut sqlx::PgConnection,
    org: &str,
) -> Result<Value, ApiError> {
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_workspace_model_policy') IS NOT NULL")
            .fetch_one(&mut *connection)
            .await?;
    if !installed {
        return Ok(json!({"revision":0,"allowPersonalKeys":true,"allowedModels":[]}));
    }
    Ok(sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('revision',revision,'allowPersonalKeys',allow_personal_keys,'allowedModels',allowed_models) FROM zuse_workspace_model_policy WHERE organization_id=$1").bind(org).fetch_optional(connection).await?.unwrap_or_else(||json!({"revision":0,"allowPersonalKeys":true,"allowedModels":[]})))
}
async fn policy_put(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PolicyUpdate>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let org = access
        .owner_id
        .strip_prefix("organization:")
        .ok_or_else(|| ApiError::bad_request("workspace_scope_required"))?;
    if body.expected_revision < 0 || !valid_models(&body.allowed_models) {
        return Err(ApiError::bad_request("invalid_model_policy"));
    }
    let pool = state
        .store
        .workspace_writer
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68150))")
        .bind(org)
        .execute(&mut *tx)
        .await?;
    let revision: Option<i64> = sqlx::query_scalar(
        "SELECT revision FROM zuse_workspace_model_policy WHERE organization_id=$1 FOR UPDATE",
    )
    .bind(org)
    .fetch_optional(&mut *tx)
    .await?;
    if revision.unwrap_or(0) != body.expected_revision {
        return Err(ApiError::conflict("model_policy_revision_changed"));
    }
    sqlx::query("INSERT INTO zuse_workspace_model_policy(organization_id,revision,allow_personal_keys,allowed_models,updated_by,updated_at) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(organization_id) DO UPDATE SET revision=EXCLUDED.revision,allow_personal_keys=EXCLUDED.allow_personal_keys,allowed_models=EXCLUDED.allowed_models,updated_by=EXCLUDED.updated_by,updated_at=EXCLUDED.updated_at").bind(org).bind(body.expected_revision+1).bind(body.allow_personal_keys).bind(json!(body.allowed_models)).bind(&access.actor.account_id).bind(chrono::Utc::now().timestamp_millis()).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(policy(pool, org).await?))
}
async fn preferences_get(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('connectionId',c.connection_id,'agent',c.agent,'owner',CASE WHEN c.member_id IS NOT NULL THEN 'personal' ELSE 'workspace' END,'priority',coalesce(p.priority,0),'allowedModels',coalesce(p.allowed_models,'[]'::jsonb),'endpoint',p.endpoint,'protocol',p.protocol) FROM cloud_agent_connections c LEFT JOIN zuse_workspace_model_connection_preferences p ON p.owner_id=c.owner_id AND p.connection_id=c.connection_id WHERE c.owner_id IN($1,$2) AND (c.member_id IS NULL OR c.member_id=$1) AND c.method='api-key' AND c.state='connected' ORDER BY (c.member_id IS NOT NULL) DESC,coalesce(p.priority,0),c.created_at,c.connection_id").bind(&access.actor.account_id).bind(&access.owner_id).fetch_all(&state.store.pool).await?;
    Ok(Json(json!({"connections":rows})))
}
async fn preferences_put(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(connection): Path<String>,
    Json(body): Json<PreferenceUpdate>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Membership).await?;
    // `personal` is the member's own key: a legacy personal row or their
    // member connection in this workspace. `workspace` is a shared key.
    let (owner, member) = match body.scope.as_str() {
        "personal" => (None, Some(access.actor.account_id.as_str())),
        "workspace" => {
            access.require_workspace_administration()?;
            (Some(access.owner_id.as_str()), None)
        }
        _ => return Err(ApiError::bad_request("invalid_model_connection_scope")),
    };
    let owner: Option<String> = sqlx::query_scalar("SELECT owner_id FROM cloud_agent_connections WHERE connection_id=$1 AND owner_id IN($2,$3) AND member_id IS NOT DISTINCT FROM $4 AND ($5::text IS NULL OR owner_id=$5)")
        .bind(&connection).bind(&access.actor.account_id).bind(&access.owner_id).bind(member).bind(owner)
        .fetch_optional(&state.store.pool).await?;
    let owner = &owner.ok_or_else(|| ApiError::not_found("model_connection_not_found"))?;
    if !valid_models(&body.allowed_models) || body.endpoint.is_some() != body.protocol.is_some() {
        return Err(ApiError::bad_request("invalid_model_preferences"));
    }
    if let Some(endpoint) = &body.endpoint {
        let protocol = body.protocol.as_deref().unwrap();
        gateway(endpoint, protocol).await?;
    }
    let control = state
        .store
        .connections
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_agent_connection_writes_disabled"))?;
    let agent:Option<String>=sqlx::query_scalar("SELECT agent FROM cloud_agent_connections WHERE owner_id=$1 AND connection_id=$2 AND method='api-key' AND state='connected'").bind(owner).bind(&connection).fetch_optional(&control.pool).await?;
    let agent = agent.ok_or_else(|| ApiError::not_found("model_connection_not_found"))?;
    control.native_api_key(owner, &connection, &agent).await?;
    let mut tx = control.pool.begin().await?;
    sqlx::query("SELECT authority_epoch FROM cloud_agent_connections WHERE owner_id=$1 AND connection_id=$2 FOR UPDATE").bind(owner).bind(&connection).fetch_one(&mut *tx).await?;
    sqlx::query("INSERT INTO zuse_workspace_model_connection_preferences(owner_id,connection_id,priority,allowed_models,endpoint,protocol) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(owner_id,connection_id) DO UPDATE SET priority=EXCLUDED.priority,allowed_models=EXCLUDED.allowed_models,endpoint=EXCLUDED.endpoint,protocol=EXCLUDED.protocol").bind(owner).bind(&connection).bind(body.priority).bind(json!(body.allowed_models)).bind(body.endpoint).bind(body.protocol).execute(&mut *tx).await?;
    sqlx::query("UPDATE cloud_agent_connections SET authority_epoch=authority_epoch+1,version=version+1 WHERE owner_id=$1 AND connection_id=$2").bind(owner).bind(&connection).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"updated":true})))
}
pub(crate) async fn model_allowed(
    pool: &sqlx::PgPool,
    workspace: &str,
    owner: &str,
    connection: &str,
    model: &str,
) -> Result<bool, ApiError> {
    model_allowed_on(
        &mut *pool.acquire().await?,
        workspace,
        owner,
        connection,
        model,
    )
    .await
}
pub(crate) async fn model_allowed_on(
    db: &mut sqlx::PgConnection,
    workspace: &str,
    owner: &str,
    connection: &str,
    model: &str,
) -> Result<bool, ApiError> {
    let Some(org) = workspace.strip_prefix("organization:") else {
        return Ok(false);
    };
    let policy = policy_in(db, org).await?;
    if owner != workspace && policy["allowPersonalKeys"] == false {
        return Ok(false);
    }
    let workspace_allowed = policy["allowedModels"]
        .as_array()
        .is_none_or(|models| models.is_empty() || models.iter().any(|m| m == model));
    if !workspace_allowed {
        return Ok(false);
    }
    let installed: bool = sqlx::query_scalar(
        "SELECT to_regclass('zuse_workspace_model_connection_preferences') IS NOT NULL",
    )
    .fetch_one(&mut *db)
    .await?;
    if !installed {
        return Ok(true);
    }
    let allowed:Option<Value>=sqlx::query_scalar("SELECT allowed_models FROM zuse_workspace_model_connection_preferences WHERE owner_id=$1 AND connection_id=$2").bind(owner).bind(connection).fetch_optional(&mut *db).await?;
    Ok(allowed
        .as_ref()
        .and_then(Value::as_array)
        .is_none_or(|models| models.is_empty() || models.iter().any(|m| m == model)))
}
/// Raw provider grants cannot enforce a model allowlist or gateway destination.
/// Such keys must use the server inference proxy, which validates every request.
pub(crate) async fn require_raw_grant_policy(
    pool: &sqlx::PgPool,
    workspace: &str,
    owner: &str,
    connection: &str,
) -> Result<(), ApiError> {
    let Some(org) = workspace.strip_prefix("organization:") else {
        return Ok(());
    };
    let method: Option<String> = sqlx::query_scalar(
        "SELECT method FROM cloud_agent_connections WHERE owner_id=$1 AND connection_id=$2",
    )
    .bind(owner)
    .bind(connection)
    .fetch_optional(pool)
    .await?;
    if method.as_deref() != Some("api-key") {
        return Ok(());
    }
    if owner.starts_with("organization:") {
        return Err(ApiError::forbidden("workspace_model_proxy_required"));
    }
    let policy = policy(pool, org).await?;
    if owner != workspace && policy["allowPersonalKeys"] == false {
        return Err(ApiError::forbidden("workspace_personal_keys_disabled"));
    }
    if policy["allowedModels"]
        .as_array()
        .is_some_and(|m| !m.is_empty())
    {
        return Err(ApiError::forbidden("workspace_model_proxy_required"));
    }
    let installed: bool = crate::db::schema::present(
        pool,
        "SELECT to_regclass('zuse_workspace_model_connection_preferences') IS NOT NULL",
    )
    .await?;
    if installed {
        let restricted:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_workspace_model_connection_preferences WHERE owner_id=$1 AND connection_id=$2 AND (endpoint IS NOT NULL OR allowed_models<>'[]'::jsonb))").bind(owner).bind(connection).fetch_one(pool).await?;
        if restricted {
            return Err(ApiError::forbidden("workspace_model_proxy_required"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL"]
    async fn policy_editors_see_credit_models_the_policy_excludes() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        let mut scoped = reqwest::Url::parse(&url).unwrap();
        assert!(matches!(
            scoped.host_str(),
            Some("127.0.0.1" | "localhost" | "::1")
        ));
        let schema = format!("policy_catalog_{}", uuid::Uuid::new_v4().simple());
        let admin = sqlx::PgPool::connect(&url).await.unwrap();
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        scoped
            .query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        crate::inference::tests::subscription_fixture(&pool).await;
        crate::inference::tests::fixture_subscription(&pool, "organization:team", "cloud", now)
            .await;
        sqlx::raw_sql("CREATE TABLE zuse_workspace_model_policy(organization_id text PRIMARY KEY, revision bigint, allow_personal_keys boolean, allowed_models jsonb)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_workspace_model_policy VALUES('team',1,true,'[\"managed/fixture/a\"]')").execute(&pool).await.unwrap();
        let model = |id: &str, label: &str| crate::inference::Model {
            id: id.into(),
            upstream: None,
            label: label.into(),
            context_window_tokens: 10_000,
            max_output_tokens: 100,
            input_micros_per_million: 1_000_000,
            output_micros_per_million: 2_000_000,
            price_version: "v1".into(),
            reasoning: vec![],
            plan_only: false,
            images: false,
            cache: None,
        };
        let store = crate::store::Store::from_pool(pool.clone()).with_inference(
            crate::inference::Inference::new(
                "fixture-key".into(),
                vec![model("fixture/a", "A"), model("fixture/b", "B")],
                None,
            )
            .unwrap(),
            pool.clone(),
        );
        let access = |role: &str| crate::access::Access {
            actor: crate::auth::Principal {
                account_id: "alice".into(),
            },
            scope: crate::access::Scope::Organization {
                organization_id: "team".into(),
            },
            owner_id: "organization:team".into(),
            membership: Some(crate::auth::Membership {
                id: "membership".into(),
                user_id: "alice".into(),
                organization_id: "team".into(),
                status: "active".into(),
                role: crate::auth::MembershipRole { slug: role.into() },
            }),
        };
        let ids = |catalog: &Value| -> Vec<String> {
            catalog["providers"][0]["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m["id"].as_str().map(str::to_owned))
                .collect()
        };

        let read = policy_read(&store, &access("admin"), "team").await.unwrap();
        assert_eq!(read["allowedModels"], json!(["managed/fixture/a"]));
        assert_eq!(read["creditCatalog"]["providers"][0]["id"], "zuse");
        assert_eq!(
            ids(&read["creditCatalog"]),
            ["managed/fixture/a", "managed/fixture/b"]
        );
        let member = policy_read(&store, &access("member"), "team")
            .await
            .unwrap();
        assert!(member.get("creditCatalog").is_none());

        // Chats still run only what the policy allows.
        let inference = store.inference.as_ref().unwrap();
        let plan = inference.covered("organization:team").await;
        let running = inference
            .launch_catalog(
                &mut *pool.acquire().await.unwrap(),
                "organization:team",
                &plan,
            )
            .await
            .unwrap()
            .catalog
            .unwrap();
        assert_eq!(
            running
                .models
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["managed/fixture/a"]
        );
        drop(pool);
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
    }
    #[tokio::test]
    async fn gateway_rejects_local_and_untrusted_urls_before_connecting() {
        for endpoint in [
            "http://example.com/v1",
            "https://user:secret@example.com/v1",
            "https://example.com:8443/v1",
            "https://example.com/v1?key=secret",
            "https://example.com/v1#fragment",
            "https://127.0.0.1/v1",
            "https://169.254.169.254/latest",
        ] {
            assert!(gateway(endpoint, "responses").await.is_err(), "{endpoint}");
        }
    }
    #[test]
    fn private_and_encoded_gateway_destinations_are_not_public() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "169.254.169.254",
            "100.64.1.2",
            "198.18.0.1",
            "192.0.2.1",
            "::1",
            "::ffff:127.0.0.1",
            "fc00::1",
            "fe80::1",
            "2001:db8::1",
            "2002:7f00:1::1",
        ] {
            assert!(!public_gateway_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "1.1.1.1", "2606:4700::1111"] {
            assert!(public_gateway_ip(ip.parse().unwrap()));
        }
    }
}
