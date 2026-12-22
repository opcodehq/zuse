//! Account-owned credential records. Pending input is encrypted before durable admission.
use crate::{crypto::MasterKey, error::ApiError, store::Store};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use zeroize::Zeroizing;
use zuse_protocol::cloud_connections::*;
pub(crate) mod advertised;
pub mod credentials;
pub mod discovery;
pub mod due;
mod model_controls;
mod reconfiguration;
mod refresh_journal;
pub mod renewal;
pub mod worker;

pub struct ConnectionControl {
    pub(crate) pool: PgPool,
    pub(crate) master: Arc<MasterKey>,
    pub(crate) accounts: crate::access_policy::Accounts,
    refresh_gates: tokio::sync::Mutex<
        std::collections::HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>,
    >,
}
/// How long a sign-in that never connected is still mentioned to the
/// person who tried it.
const FAILED_SIGN_IN_SHOWN_FOR: i64 = 60 * 60_000;
fn unavailable() -> ApiError {
    ApiError::unavailable("cloud_agent_connection_unavailable")
}
/// How long a login may wait for the user. A Google sign-in is one page and
/// one pasted code; its temporary home on the server never outlives this.
fn login_lifetime(method: ConnectionMethod) -> i64 {
    if method == ConnectionMethod::GoogleSignIn {
        5 * 60_000
    } else {
        15 * 60_000
    }
}
/// How a person working in a workspace holds one connection row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holding {
    /// Their own connection: a member connection in this workspace, or one of
    /// their rows from their legacy personal space (old pins keep working).
    Own,
    /// A shared connection the workspace's admins set up for every member.
    Shared,
    /// Another member's connection, or another workspace's.
    Other,
}

/// How `actor`, working in the workspace owned by `account`, holds the row
/// owned by (`owner`, `member`). `member` is `None` for a shared row.
pub fn holding(owner: &str, member: Option<&str>, account: &str, actor: &str) -> Holding {
    let person = !actor.is_empty() && !actor.starts_with("organization:");
    if person && (owner == account || owner == actor) && member == Some(actor) {
        return Holding::Own;
    }
    // A personal-space row written before rows named their member.
    if person && owner == actor && member.is_none() {
        return Holding::Own;
    }
    if owner == account && member.is_none() {
        return Holding::Shared;
    }
    Holding::Other
}

/// A chat started by `actor` in the workspace owned by `account` may use its
/// starter's own connections and the workspace's shared ones. A member-only
/// login (Antigravity) is never shared: only its member's own chats and
/// turns use it.
pub fn connection_usable(
    agent: &str,
    owner: &str,
    member: Option<&str>,
    account: &str,
    actor: &str,
) -> bool {
    match holding(owner, member, account, actor) {
        Holding::Own => true,
        Holding::Shared => !zuse_protocol::cloud_computers::AgentId::member_only_id(agent),
        Holding::Other => false,
    }
}

/// The member a stored connection belongs to; `None` for a shared one (or a
/// row that does not exist, which every caller then refuses on its own).
pub(crate) async fn connection_member(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    id: &str,
) -> Result<Option<String>, ApiError> {
    let member: Option<Option<String>> = sqlx::query_scalar(
        "SELECT member_id FROM cloud_agent_connections WHERE owner_id=$1 AND connection_id=$2",
    )
    .bind(owner)
    .bind(id)
    .fetch_optional(connection)
    .await?;
    Ok(member.flatten())
}

/// The error for a row the chat's starter may not use.
pub(crate) fn not_usable(agent: &str) -> ApiError {
    if zuse_protocol::cloud_computers::AgentId::member_only_id(agent) {
        ApiError::forbidden("agent_connection_personal_only")
    } else {
        ApiError::forbidden("agent_connection_not_owned")
    }
}

/// The member a new connection belongs to. In an organization workspace a
/// shared request (API keys only, checked by the route) has none; in a
/// legacy personal space every row is the account's own.
fn new_member<'a>(
    owner: &str,
    actor: &'a str,
    request: Option<ConnectionOwner>,
    method: ConnectionMethod,
) -> Option<&'a str> {
    let shared = request.unwrap_or(ConnectionOwner::default_for(method)) == ConnectionOwner::Shared;
    (!(shared && owner.starts_with("organization:"))).then_some(actor)
}

