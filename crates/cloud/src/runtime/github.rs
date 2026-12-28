//! Git credentials are scoped by the immutable task actor and repository, then
//! sealed to the enrolled runtime key. Never serialize the parent authorization.
use super::*;
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitGrantRequest {
    pub protocol_version: u32,
    pub request_id: String,
    pub runtime_generation: i64,
    pub credential_public_jwk: String,
    /// A contributor's fork to push to instead of the task's repository.
    #[serde(default)]
    pub fork_repository: Option<String>,
    /// `"app"` to mint a repository-scoped GitHub App installation token
    /// (authorized by the initiating member); absent or `"user"` for the
    /// member's own scoped token.
    #[serde(default)]
    pub identity: Option<String>,
}
impl RuntimeControl {
    async fn github_binding(
        &self,
        id: &str,
        credential: &str,
        request: &GitGrantRequest,
        now: i64,
    ) -> Result<
        (
            (String, String, String, String, i64),
            Option<String>,
            Option<String>,
        ),
        ApiError,
    > {
        let mut tx = self.pool.begin().await?;
        let (row, generation, _) = locked_workspace(&mut tx, id).await?;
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
            || !git_storage_prepared(&row)
        {
            if generation != request.runtime_generation {
                tracing::warn!(workspace = %id, site = "github_grant", reason = "request_generation_mismatch", generation, requested = request.runtime_generation, "Cloud runtime fenced");
            } else if !git_storage_prepared(&row) {
                tracing::warn!(workspace = %id, site = "github_grant", reason = "storage_not_prepared", "Cloud runtime fenced");
            } else {
                super::log_fence("github_grant", id, &row, credential, now);
            }
            return Err(ApiError::unauthorized("workspace_runtime_fenced"));
        }
        let thumb = credential_thumbprint(&request.credential_public_jwk)
            .map_err(|_| ApiError::bad_request("invalid_workspace_key"))?;
        if row["request_config"]["runtimeCredentialKeyThumbprint"] != thumb {
            return Err(ApiError::unauthorized(
                "runtime_credential_key_binding_mismatch",
            ));
        }
        let chat = crate::access::WorkspaceChat::from_row(&row)?;
        let owner = chat.owner().to_owned();
        let team = chat.scope().organization_id().is_some();
        let actor = if team {
            chat.runtime_actor()?
        } else {
            row["request_config"]["rustActorId"]
                .as_str()
                .unwrap_or(&owner)
        }
        .to_owned();
        let sender = if team && request.fork_repository.is_some() {
            if !super::capabilities::RuntimeCapabilities::recorded(&row)
                .has(zuse_protocol::cloud_computers::WORKSPACE_FORK_SENDER_CAPABILITY)
            {
                return Err(ApiError::conflict("workspace_runtime_update_required"));
            }
            let actors = super::active_chat_senders(&mut tx, id, None).await?;
            let [Some(sender)] = actors.as_slice() else {
                return Err(ApiError::conflict("github_fork_sender_unavailable"));
            };
            Some(sender.clone())
        } else {
            None
        };
        if row["request_config"]["gitAuthMode"] != "broker-v1" {
            return Err(ApiError::conflict(
                "github_task_credential_binding_required",
            ));
        }
        let github_user_id = row["request_config"]["rustGithubUserId"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or_else(|| ApiError::conflict("github_task_credential_binding_required"))?;
        let url = if let Some(url) =
            row["request_config"]["rustRepositoryCheckout"]["repositoryUrl"].as_str()
        {
            url.to_owned()
        } else {
            let project = required(&row, "project_id")?;
            sqlx::query_scalar::<_,String>("SELECT repository_url FROM api_cloud_projects WHERE account_id=$1 AND project_id=$2").bind(&owner).bind(project).fetch_optional(&mut *tx).await?.ok_or_else(||ApiError::conflict("github_task_repository_missing"))?
        };
        let url = reqwest::Url::parse(&url)
            .map_err(|_| ApiError::conflict("github_task_repository_invalid"))?;
        if url.scheme() != "https"
            || url.host_str() != Some("github.com")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(ApiError::conflict("github_task_repository_invalid"));
        }
        let path = url.path().trim_start_matches('/');
        let repository = path.strip_suffix(".git").unwrap_or(path).to_owned();
        let intern_name = intern_bot_name(&row["request_config"]);
        tx.commit().await?;
        Ok((
            (owner, actor, repository, thumb, github_user_id),
            sender,
            intern_name,
        ))
    }
    #[tracing::instrument(name="cloud_runtime_request", skip_all, fields(workspace=%id, operation="github_grant", fork=request.fork_repository.is_some()))]
    pub async fn github_grant(
        &self,
        authority: &crate::github::native::NativeGithub,
        id: &str,
        credential: &str,
        request: GitGrantRequest,
        now: i64,
    ) -> Result<Value, ApiError> {
        let fork = request.fork_repository.is_some();
        let started = std::time::Instant::now();
        let result = self
            .sealed_github_grant(authority, id, credential, request, now)
            .await
            .map_err(|error| fork_error(fork, error));
        log_grant_outcome(&result, started.elapsed());
        result
    }
    async fn sealed_github_grant(
        &self,
        authority: &crate::github::native::NativeGithub,
        id: &str,
        credential: &str,
        request: GitGrantRequest,
        now: i64,
    ) -> Result<Value, ApiError> {
        if request.protocol_version != 1
            || uuid::Uuid::parse_str(&request.request_id).is_err()
            || request.credential_public_jwk.len() > 16 * 1024
        {
            return Err(ApiError::bad_request("invalid_github_grant_request"));
        }
        let (mut before, sender, intern_name) =
            self.github_binding(id, credential, &request, now).await?;
        let connected_actor = sender.as_deref().unwrap_or(&before.1);
        let want_app =
            request.identity.as_deref() == Some("app") && request.fork_repository.is_none();
        // The runtime is authenticated by `before`. Access, identity and the
        // GitHub token are independent; a failed check discards the token
        // before it is sealed, and the `after` fence still runs last. A push to
        // a contributor's fork gets the user's token only after the server has
        // seen an open pull request from that fork that allows maintainer edits.
        let grant = async {
            match &request.fork_repository {
                Some(fork) => {
                    authority
                        .fork_push_git(&before.0, connected_actor, &before.2, fork)
                        .await
                }
                None => authority.scoped_git(&before.0, &before.1, &before.2).await,
            }
        };
        let (scope, connected, grant, effective_settings, bot_identity) = tokio::join!(
            self.scope_access(id, sender.as_deref(), true),
            authority.connected_user_id(connected_actor),
            grant,
            authority.effective_pr_settings(&before.0, &before.1),
            authority.bot_identity(),
        );
        scope?;
        let connected = connected?;
        if sender.is_none() && connected != before.4 {
            return Err(ApiError::conflict("github_account_changed"));
        }
        let grant = grant?;
        // The grant still goes out, without them: the computer keeps the ones
        // it has.
        let effective_settings = effective_settings
            .inspect_err(|error| {
                tracing::warn!(code = error.code, "Git settings unavailable for a grant");
            })
            .ok();
        let bot_identity = bot_identity.ok();
        let app_grant = if want_app {
            Some(
                authority
                    .scoped_app_git(&before.0, &before.1, &before.2)
                    .await?,
            )
        } else {
            None
        };
        let (after, current_sender, _) = self
            .github_binding(
                id,
                credential,
                &request,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?;
        if grant.github_user_id != connected {
            return Err(ApiError::conflict("github_account_changed"));
        }
        if before != after || sender != current_sender {
            return Err(ApiError::unauthorized("workspace_runtime_fenced"));
        }
        before.4 = connected;
        let payload = git_grant_payload_with_settings(
            id,
            &request,
            &before,
            &grant,
            app_grant.as_ref(),
            effective_settings.as_ref(),
            bot_identity.as_ref(),
            intern_name.as_deref(),
        );
        let (authority_expires_at, provider_expires_at) = match &app_grant {
            Some(app) => (app.authority_expires_at, app.provider_expires_at),
            None => (grant.authority_expires_at, grant.provider_expires_at),
        };
        let plaintext = zeroize::Zeroizing::new(
            serde_json::to_string(&payload)
                .map_err(|_| ApiError::unavailable("github_grant_unavailable"))?,
        );
        let sealed = crate::crypto::seal_runtime_secret(&request.credential_public_jwk, &plaintext)
            .map_err(|_| ApiError::unavailable("github_grant_unavailable"))?;
        Ok(
            json!({"protocolVersion":1,"requestId":request.request_id,"runtimeGeneration":request.runtime_generation,"expiresAtMs":authority_expires_at,"authorityExpiresAtMs":authority_expires_at,"providerExpiresAtMs":provider_expires_at,"sealedGrant":sealed}),
        )
    }
}

/// One line per Git grant, inside the request span (workspace, fork), so a
/// refused `git push` or `gh` call can be traced to its code. Never logs the
/// token, the sealed grant or the runtime credential.
fn log_grant_outcome(result: &Result<Value, ApiError>, elapsed: std::time::Duration) {
    let duration_ms = elapsed.as_millis() as u64;
    match result {
        Ok(_) => tracing::info!(outcome = "granted", duration_ms, "Cloud GitHub grant"),
        Err(error) => tracing::warn!(
            outcome = "refused",
            code = error.code,
            status = error.status.as_u16(),
            duration_ms,
            "Cloud GitHub grant"
        ),
    }
}

/// The guest tells the user to reconnect GitHub when a fork push needs it. The
/// task's own grant keeps its existing answer, which startup already handles.
fn fork_error(fork: bool, error: ApiError) -> ApiError {
    if fork && error.code == "github_reconnect_required" {
        ApiError::conflict("github_fork_reconnect_required")
    } else {
        error
    }
}

fn git_storage_prepared(row: &Value) -> bool {
    let config = &row["request_config"];
    let storage = &config["rustStorageEnrollment"];
    matches!(storage["phase"].as_str(), Some("prepared" | "committed"))
        && storage["generation"].as_i64() == Some(config["runtimeGeneration"].as_i64().unwrap_or(1))
        && storage["sourceSandboxId"].as_str().is_some()
        && storage["sourceSandboxId"] == row["provider_sandbox_id"]
        && storage["storageIncarnationId"].as_str().is_some()
        && storage["storageIncarnationId"] == config["rustRuntimeStorage"]["storageIncarnationId"]
        && storage["credentialKeyThumbprint"].as_str().is_some()
        && storage["credentialKeyThumbprint"] == config["runtimeCredentialKeyThumbprint"]
        && storage["signingKeyThumbprint"].as_str().is_some()
        && storage["signingKeyThumbprint"] == config["runtimeSigningKeyThumbprint"]
}

/// Extract the Intern / automation display name from `request_config` so
/// commits and co-author trailers automatically credit e.g. `Zuse SEO Bot` or
/// `Zuse Slack Triage Bot`.
fn intern_bot_name(config: &Value) -> Option<String> {
    let is_intern = matches!(
        config["computerPurpose"].as_str(),
        Some(
            zuse_protocol::interns::COMPUTER_PURPOSE
                | zuse_protocol::interns::legacy::COMPUTER_PURPOSE
                | zuse_protocol::interns::legacy::THREAD_COMPUTER_PURPOSE
        )
    );
    let candidate = config["intern"]["name"]
        .as_str()
        .or_else(|| config["zapper"]["name"].as_str())
        .or_else(|| config["automationName"].as_str())
        .or_else(|| is_intern.then(|| config["title"].as_str()).flatten())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    candidate.map(str::to_owned)
}

// expiresAtMs is the v1 guest-compatible local authorization deadline, not the
// upstream bearer expiry. Both values are authenticated inside the sealed JWE.
#[cfg(test)]
fn git_grant_payload(
    id: &str,
    request: &GitGrantRequest,
    binding: &(String, String, String, String, i64),
    grant: &crate::github::native::ScopedGitCredential,
) -> Value {
    let mut payload = json!({"protocolVersion":1,"requestId":request.request_id,"workspaceId":id,"ownerId":binding.0,"actorId":binding.1,"githubUserId":binding.4,"repository":binding.2,"runtimeGeneration":request.runtime_generation,"credentialKeyThumbprint":binding.3,"expiresAtMs":grant.authority_expires_at,"authorityExpiresAtMs":grant.authority_expires_at,"providerExpiresAtMs":grant.provider_expires_at,"token":grant.token.as_str(),"login":grant.login,"email":grant.email});
    // The guest binds a fork token to the fork it asked for.
    if let Some(fork) = &request.fork_repository {
        payload["forkRepository"] = json!(fork);
    }
    payload
}

#[allow(clippy::too_many_arguments)]
fn git_grant_payload_with_settings(
    id: &str,
    request: &GitGrantRequest,
    binding: &(String, String, String, String, i64),
    grant: &crate::github::native::ScopedGitCredential,
    app_grant: Option<&crate::github::native::ScopedAppGitCredential>,
    known_settings: Option<&zuse_protocol::pull_request_settings::EffectiveGitPrSettings>,
    bot_identity: Option<&zuse_protocol::pull_request_settings::BotIdentity>,
    intern_name: Option<&str>,
) -> Value {
    let settings = known_settings.cloned().unwrap_or_default();
    let (token, login, email, auth_exp, prov_exp, identity) = match app_grant {
        Some(app) => (
            app.token.as_str(),
            "x-access-token",
            app.bot.email.as_str(),
            app.authority_expires_at,
            app.provider_expires_at,
            "app",
        ),
        None => (
            grant.token.as_str(),
            grant.login.as_str(),
            grant.email.as_str(),
            grant.authority_expires_at,
            grant.provider_expires_at,
            "user",
        ),
    };
    let bot_name = zuse_protocol::pull_request_settings::format_bot_coauthor_name(intern_name);
    let mut payload = json!({
        "protocolVersion": 1,
        "requestId": request.request_id,
        "workspaceId": id,
        "ownerId": binding.0,
        "actorId": binding.1,
        "githubUserId": binding.4,
        "repository": binding.2,
        "runtimeGeneration": request.runtime_generation,
        "credentialKeyThumbprint": binding.3,
        "expiresAtMs": auth_exp,
        "authorityExpiresAtMs": auth_exp,
        "providerExpiresAtMs": prov_exp,
        "token": token,
        "login": login,
        "email": email,
        "identity": identity,
        "commitAuthorMode": settings.git.commit_author,
        "userLogin": grant.login,
        "userEmail": settings.git.commit_email.as_deref().unwrap_or(grant.email.as_str()),
        "botName": bot_name,
    });
    if known_settings.is_some() {
        payload["openAs"] = json!(settings.policy.open_as);
        payload["openInZuseButton"] = json!(settings.policy.open_in_zuse_button);
        payload["branchPrefix"] = json!(settings.git.branch_prefix);
    }
    if let Some(bot) = app_grant.map(|a| &a.bot).or(bot_identity) {
        payload["botLogin"] = json!(bot.login);
        payload["botEmail"] = json!(bot.email);
    }
    if let Some(fork) = &request.fork_repository {
        payload["forkRepository"] = json!(fork);
    }
    payload
}

#[cfg(test)]
mod deadline_tests {
    use super::*;
    use aes_gcm::{
        Aes256Gcm, KeyInit, Nonce,
        aead::{Aead, Payload},
    };
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use rsa::{Oaep, RsaPrivateKey, pkcs8::DecodePrivateKey};
    #[test]
    fn scoped_git_grant_seals_provider_and_authority_deadlines_with_identity() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/cloud-crypto.json")).unwrap();
        let request = GitGrantRequest {
            protocol_version: 1,
            request_id: "req".into(),
            runtime_generation: 7,
            credential_public_jwk: fixture["runtimePublicJwk"].to_string(),
            fork_repository: None,
            identity: None,
        };
        let binding = (
            "organization:team".into(),
            "member".into(),
            "team/private".into(),
            "thumb".into(),
            42,
        );
        let grant = crate::github::native::ScopedGitCredential {
            github_user_id: 42,
            installation_id: 7,
            token: zeroize::Zeroizing::new("test-scoped-token".into()),
            authority_expires_at: 3_600_000,
            provider_expires_at: 28_800_000,
            login: "member".into(),
            email: "42+member@users.noreply.github.com".into(),
        };
        let payload = git_grant_payload("task", &request, &binding, &grant);
        // Only a fork grant names a fork; the guest binds the token to it.
        assert!(payload.get("forkRepository").is_none());
        let fork = GitGrantRequest {
            fork_repository: Some("contributor/private".into()),
            protocol_version: 1,
            request_id: "req".into(),
            runtime_generation: 7,
            credential_public_jwk: request.credential_public_jwk.clone(),
            identity: None,
        };
        let fork_payload = git_grant_payload("task", &fork, &binding, &grant);
        assert_eq!(fork_payload["forkRepository"], "contributor/private");
        assert_eq!(fork_payload["repository"], "team/private");
        let sealed = crate::crypto::seal_runtime_secret(
            &request.credential_public_jwk,
            &payload.to_string(),
        )
        .unwrap();
        let parts: Vec<_> = sealed.split('.').collect();
        let decode = |s: &str| URL_SAFE_NO_PAD.decode(s).unwrap();
        let key = RsaPrivateKey::from_pkcs8_der(&decode(
            fixture["runtimePrivatePkcs8"].as_str().unwrap(),
        ))
        .unwrap();
        let cek = zeroize::Zeroizing::new(
            key.decrypt(Oaep::new::<sha2::Sha256>(), &decode(parts[1]))
                .unwrap(),
        );
        let mut ciphertext = decode(parts[3]);
        ciphertext.extend(decode(parts[4]));
        let cipher = Aes256Gcm::new_from_slice(&cek).unwrap();
        let opened = cipher
            .decrypt(
                Nonce::from_slice(&decode(parts[2])),
                Payload {
                    msg: &ciphertext,
                    aad: parts[0].as_bytes(),
                },
            )
            .unwrap();
        let decoded: Value = serde_json::from_slice(&opened).unwrap();
        assert_eq!(decoded, payload);
        assert_eq!(decoded["expiresAtMs"], decoded["authorityExpiresAtMs"]);
        assert_eq!(decoded["providerExpiresAtMs"], 28_800_000);
        assert_eq!(decoded["actorId"], "member");
        assert_eq!(decoded["repository"], "team/private");
        assert_eq!(decoded["runtimeGeneration"], 7);
        let mut wrong_aad = parts[0].as_bytes().to_vec();
        wrong_aad.push(b'x');
        assert!(
            cipher
                .decrypt(
                    Nonce::from_slice(&decode(parts[2])),
                    Payload {
                        msg: &ciphertext,
                        aad: &wrong_aad
                    }
                )
                .is_err()
        );
    }
}
