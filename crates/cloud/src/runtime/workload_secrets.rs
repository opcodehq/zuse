//! Project-scoped workload secret authority. Values never leave this module
//! except inside an enrolled runtime's recipient-key sealed grant.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use zeroize::Zeroize;
mod inference;
pub(crate) use inference::InferenceGrant;
/// Who a secret belongs to. Shared secrets reach every chat in the account;
/// personal ones (workspaces only) reach only the chats their owner starts
/// and win over a shared secret with the same name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretScope {
    #[default]
    Shared,
    Personal,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveWorkloadSecret {
    pub name: String,
    pub value: String,
    pub expected_revision: i64,
    #[serde(default)]
    pub scope: SecretScope,
}
pub(crate) const PERSONAL_PREFIX: &str = "psecret_";
fn personal_context(owner: &str, project: &str, member: &str, id: &str, revision: i64) -> String {
    format!("workload-personal-secret:{owner}:{project}:{member}:{id}:{revision}")
}
async fn personal_vault_present(connection: &mut sqlx::PgConnection) -> Result<bool, ApiError> {
    Ok(crate::db::schema::present_in(
        connection,
        "SELECT to_regclass('zuse_workspace_personal_secrets') IS NOT NULL",
    )
    .await?)
}
/// The membership that started a workspace chat; personal secrets, skills and
/// instructions follow it, never whoever sends the next message.
pub(crate) fn creator_membership(config: &Value) -> Option<&str> {
    config["sharingPolicy"]["creatorMembershipId"]
        .as_str()
        .filter(|id| !id.is_empty())
}
impl Drop for SaveWorkloadSecret {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkloadGrantRequest {
    pub protocol_version: u32,
    pub request_id: String,
    pub runtime_generation: i64,
    pub credential_public_jwk: String,
    pub bindings: Vec<String>,
    #[serde(default)]
    pub managed_inference: bool,
}
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_uppercase() || (i > 0 && b.is_ascii_digit()))
        && !name.starts_with("ZUSE_")
        && !name.starts_with("DYLD_")
        && !name.starts_with("LD_")
        && ![
            "PATH",
            "HOME",
            "SHELL",
            "USER",
            "LOGNAME",
            "TMPDIR",
            "BASH_ENV",
            "ENV",
            "ANTHROPIC_BASE_URL",
            "OPENAI_BASE_URL",
            "GROK_MODELS_BASE_URL",
            "GROK_MODELS_LIST_URL",
            "GROK_CLI_CHAT_PROXY_BASE_URL",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "XAI_API_KEY",
            "GROK_API_KEY",
            "GROK_AUTH_PROVIDER_COMMAND",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_ENTERPRISE_TOKEN",
            "GITHUB_ENTERPRISE_TOKEN",
            "GH_HOST",
            "GH_CONFIG_DIR",
            "GH_DEBUG",
            "CLOUD_DATA_ENCRYPTION_KEY",
            "CLOUD_CREDENTIAL_VAULT_KEY",
            "WORKOS_API_KEY",
        ]
        .contains(&name)
        // Every cloud-computer provider key, so a new provider is reserved by default.
        && !zuse_protocol::cloud_computers::ProviderId::is_api_key_env(name)
}
fn context(owner: &str, project: &str, id: &str, revision: i64) -> String {
    format!("workload-secret:{owner}:{project}:{id}:{revision}")
}
impl RuntimeControl {
    pub(super) async fn validate_workload_bindings_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &str,
        project: &str,
        bindings: &[String],
    ) -> Result<(), ApiError> {
        if bindings.len() > 64 {
            return Err(ApiError::bad_request("invalid_workload_secret_binding"));
        }
        let enabled: bool = crate::db::schema::present_in(
            &mut **tx,
            "SELECT to_regclass('zuse_rust_workload_secrets') IS NOT NULL",
        )
        .await?;
        if !enabled {
            return Err(ApiError::unavailable(
                "cloud_workload_secret_vault_unavailable",
            ));
        }
        let rows:Vec<(String,i64,String)>=sqlx::query_as("SELECT secret_id,revision,ciphertext FROM zuse_rust_workload_secrets WHERE owner_id=$1 AND project_id=$2 AND secret_id=ANY($3) AND revoked_at IS NULL FOR SHARE").bind(owner).bind(project).bind(bindings).fetch_all(&mut **tx).await?;
        if rows.len() != bindings.len() {
            return Err(ApiError::conflict("workload_secret_missing_or_revoked"));
        }
        self.validate_workload_binding_rows(owner,project,bindings,&rows.into_iter().map(|(id,revision,ciphertext)|json!({"secret_id":id,"revision":revision,"ciphertext":ciphertext})).collect::<Vec<_>>())
    }
    pub(super) fn validate_workload_binding_rows(
        &self,
        owner: &str,
        project: &str,
        bindings: &[String],
        rows: &[Value],
    ) -> Result<(), ApiError> {
        if bindings.len() > 64 {
            return Err(ApiError::bad_request("invalid_workload_secret_binding"));
        }
        if rows.len() != bindings.len() {
            return Err(ApiError::conflict("workload_secret_missing_or_revoked"));
        }
        let mut bytes = 0usize;
        let mut seen = std::collections::HashSet::new();
        for row in rows {
            let id = row["secret_id"]
                .as_str()
                .ok_or_else(|| ApiError::conflict("workload_secret_missing_or_revoked"))?;
            if !seen.insert(id) || !bindings.iter().any(|binding| binding == id) {
                return Err(ApiError::conflict("workload_secret_missing_or_revoked"));
            }
            let revision = row["revision"]
                .as_i64()
                .ok_or_else(|| ApiError::conflict("workload_secret_missing_or_revoked"))?;
            let ciphertext = row["ciphertext"]
                .as_str()
                .ok_or_else(|| ApiError::conflict("workload_secret_missing_or_revoked"))?;
            let value = self
                .master
                .open_api(&context(owner, project, id, revision), ciphertext)
                .map_err(|_| ApiError::unavailable("workload_secret_decryption_unavailable"))?;
            bytes += value.len();
        }
        if bytes > 24 * 1024 {
            return Err(ApiError::conflict("workload_secret_total_too_large"));
        }
        Ok(())
    }
    async fn workload_vault_ready(&self) -> Result<(), ApiError> {
        let enabled: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_rust_workload_secrets') IS NOT NULL")
                .fetch_one(&self.pool)
                .await?;
        if !enabled {
            return Err(ApiError::unavailable(
                "cloud_workload_secret_vault_unavailable",
            ));
        }
        Ok(())
    }
    pub async fn workload_secrets(
        &self,
        access: &crate::access::Access,
        project: &str,
    ) -> Result<Value, ApiError> {
        self.workload_vault_ready().await?;
        let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_projects WHERE account_id=$1 AND project_id=$2 AND included=true)").bind(&access.owner_id).bind(project).fetch_one(&self.pool).await?;
        if !exists {
            return Err(ApiError::not_found("cloud_project_not_found"));
        }
        let mut rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('secretId',secret_id,'name',environment_name,'revision',revision,'revoked',revoked_at IS NOT NULL,'updatedAt',updated_at,'scope','shared') FROM zuse_rust_workload_secrets WHERE owner_id=$1 AND project_id=$2 ORDER BY environment_name,secret_id").bind(&access.owner_id).bind(project).fetch_all(&self.pool).await?;
        let member = access.personal_membership()?;
        let mut connection = self.pool.acquire().await?;
        let personal = member.is_some() && personal_vault_present(&mut connection).await?;
        if let (true, Some(member)) = (personal, member) {
            // Only the caller's own personal secrets; never a teammate's.
            let own:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('secretId',secret_id,'name',environment_name,'revision',revision,'revoked',revoked_at IS NOT NULL,'updatedAt',updated_at,'scope','personal') FROM zuse_workspace_personal_secrets WHERE owner_id=$1 AND project_id=$2 AND membership_id=$3 ORDER BY environment_name,secret_id").bind(&access.owner_id).bind(project).bind(member).fetch_all(&mut *connection).await?;
            rows.extend(own);
        }
        Ok(
            json!({"secrets":rows,"canEditShared":access.can_edit_environment(),"personalAvailable":personal}),
        )
    }
    async fn save_personal_workload_secret(
        &self,
        access: &crate::access::Access,
        project: &str,
        request: &SaveWorkloadSecret,
        now: i64,
    ) -> Result<Value, ApiError> {
        let member = access
            .personal_membership()?
            .ok_or_else(|| ApiError::bad_request("personal_secrets_require_workspace"))?
            .to_owned();
        let mut tx = self.pool.begin().await?;
        if !personal_vault_present(&mut tx).await? {
            return Err(ApiError::unavailable("personal_secrets_unavailable"));
        }
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!(
                "workload-personal-secret:{}:{project}:{member}:{}",
                access.owner_id, request.name
            ))
            .execute(&mut *tx)
            .await?;
        let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_projects WHERE account_id=$1 AND project_id=$2 AND included=true)").bind(&access.owner_id).bind(project).fetch_one(&mut *tx).await?;
        if !exists {
            return Err(ApiError::not_found("cloud_project_not_found"));
        }
        let current:Option<(String,i64)>=sqlx::query_as("SELECT secret_id,revision FROM zuse_workspace_personal_secrets WHERE owner_id=$1 AND project_id=$2 AND membership_id=$3 AND environment_name=$4 FOR UPDATE").bind(&access.owner_id).bind(project).bind(&member).bind(&request.name).fetch_optional(&mut *tx).await?;
        if current.as_ref().map(|(_, version)| *version).unwrap_or(0) != request.expected_revision {
            return Err(ApiError::conflict("workload_secret_revision_changed"));
        }
        let id = current
            .map(|(id, _)| id)
            .unwrap_or_else(|| format!("{PERSONAL_PREFIX}{}", uuid::Uuid::new_v4().simple()));
        let revision = request.expected_revision + 1;
        let ciphertext = self
            .master
            .seal_api(
                &personal_context(&access.owner_id, project, &member, &id, revision),
                &request.value,
            )
            .map_err(|_| ApiError::unavailable("workload_secret_encryption_unavailable"))?;
        sqlx::query("INSERT INTO zuse_workspace_personal_secrets(secret_id,owner_id,project_id,user_id,membership_id,environment_name,revision,ciphertext,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$9) ON CONFLICT(secret_id) DO UPDATE SET revision=EXCLUDED.revision,ciphertext=EXCLUDED.ciphertext,revoked_at=NULL,updated_at=EXCLUDED.updated_at").bind(&id).bind(&access.owner_id).bind(project).bind(&access.actor.account_id).bind(&member).bind(&request.name).bind(revision).bind(ciphertext).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(
            json!({"secretId":id,"name":request.name,"revision":revision,"revoked":false,"updatedAt":now,"scope":"personal"}),
        )
    }
    /// Personal secrets of the chat's creator, added to a new chat's bindings.
    /// Shared secrets with the same name stay bound; the grant delivers the
    /// personal value in their place.
    pub(super) async fn personal_workload_bindings_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &str,
        project: &str,
        member: &str,
    ) -> Result<Vec<String>, ApiError> {
        if !personal_vault_present(&mut **tx).await? {
            return Ok(vec![]);
        }
        let rows:Vec<(String,i64,String)>=sqlx::query_as("SELECT secret_id,revision,ciphertext FROM zuse_workspace_personal_secrets WHERE owner_id=$1 AND project_id=$2 AND membership_id=$3 AND revoked_at IS NULL ORDER BY environment_name FOR SHARE").bind(owner).bind(project).bind(member).fetch_all(&mut **tx).await?;
        let mut ids = vec![];
        for (id, revision, ciphertext) in rows.into_iter().take(64) {
            self.master
                .open_api(
                    &personal_context(owner, project, member, &id, revision),
                    &ciphertext,
                )
                .map_err(|_| ApiError::unavailable("workload_secret_decryption_unavailable"))?;
            ids.push(id);
        }
        Ok(ids)
    }
    pub async fn save_workload_secret(
        &self,
        access: &crate::access::Access,
        project: &str,
        request: SaveWorkloadSecret,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.workload_vault_ready().await?;
        if !valid_name(&request.name)
            || request.value.is_empty()
            || request.value.len() > 8192
            || request.value.contains('\0')
            || request.expected_revision < 0
            || request.expected_revision == i64::MAX
        {
            return Err(ApiError::bad_request("invalid_workload_secret"));
        }
        if request.scope == SecretScope::Personal {
            return self
                .save_personal_workload_secret(access, project, &request, now)
                .await;
        }
        access.require_environment_editor()?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!(
                "workload-secret:{}:{project}:{}",
                access.owner_id, request.name
            ))
            .execute(&mut *tx)
            .await?;
        let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_projects WHERE account_id=$1 AND project_id=$2 AND included=true)").bind(&access.owner_id).bind(project).fetch_one(&mut *tx).await?;
        if !exists {
            return Err(ApiError::not_found("cloud_project_not_found"));
        }
        let current:Option<(String,i64)>=sqlx::query_as("SELECT secret_id,revision FROM zuse_rust_workload_secrets WHERE owner_id=$1 AND project_id=$2 AND environment_name=$3 FOR UPDATE").bind(&access.owner_id).bind(project).bind(&request.name).fetch_optional(&mut *tx).await?;
        if current.as_ref().map(|(_, version)| *version).unwrap_or(0) != request.expected_revision {
            return Err(ApiError::conflict("workload_secret_revision_changed"));
        }
        let id = current
            .map(|(id, _)| id)
            .unwrap_or_else(|| format!("secret_{}", uuid::Uuid::new_v4().simple()));
        let revision = request.expected_revision + 1;
        let ciphertext = self
            .master
            .seal_api(
                &context(&access.owner_id, project, &id, revision),
                &request.value,
            )
            .map_err(|_| ApiError::unavailable("workload_secret_encryption_unavailable"))?;
        sqlx::query("INSERT INTO zuse_rust_workload_secrets(secret_id,owner_id,project_id,environment_name,revision,ciphertext,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$7) ON CONFLICT(secret_id) DO UPDATE SET revision=EXCLUDED.revision,ciphertext=EXCLUDED.ciphertext,revoked_at=NULL,updated_at=EXCLUDED.updated_at").bind(&id).bind(&access.owner_id).bind(project).bind(&request.name).bind(revision).bind(ciphertext).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(
            json!({"secretId":id,"name":request.name,"revision":revision,"revoked":false,"updatedAt":now,"scope":"shared"}),
        )
    }
    pub async fn revoke_workload_secret(
        &self,
        access: &crate::access::Access,
        project: &str,
        id: &str,
        revision: i64,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.workload_vault_ready().await?;
        if revision < 1 || revision == i64::MAX {
            return Err(ApiError::bad_request("invalid_workload_secret_revision"));
        }
        if id.starts_with(PERSONAL_PREFIX) {
            let member = access
                .personal_membership()?
                .ok_or_else(|| ApiError::not_found("workload_secret_not_found"))?;
            let mut connection = self.pool.acquire().await?;
            if !personal_vault_present(&mut connection).await? {
                return Err(ApiError::unavailable("personal_secrets_unavailable"));
            }
            // Only its owner can remove a personal secret.
            let result=sqlx::query("UPDATE zuse_workspace_personal_secrets SET ciphertext=NULL,revoked_at=$6,updated_at=$6,revision=revision+1 WHERE owner_id=$1 AND project_id=$2 AND membership_id=$3 AND secret_id=$4 AND revision=$5 AND revoked_at IS NULL").bind(&access.owner_id).bind(project).bind(member).bind(id).bind(revision).bind(now).execute(&mut *connection).await?;
            if result.rows_affected() != 1 {
                return Err(ApiError::conflict("workload_secret_revision_changed"));
            }
            return Ok(json!({"secretId":id,"revision":revision+1,"revoked":true}));
        }
        access.require_environment_editor()?;
        let result=sqlx::query("UPDATE zuse_rust_workload_secrets SET ciphertext=NULL,revoked_at=$5,updated_at=$5,revision=revision+1 WHERE owner_id=$1 AND project_id=$2 AND secret_id=$3 AND revision=$4 AND revoked_at IS NULL").bind(&access.owner_id).bind(project).bind(id).bind(revision).bind(now).execute(&self.pool).await?;
        if result.rows_affected() != 1 {
            return Err(ApiError::conflict("workload_secret_revision_changed"));
        }
        Ok(json!({"secretId":id,"revision":revision+1,"revoked":true}))
    }
    fn open_value(&self, context: &str, ciphertext: &str) -> Result<String, ApiError> {
        let bytes = self
            .master
            .open_api(context, ciphertext)
            .map_err(|_| ApiError::unavailable("workload_secret_decryption_unavailable"))?;
        std::str::from_utf8(&bytes)
            .map(str::to_owned)
            .map_err(|_| ApiError::unavailable("workload_secret_decryption_unavailable"))
    }
    pub async fn workload_grant(
        &self,
        id: &str,
        credential: &str,
        request: WorkloadGrantRequest,
        now: i64,
    ) -> Result<Value, ApiError> {
        if !request.managed_inference {
            self.workload_vault_ready().await?;
        }
        if request.protocol_version != 1
            || uuid::Uuid::parse_str(&request.request_id).is_err()
            || (request.managed_inference && !request.bindings.is_empty())
            || request.bindings.len() > 64
            || request.credential_public_jwk.len() > 16384
            || request.bindings.iter().collect::<BTreeSet<_>>().len() != request.bindings.len()
        {
            return Err(ApiError::bad_request("invalid_workload_grant_request"));
        }
        self.scope_access(id, None, true).await?;
        let mut tx = self.pool.begin().await?;
        let (row, generation, epoch) = locked_workspace(&mut tx, id).await?;
        let thumb = credential_thumbprint(&request.credential_public_jwk)
            .map_err(|_| ApiError::bad_request("invalid_workspace_key"))?;
        if blocked(&row)
            || row["desired_state"] != "ready"
            || generation != request.runtime_generation
            || row["runtime_credential_hash"]
                .as_str()
                .is_none_or(|value| !equal(value, &hash(credential)))
            || row["request_config"]["runtimeCredentialExpiresAtMs"]
                .as_i64()
                .unwrap_or(0)
                <= now
            || !enrollment_matches(&row)
            || row["request_config"]["runtimeCredentialKeyThumbprint"] != thumb
        {
            return Err(ApiError::unauthorized("workspace_runtime_fenced"));
        }
        if !request.managed_inference && row["request_config"]["rustWorkloadSecretsVersion"] != 1 {
            return Err(ApiError::conflict(
                "workload_secret_runtime_update_required",
            ));
        }
        let allowed = row["request_config"]["workloadSecretBindings"].as_array();
        if request.bindings.iter().any(|id| {
            !allowed.is_some_and(|allowed| allowed.iter().any(|value| value.as_str() == Some(id)))
        }) {
            return Err(ApiError::forbidden("workload_secret_not_selected"));
        }
        let owner = required(&row, "account_id")?;
        let project = required(&row, "project_id")?;
        // Personal secrets belong to whoever started the chat. A teammate
        // with Write access sending a message never changes whose they are.
        let creator = creator_membership(&row["request_config"]).map(str::to_owned);
        let personal_vault = !request.bindings.is_empty()
            && creator.is_some()
            && personal_vault_present(&mut tx).await?;
        let mut values: BTreeMap<String, String> = BTreeMap::new();
        let mut personal_names = BTreeSet::new();
        let mut versions = BTreeMap::new();
        for binding in &request.bindings {
            let (name, revision, value, personal) = if binding.starts_with(PERSONAL_PREFIX) {
                let creator = creator
                    .as_deref()
                    .filter(|_| personal_vault)
                    .ok_or_else(|| ApiError::forbidden("workload_secret_not_selected"))?;
                let secret:Option<(String,i64,String)>=sqlx::query_as("SELECT environment_name,revision,ciphertext FROM zuse_workspace_personal_secrets WHERE owner_id=$1 AND project_id=$2 AND membership_id=$3 AND secret_id=$4 AND revoked_at IS NULL FOR SHARE").bind(owner).bind(project).bind(creator).bind(binding).fetch_optional(&mut *tx).await?;
                let (name, revision, ciphertext) =
                    secret.ok_or_else(|| ApiError::conflict("workload_secret_revoked"))?;
                let value = self.open_value(
                    &personal_context(owner, project, creator, binding, revision),
                    &ciphertext,
                )?;
                (name, revision, value, true)
            } else {
                let secret:Option<(String,i64,String)>=sqlx::query_as("SELECT environment_name,revision,ciphertext FROM zuse_rust_workload_secrets WHERE owner_id=$1 AND project_id=$2 AND secret_id=$3 AND revoked_at IS NULL FOR SHARE").bind(owner).bind(project).bind(binding).fetch_optional(&mut *tx).await?;
                let (name, revision, ciphertext) =
                    secret.ok_or_else(|| ApiError::conflict("workload_secret_revoked"))?;
                // The creator's own value with the same name wins.
                let mine: Option<(String, i64, String)> = match creator.as_deref() {
                    Some(creator) if personal_vault => sqlx::query_as("SELECT secret_id,revision,ciphertext FROM zuse_workspace_personal_secrets WHERE owner_id=$1 AND project_id=$2 AND membership_id=$3 AND environment_name=$4 AND revoked_at IS NULL FOR SHARE").bind(owner).bind(project).bind(creator).bind(&name).fetch_optional(&mut *tx).await?,
                    _ => None,
                };
                match (mine, creator.as_deref()) {
                    (Some((id, personal_revision, ciphertext)), Some(creator)) => {
                        let value = self.open_value(
                            &personal_context(owner, project, creator, &id, personal_revision),
                            &ciphertext,
                        )?;
                        (name, revision, value, true)
                    }
                    _ => {
                        let value = self
                            .open_value(&context(owner, project, binding, revision), &ciphertext)?;
                        (name, revision, value, false)
                    }
                }
            };
            if !valid_name(&name) {
                return Err(ApiError::conflict("workload_secret_name_invalid"));
            }
            versions.insert(binding.clone(), revision);
            if personal {
                personal_names.insert(name.clone());
            } else if personal_names.contains(&name) {
                continue;
            }
            if let Some(mut old) = values.insert(name, value) {
                old.zeroize();
            }
            if values.values().map(String::len).sum::<usize>() > 24 * 1024 {
                for value in values.values_mut() {
                    value.zeroize();
                }
                return Err(ApiError::conflict("workload_secret_total_too_large"));
            }
        }
        let expires = now + 5 * 60_000;
        let mut plain = json!({"protocolVersion":1,"requestId":request.request_id,"workspaceId":id,"ownerId":owner,"runtimeGeneration":generation,"credentialKeyThumbprint":thumb,"expiresAtMs":expires,"bindings":versions,"environment":values});
        if request.managed_inference {
            let token = self
                .issue_inference_token(&mut tx, &row, generation, epoch, expires, now)
                .await?;
            plain["managedInferenceToken"] = json!(&*token);
        }
        let encoded = zeroize::Zeroizing::new(
            serde_json::to_string(&plain)
                .map_err(|_| ApiError::unavailable("workload_grant_unavailable"))?,
        );
        if let Some(Value::String(mut token)) = plain
            .as_object_mut()
            .and_then(|value| value.remove("managedInferenceToken"))
        {
            token.zeroize();
        }
        for value in values.values_mut() {
            value.zeroize();
        }
        let sealed = crate::crypto::seal_runtime_secret(&request.credential_public_jwk, &encoded)
            .map_err(|_| ApiError::unavailable("workload_grant_unavailable"))?;
        tx.commit().await?;
        Ok(
            json!({"protocolVersion":1,"requestId":request.request_id,"runtimeGeneration":generation,"expiresAtMs":expires,"sealedGrant":sealed}),
        )
    }
}

#[cfg(test)]
mod tests;