fn public(row: Value) -> Result<AgentConnection, ApiError> {
    let mut result: AgentConnection = serde_json::from_value(json!({"connectionId":row["connection_id"],"agent":row["agent"],"method":row["method"],"state":row["state"],"accountLabel":row["account_label"],"expiresAt":row["expires_at"],"version":row["version"],"errorCode":row["last_error_code"],"credentialUpdate":row["credential_update"],"credentialUpdateKey":row["credential_update_key"]})).map_err(|_|unavailable())?;
    result.owner = Some(if row["member_id"].is_string() {
        ConnectionOwner::Member
    } else {
        ConnectionOwner::Shared
    });
    if result.credential_update.as_ref().is_some_and(|operation| {
        matches!(
            operation.state,
            LoginState::Queued | LoginState::Authorizing
        )
    }) {
        result.state = ConnectionState::Pending;
    }
    Ok(result)
}
impl ConnectionControl {
    /// Read-only deployment check: never claims or advances a user's login.
    pub async fn ready(&self) -> Result<(), ApiError> {
        sqlx::query("SELECT rotation_id,phase,result_ciphertext FROM zuse_rust_credential_rotations LIMIT 0").execute(&self.pool).await?;
        sqlx::query("SELECT connection_id,authority_epoch,refresh_lease_id,member_id FROM cloud_agent_connections LIMIT 0")
            .execute(&self.pool).await?;
        sqlx::query("SELECT operation_id,actor_id,lease_id FROM cloud_auth_operations LIMIT 0")
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub fn from_pool(
        pool: PgPool,
        master: MasterKey,
        accounts: impl Into<crate::access_policy::Accounts>,
    ) -> Self {
        Self {
            pool,
            master: Arc::new(master),
            accounts: accounts.into(),
            refresh_gates: Default::default(),
        }
    }
    fn allowed(&self, owner: &str) -> Result<(), ApiError> {
        if self.accounts.contains(owner) {
            Ok(())
        } else {
            Err(ApiError::forbidden(
                "cloud_agent_connection_writes_disabled",
            ))
        }
    }
    pub async fn configure(
        &self,
        owner: &str,
        actor: &str,
        mut request: ConfigureConnection,
        now: i64,
    ) -> Result<AgentConnection, ApiError> {
        self.allowed(owner)?;
        let input = Zeroizing::new(std::mem::take(&mut request.secret));
        let secret = Zeroizing::new(request.method.normalize_secret(request.agent, &input));
        if request.method.interactive()
            || !request.method.supported(request.agent)
            || !(8..=32768).contains(&secret.len())
            || secret.contains(['\n', '\r', '\0'])
            || request.idempotency_key.is_empty()
            || request.idempotency_key.len() > 200
        {
            return Err(ApiError::bad_request("invalid_agent_connection"));
        }
        if request.connection_id.is_some() {
            return self
                .configure_existing(owner, actor, &request, &secret, now)
                .await;
        }
        if !request
            .owner
            .unwrap_or(ConnectionOwner::default_for(request.method))
            .allows(request.method)
        {
            return Err(ApiError::bad_request("shared_connections_must_be_api_keys"));
        }
        let member = new_member(owner, actor, request.owner, request.method);
        let digest = self.master.digest_api(
            &format!(
                "agent-connection:{owner}:{}:{}",
                request.agent.as_str(),
                request.method.as_str()
            ),
            &secret,
        );
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("connection:{owner}:{}", request.idempotency_key))
            .execute(&mut *tx)
            .await?;
        let prior:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(c) FROM cloud_agent_connections c WHERE owner_id=$1 AND idempotency_key=$2 FOR UPDATE").bind(owner).bind(&request.idempotency_key).fetch_optional(&mut *tx).await?;
        if let Some(prior) = prior {
            // Another member's request never answers this one.
            if prior["request_digest"] != digest || prior["member_id"].as_str() != member {
                return Err(ApiError::conflict("agent_connection_idempotency_conflict"));
            }
            tx.commit().await?;
            return public(prior);
        }
        let prior_operation:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cloud_auth_operations WHERE owner_id=$1 AND idempotency_key=$2)").bind(owner).bind(format!("verify:{}",request.idempotency_key)).fetch_one(&mut *tx).await?;
        if prior_operation {
            return Err(ApiError::conflict("agent_connection_idempotency_conflict"));
        }
        let id = format!("connection_{}", uuid::Uuid::new_v4().simple());
        let encrypted = self
            .master
            .seal_api(&format!("agent-connection:{owner}:{id}"), &secret)
            .map_err(|_| unavailable())?;
        let row:Value=sqlx::query_scalar("INSERT INTO cloud_agent_connections AS c(connection_id,owner_id,idempotency_key,request_digest,agent,method,state,credential_ciphertext,created_at,updated_at,member_id) VALUES($1,$2,$3,$4,$5,$6,'pending',$7,$8,$8,$9) RETURNING to_jsonb(c)")
            .bind(&id).bind(owner).bind(&request.idempotency_key).bind(digest).bind(request.agent.as_str()).bind(request.method.as_str()).bind(encrypted).bind(now).bind(member).fetch_one(&mut *tx).await?;
        sqlx::query("INSERT INTO cloud_auth_operations(operation_id,owner_id,actor_id,connection_id,idempotency_key,state,expires_at,created_at,updated_at) VALUES($1,$2,$3,$4,$5,'queued',$6,$7,$7)")
            .bind(format!("auth_{}",uuid::Uuid::new_v4().simple())).bind(owner).bind(actor).bind(&id).bind(format!("verify:{}",request.idempotency_key)).bind(now+120_000).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        public(row)
    }
    pub async fn start_login(
        &self,
        owner: &str,
        actor: &str,
        request: StartConnectionLogin,
        now: i64,
    ) -> Result<LoginOperation, ApiError> {
        self.allowed(owner)?;
        let Some(method) = ConnectionMethod::login_for(request.agent)
            .filter(|method| method.supported(request.agent))
        else {
            return Err(ApiError::bad_request("invalid_device_login"));
        };
        if request.idempotency_key.is_empty() || request.idempotency_key.len() > 200 {
            return Err(ApiError::bad_request("invalid_device_login"));
        }
        // An interactive sign-in is always the member's own connection in
        // this workspace: it is never shared with the workspace.
        if request.owner == Some(ConnectionOwner::Shared) {
            return Err(ApiError::bad_request("shared_connections_must_be_api_keys"));
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("login:{owner}:{}", request.idempotency_key))
            .execute(&mut *tx)
            .await?;
        let prior:Option<(String,String,String)>=sqlx::query_as("SELECT operation_id,connection_id,actor_id FROM cloud_auth_operations WHERE owner_id=$1 AND idempotency_key=$2 FOR UPDATE").bind(owner).bind(&request.idempotency_key).fetch_optional(&mut *tx).await?;
        if let Some((operation, id, started_by)) = prior {
            if started_by != actor || request.connection_id.as_ref().is_some_and(|c| *c != id) {
                return Err(ApiError::conflict("agent_connection_idempotency_conflict"));
            }
            tx.commit().await?;
            let result = self.operation(owner, &operation, now).await?;
            if result.agent != request.agent {
                return Err(ApiError::conflict("agent_connection_idempotency_conflict"));
            }
            return Ok(result);
        }
        let id = if let Some(id) = request.connection_id {
            // Only the member's own connection signs in again.
            let existing:Option<(String,String)>=sqlx::query_as("SELECT agent,method FROM cloud_agent_connections WHERE owner_id=$1 AND connection_id=$2 AND (member_id=$3 OR (member_id IS NULL AND owner_id=$3)) FOR UPDATE").bind(owner).bind(&id).bind(actor).fetch_optional(&mut *tx).await?;
            if existing != Some((request.agent.as_str().into(), method.as_str().into())) {
                return Err(ApiError::not_found("agent_connection_not_found"));
            }
            let pending:Option<String>=sqlx::query_scalar("SELECT operation_id FROM cloud_auth_operations WHERE owner_id=$1 AND connection_id=$2 AND state IN ('queued','authorizing') AND expires_at>$3 LIMIT 1").bind(owner).bind(&id).bind(now).fetch_optional(&mut *tx).await?;
            if let Some(pending) = pending {
                tx.commit().await?;
                return self.operation(owner, &pending, now).await;
            }
            sqlx::query("UPDATE cloud_auth_operations SET state='expired',updated_at=$3 WHERE owner_id=$1 AND connection_id=$2 AND state IN ('queued','authorizing') AND expires_at<=$3").bind(owner).bind(&id).bind(now).execute(&mut *tx).await?;
            id
        } else {
            let id = format!("connection_{}", uuid::Uuid::new_v4().simple());
            sqlx::query("INSERT INTO cloud_agent_connections(connection_id,owner_id,idempotency_key,request_digest,agent,method,state,created_at,updated_at,member_id) VALUES($1,$2,$3,$4,$5,$4,'pending',$6,$6,$7)").bind(&id).bind(owner).bind(format!("device:{}",request.idempotency_key)).bind(method.as_str()).bind(request.agent.as_str()).bind(now).bind(actor).execute(&mut *tx).await?;
            id
        };
        let operation = format!("auth_{}", uuid::Uuid::new_v4().simple());
        sqlx::query("INSERT INTO cloud_auth_operations(operation_id,owner_id,actor_id,connection_id,idempotency_key,state,expires_at,created_at,updated_at) VALUES($1,$2,$3,$4,$5,'queued',$6,$7,$7)").bind(&operation).bind(owner).bind(actor).bind(id).bind(request.idempotency_key).bind(now+login_lifetime(method)).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        self.operation(owner, &operation, now).await
    }
    pub async fn operation(
        &self,
        owner: &str,
        id: &str,
        now: i64,
    ) -> Result<LoginOperation, ApiError> {
        let row:Option<(String,String,String,i64,Option<String>,Option<String>,Option<String>,String)>=sqlx::query_as("SELECT o.connection_id,c.agent,o.state,o.expires_at,o.operation_ciphertext,o.last_error_code,o.lease_id,c.method FROM cloud_auth_operations o JOIN cloud_agent_connections c ON c.connection_id=o.connection_id AND c.owner_id=o.owner_id WHERE o.owner_id=$1 AND o.operation_id=$2")
            .bind(owner).bind(id).fetch_optional(&self.pool).await?;
        let (connection, agent, state, expiry, encrypted, error, lease, method) =
            row.ok_or_else(|| ApiError::not_found("agent_login_not_found"))?;
        let mut value = Value::Null;
        if let Some(encrypted) = encrypted.filter(|_| !id.starts_with(reconfiguration::PREFIX)) {
            let bytes = self
                .master
                .open_api(&format!("agent-login:{owner}:{id}"), &encrypted)
                .map_err(|_| unavailable())?;
            value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        }
        let state = if expiry <= now && matches!(state.as_str(), "queued" | "authorizing") {
            "expired"
        } else if lease.as_deref() == Some(reconfiguration::WAITING_LEASE) {
            "queued"
        } else {
            state.as_str()
        };
        let pending = matches!(state, "queued" | "authorizing");
        let awaiting_code = pending
            && method == ConnectionMethod::GoogleSignIn.as_str()
            && value["verificationUrl"].is_string()
            && value["codeSent"] != true
            && value["authorizationCode"].is_null();
        serde_json::from_value(json!({"operationId":id,"connectionId":connection,"agent":agent,"state":state,"verificationUrl":if pending{value["verificationUrl"].clone()}else{Value::Null},"verificationCode":if pending{value["verificationCode"].clone()}else{Value::Null},"expiresAt":expiry,"errorCode":error,"awaitingCode":awaiting_code})).map_err(|_|unavailable())
    }
    /// Hand the code Google's sign-in page showed to the worker running this
    /// login. Only the person who started the sign-in may send it. The code
    /// joins the login's sealed record (never plain at rest); the worker drops
    /// it when it takes it, and every end state clears the record.
    pub async fn submit_code(
        &self,
        owner: &str,
        actor: &str,
        id: &str,
        request: SubmitLoginCode,
        now: i64,
    ) -> Result<LoginOperation, ApiError> {
        self.allowed(owner)?;
        let code = Zeroizing::new(
            request
                .normalized()
                .ok_or_else(|| ApiError::bad_request("invalid_login_code"))?
                .to_owned(),
        );
        drop(request);
        let mut tx = self.pool.begin().await?;
        let row:Option<(String,String,i64,Option<String>,String)>=sqlx::query_as("SELECT o.state,c.method,o.expires_at,o.operation_ciphertext,o.actor_id FROM cloud_auth_operations o JOIN cloud_agent_connections c ON c.connection_id=o.connection_id AND c.owner_id=o.owner_id WHERE o.owner_id=$1 AND o.operation_id=$2 FOR UPDATE OF o")
            .bind(owner).bind(id).fetch_optional(&mut *tx).await?;
        let (state, method, expiry, shown, started_by) =
            row.ok_or_else(|| ApiError::not_found("agent_login_not_found"))?;
        if started_by != actor {
            return Err(ApiError::forbidden("agent_login_other_person"));
        }
        if method != ConnectionMethod::GoogleSignIn.as_str() {
            return Err(ApiError::bad_request("invalid_login_code"));
        }
        let waiting = || ApiError::conflict("agent_login_not_waiting_for_code");
        if state != "authorizing" || expiry <= now {
            return Err(waiting());
        }
        let context = format!("agent-login:{owner}:{id}");
        let shown: Value = match shown {
            Some(sealed) => serde_json::from_slice(
                &self
                    .master
                    .open_api(&context, &sealed)
                    .map_err(|_| unavailable())?,
            )
            .map_err(|_| unavailable())?,
            None => return Err(waiting()),
        };
        if !shown["verificationUrl"].is_string()
            || shown["codeSent"] == true
            || !shown["authorizationCode"].is_null()
        {
            return Err(waiting());
        }
        let sealed = self
            .master
            .seal_api(
                &context,
                &Zeroizing::new(
                    json!({"verificationUrl":shown["verificationUrl"],"authorizationCode":code.as_str()})
                        .to_string(),
                ),
            )
            .map_err(|_| unavailable())?;
        sqlx::query("UPDATE cloud_auth_operations SET operation_ciphertext=$3,updated_at=$4 WHERE owner_id=$1 AND operation_id=$2 AND state='authorizing'")
            .bind(owner).bind(id).bind(sealed).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        self.operation(owner, id, now).await
    }
    pub async fn cancel(
        &self,
        owner: &str,
        id: &str,
        now: i64,
    ) -> Result<LoginOperation, ApiError> {
        self.allowed(owner)?;
        let mut tx = self.pool.begin().await?;
        let connection:Option<String>=sqlx::query_scalar("SELECT c.connection_id FROM cloud_agent_connections c JOIN cloud_auth_operations o ON o.connection_id=c.connection_id AND o.owner_id=c.owner_id WHERE o.owner_id=$1 AND o.operation_id=$2 FOR UPDATE OF c").bind(owner).bind(id).fetch_optional(&mut *tx).await?;
        let connection = connection.ok_or_else(|| ApiError::not_found("agent_login_not_found"))?;
        let cancelled=sqlx::query("UPDATE cloud_auth_operations SET state='cancelled',operation_ciphertext=NULL,updated_at=$3 WHERE owner_id=$1 AND operation_id=$2 AND state IN ('queued','authorizing')").bind(owner).bind(id).bind(now).execute(&mut *tx).await?.rows_affected();
        if cancelled > 0 {
            sqlx::query("UPDATE cloud_agent_connections c SET state='error',credential_ciphertext=NULL,last_error_code='auth_cancelled',updated_at=$3 WHERE owner_id=$1 AND connection_id=$2 AND state='pending' AND NOT EXISTS(SELECT 1 FROM cloud_auth_operations o WHERE o.connection_id=c.connection_id AND o.state IN ('queued','authorizing'))").bind(owner).bind(&connection).bind(now).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        self.operation(owner, id, now).await
    }
    pub async fn disconnect(&self, owner: &str, id: &str, now: i64) -> Result<(), ApiError> {
        self.allowed(owner)?;
        let mut tx = self.pool.begin().await?;
        let affected=sqlx::query("UPDATE cloud_agent_connections SET state='revoked',credential_ciphertext=NULL,version=version+1,authority_epoch=authority_epoch+1,refresh_lease_id=NULL,refresh_lease_expires_at=NULL,updated_at=$3 WHERE owner_id=$1 AND connection_id=$2").bind(owner).bind(id).bind(now).execute(&mut *tx).await?.rows_affected();
        if affected == 0 {
            return Err(ApiError::not_found("agent_connection_not_found"));
        }
        sqlx::query("UPDATE cloud_auth_operations SET state='cancelled',operation_ciphertext=NULL,updated_at=$3 WHERE owner_id=$1 AND connection_id=$2 AND state IN ('queued','authorizing')").bind(owner).bind(id).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}
impl Store {
    pub fn with_shared_connections(mut self, control: Arc<ConnectionControl>) -> Self {
        self.connections = Some(control);
        self
    }
    pub fn with_connections(mut self, control: ConnectionControl) -> Self {
        self.connections = Some(Arc::new(control));
        self
    }
    /// The connections `member` sees in the workspace owned by `owner`: their own
    /// and the shared ones. Another member's connection is never listed.
    pub async fn agent_connections(
        &self,
        owner: &str,
        member: &str,
    ) -> Result<Vec<AgentConnection>, ApiError> {
        if self.connections.is_none() {
            return Err(ApiError::unavailable(
                "cloud_agent_connection_writes_disabled",
            ));
        }
        let rows:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(c) || jsonb_build_object('credential_update_key',(SELECT substring(o.idempotency_key from 8) FROM cloud_auth_operations o WHERE o.owner_id=c.owner_id AND o.connection_id=c.connection_id AND left(o.operation_id,9)='auth_cfg_' ORDER BY (o.state IN ('queued','authorizing')) DESC,o.created_at DESC,o.operation_id DESC LIMIT 1),'credential_update',(SELECT jsonb_build_object('operationId',o.operation_id,'connectionId',c.connection_id,'agent',c.agent,'state',CASE WHEN o.state IN ('queued','authorizing') AND o.expires_at<=(extract(epoch from clock_timestamp())*1000)::bigint THEN 'expired' WHEN o.lease_id='credential-proposal-v1' THEN 'queued' ELSE o.state END,'expiresAt',o.expires_at,'errorCode',o.last_error_code) FROM cloud_auth_operations o WHERE o.owner_id=c.owner_id AND o.connection_id=c.connection_id AND left(o.operation_id,9)='auth_cfg_' ORDER BY (o.state IN ('queued','authorizing')) DESC,o.created_at DESC,o.operation_id DESC LIMIT 1)) FROM cloud_agent_connections c WHERE owner_id=$1 AND (member_id IS NULL OR member_id=$2) AND state<>'revoked' AND NOT (state='error' AND version=1) ORDER BY created_at,connection_id").bind(owner).bind(member).fetch_all(&self.pool).await?;
        // `NOT (state='error' AND version=1)`: a sign-in that never
        // connected is not an account (`AgentConnection::failed_sign_in`);
        // `failed_sign_ins` reports it on its own.
        rows.into_iter().map(public).collect()
    }
    /// The latest sign-in per agent that ended in the last hour without
    /// ever connecting, so the app can say "Sign-in didn't finish" next to
    /// that agent's Connect. A cancelled one is the person's own choice and
    /// one being tried again is still in progress; neither is reported.
    /// Dismissing one disconnects it; a later successful sign-in for the
    /// agent removes it.
    pub async fn failed_sign_ins(
        &self,
        owner: &str,
        member: &str,
    ) -> Result<Vec<AgentConnection>, ApiError> {
        if self.connections.is_none() {
            return Ok(vec![]);
        }
        let rows:Vec<Value>=sqlx::query_scalar("SELECT row FROM (SELECT DISTINCT ON (c.agent) to_jsonb(c) AS row,c.updated_at FROM cloud_agent_connections c WHERE c.owner_id=$1 AND (c.member_id IS NULL OR c.member_id=$2) AND c.state='error' AND c.version=1 AND c.last_error_code IS DISTINCT FROM 'auth_cancelled' AND c.updated_at>(extract(epoch from clock_timestamp())*1000)::bigint-$3 AND NOT EXISTS(SELECT 1 FROM cloud_auth_operations o WHERE o.connection_id=c.connection_id AND o.state IN ('queued','authorizing')) ORDER BY c.agent,c.updated_at DESC,c.connection_id) latest ORDER BY updated_at").bind(owner).bind(member).bind(FAILED_SIGN_IN_SHOWN_FOR).fetch_all(&self.pool).await?;
        rows.into_iter().map(public).collect()
    }
}

#[cfg(test)]
mod member_tests {
    use super::*;
    const TEAM: &str = "organization:team";

    #[test]
    fn each_member_uses_only_their_own_subscription_in_a_workspace() {
        // Two members of one workspace, each with their own Claude row.
        assert!(connection_usable(
            "claude",
            TEAM,
            Some("user-a"),
            TEAM,
            "user-a"
        ));
        assert!(connection_usable(
            "claude",
            TEAM,
            Some("user-b"),
            TEAM,
            "user-b"
        ));
        // Neither may use the other's.
        assert!(!connection_usable(
            "claude",
            TEAM,
            Some("user-b"),
            TEAM,
            "user-a"
        ));
        assert!(!connection_usable(
            "claude",
            TEAM,
            Some("user-a"),
            TEAM,
            "user-b"
        ));
        assert_eq!(
            holding(TEAM, Some("user-b"), TEAM, "user-a"),
            Holding::Other
        );
        // A member's row in another workspace never follows them here.
        assert!(!connection_usable(
            "claude",
            "organization:other",
            Some("user-a"),
            TEAM,
            "user-a"
        ));
    }

    #[test]
    fn shared_keys_serve_every_member() {
        for actor in ["user-a", "user-b"] {
            assert!(connection_usable("codex", TEAM, None, TEAM, actor));
            assert_eq!(holding(TEAM, None, TEAM, actor), Holding::Shared);
        }
        // A workspace itself is never a member.
        assert!(!connection_usable("codex", TEAM, Some(TEAM), TEAM, TEAM));
    }

    #[test]
    fn antigravity_is_the_members_own_row_only() {
        assert!(connection_usable(
            "antigravity",
            TEAM,
            Some("user-a"),
            TEAM,
            "user-a"
        ));
        assert!(!connection_usable(
            "antigravity",
            TEAM,
            Some("user-b"),
            TEAM,
            "user-a"
        ));
        // Never a shared row.
        assert!(!connection_usable(
            "antigravity",
            TEAM,
            None,
            TEAM,
            "user-a"
        ));
        assert!(!connection_usable("antigravity", TEAM, None, TEAM, TEAM));
        assert_eq!(
            not_usable("antigravity").code,
            "agent_connection_personal_only"
        );
        assert_eq!(not_usable("claude").code, "agent_connection_not_owned");
    }

    #[test]
    fn legacy_personal_rows_stay_their_accounts_own() {
        // The account's own chat in its personal space.
        assert!(connection_usable(
            "antigravity",
            "user-a",
            Some("user-a"),
            "user-a",
            "user-a"
        ));
        // A chat pinned to it before member connections keeps working.
        assert!(connection_usable(
            "antigravity",
            "user-a",
            Some("user-a"),
            TEAM,
            "user-a"
        ));
        assert!(connection_usable("claude", "user-a", None, TEAM, "user-a"));
        // Another member's personal row never does.
        assert!(!connection_usable(
            "claude",
            "user-b",
            Some("user-b"),
            TEAM,
            "user-a"
        ));
    }

    #[test]
    fn new_rows_name_their_member_unless_a_workspace_shares_a_key() {
        use ConnectionMethod::*;
        assert_eq!(new_member(TEAM, "user-a", None, ApiKey), None);
        assert_eq!(
            new_member(TEAM, "user-a", Some(ConnectionOwner::Member), ApiKey),
            Some("user-a")
        );
        assert_eq!(new_member(TEAM, "user-a", None, SetupToken), Some("user-a"));
        // A personal space has no one to share with.
        assert_eq!(
            new_member("user-a", "user-a", Some(ConnectionOwner::Shared), ApiKey),
            Some("user-a")
        );
    }
}
