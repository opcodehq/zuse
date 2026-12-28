//! Per-chat CLI homes keep saved accounts independent of the device's active login.
use super::*;
use zuse_providers::{
    HarnessError,
    credentials::{ACCOUNT_OPTION, ChildEnvironment, CredentialResolver},
};

impl AgentAccounts {
    /// Resolve through Zuse's existing account authority, never from a client-supplied path.
    pub(crate) async fn review_home(
        &self,
        harness: HarnessId,
        id: Option<&str>,
    ) -> Result<std::path::PathBuf, HarnessError> {
        if let Some(id) = id {
            let request: zuse_protocol::RunRequest=serde_json::from_value(serde_json::json!({"prompt":"review","cwd":"/tmp","sandbox":"workspace-write","modelOptions":{"zuseAgentAccount":id}})).map_err(|e|HarnessError::Protocol(e.to_string()))?;
            let environment = self
                .selected_environment(harness, Some(&request))
                .await?
                .ok_or_else(|| {
                    HarnessError::Protocol("Selected review account is unavailable".into())
                })?;
            let key = if harness == HarnessId::Codex {
                "CODEX_HOME"
            } else {
                "CLAUDE_CONFIG_DIR"
            };
            return environment
                .get(key)
                .map(std::path::PathBuf::from)
                .ok_or_else(|| {
                    HarnessError::Protocol("Selected review account has no runtime profile".into())
                });
        }
        Ok(if harness == HarnessId::Codex {
            self.inner.config.codex_home.clone()
        } else {
            self.inner.config.claude_config_dir.clone()
        })
    }

    pub(crate) fn stamp_selected_account(
        &self,
        harness: HarnessId,
        request: &mut zuse_protocol::RunRequest,
    ) {
        if let Some(id) = request
            .model_options
            .get(ACCOUNT_OPTION)
            .and_then(serde_json::Value::as_str)
        {
            let version = self
                .read_slots(harness)
                .iter()
                .find(|slot| slot.id == id)
                .map(|slot| {
                    format!(
                        "{:x}",
                        Sha256::digest(slot.credentials.to_string().as_bytes())
                    )
                })
                .unwrap_or_else(|| "unavailable".into());
            request
                .model_options
                .insert("zuseAgentAccountVersion".into(), version.into());
        }
    }
    pub(super) async fn selected_environment(
        &self,
        harness: HarnessId,
        request: Option<&zuse_protocol::RunRequest>,
    ) -> Result<Option<ChildEnvironment>, HarnessError> {
        let Some(value) = request.and_then(|r| r.model_options.get(ACCOUNT_OPTION)) else {
            return Ok(None);
        };
        let fail = || {
            HarnessError::Protocol(
                "Selected account is unavailable. Choose an account in the model picker.".into(),
            )
        };
        let id = value.as_str().ok_or_else(fail)?;
        // Match a stored row before using its id in a path.
        let _ops = self.inner.ops.lock().await;
        let slot = self
            .read_slots(harness)
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(fail)?;
        if id.len() != 16 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(fail());
        }
        self.inner.config.private_root().map_err(HarnessError::Io)?;
        let home = self.chat_home(harness, id);
        private_dir(&home).map_err(HarnessError::Io)?;
        let (source, env) = match harness {
            HarnessId::Codex => (&self.inner.config.codex_home, "CODEX_HOME"),
            HarnessId::ClaudeCode => (&self.inner.config.claude_config_dir, "CLAUDE_CONFIG_DIR"),
            _ => return Err(fail()),
        };
        // Only reseed on a new saved credential. CLI token renewals in this home
        // must survive subsequent launches and changes to the global account.
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(slot.credentials.to_string().as_bytes())
        );
        let marker = home.join("credential-version");
        if std::fs::read_to_string(&marker).ok().as_deref() != Some(&fingerprint) {
            let login = self.chat_home_login(harness, &slot).await;
            let credentials = if harness == HarnessId::ClaudeCode {
                // Keep shared MCP/plugin OAuth keys from the live store while
                // isolating the account's own OAuth tokens, matching `activate_claude`.
                let (live, _) = self.read_claude_credentials().await;
                compose_claude_credentials(&login, live.as_ref())
            } else {
                login
            };
            self.write_chat_home_credentials(harness, &home, &credentials)
                .await
                .map_err(|_| fail())?;
            if harness == HarnessId::ClaudeCode {
                let mut config = read_json(&self.inner.config.claude_config_file)
                    .unwrap_or_else(|| serde_json::json!({}));
                if let Some(object) = config.as_object_mut() {
                    let (oauth_account, user_id) = match &slot.claude_config {
                        Some(cc) => (cc.get("oauthAccount").cloned(), cc.get("userID").cloned()),
                        None => (None, None),
                    };
                    object.insert(
                        "oauthAccount".into(),
                        oauth_account.unwrap_or_else(|| {
                            serde_json::json!({
                                "accountUuid": slot.account_key,
                                "emailAddress": slot.profile.email,
                                "organizationName": slot.profile.organization,
                                "displayName": slot.profile.display_name,
                            })
                        }),
                    );
                    match user_id.filter(|v| v.is_string()) {
                        Some(user_id) => {
                            object.insert("userID".into(), user_id);
                        }
                        None => {
                            object.remove("userID");
                        }
                    }
                }
                write_file_atomic(
                    &home.join(".claude.json"),
                    config.to_string().as_bytes(),
                    true,
                )
                .map_err(|_| fail())?;
            }
            write_file_atomic(&marker, fingerprint.as_bytes(), true).map_err(|_| fail())?;
        }
        // Keep user settings and transcript locations available, without sharing auth.
        for name in if harness == HarnessId::Codex {
            &[
                "config.toml",
                "sessions",
                "archived_sessions",
                "skills",
                "generated_images",
            ][..]
        } else {
            &["settings.json", "projects", "skills", "commands", "plugins"][..]
        } {
            let from = source.join(name);
            let to = home.join(name);
            if matches!(
                *name,
                "sessions" | "archived_sessions" | "generated_images" | "projects"
            ) {
                std::fs::create_dir_all(&from).map_err(HarnessError::Io)?;
            }
            if from.exists() && !to.exists() {
                let from = std::fs::canonicalize(from).map_err(HarnessError::Io)?;
                #[cfg(unix)]
                std::os::unix::fs::symlink(&from, &to).map_err(HarnessError::Io)?;
                #[cfg(windows)]
                if from.is_dir() {
                    std::os::windows::fs::symlink_dir(&from, &to).map_err(HarnessError::Io)?;
                } else {
                    std::fs::copy(&from, &to).map_err(HarnessError::Io)?;
                }
            }
        }
        Ok(Some(ChildEnvironment::new(
            env,
            zeroize::Zeroizing::new(home.to_string_lossy().into_owned()),
        )))
    }
}

pub(crate) struct CodexAccounts(pub AgentAccounts);
#[async_trait::async_trait]
impl CredentialResolver for CodexAccounts {
    async fn environment(&self) -> Result<ChildEnvironment, HarnessError> {
        Ok(ChildEnvironment::empty())
    }
    async fn environment_for(
        &self,
        request: Option<&zuse_protocol::RunRequest>,
    ) -> Result<Option<ChildEnvironment>, HarnessError> {
        self.0.selected_environment(HarnessId::Codex, request).await
    }
    fn revalidates(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::super::provider_tests::jwt;
    use super::*;
    fn request(id: &str) -> zuse_protocol::RunRequest {
        serde_json::from_value(serde_json::json!({"prompt":"hello","cwd":"/tmp","sandbox":"workspace-write","modelOptions":{"zuseAgentAccount":id}})).unwrap()
    }
    fn slot(id: &str, harness: HarnessId) -> Slot {
        Slot {
            id: id.into(),
            harness,
            account_key: id.into(),
            profile: SlotProfile {
                email: format!("{id}@example.test"),
                display_name: None,
                organization: None,
                plan: None,
                auth_kind: AgentAuthKind::Oauth,
            },
            credentials: serde_json::json!({"token":id}),
            claude_config: None,
            saved_at: 1,
            created_at: Some(1),
            store_key: None,
        }
    }
    #[tokio::test]
    async fn selected_accounts_have_independent_homes_and_keep_renewed_credentials() {
        for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
            let dir = tempfile::tempdir().unwrap();
            let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(dir.path()));
            let a = slot("aaaaaaaaaaaaaaaa", harness);
            let b = slot("bbbbbbbbbbbbbbbb", harness);
            accounts.write_slot(&a).unwrap();
            accounts.write_slot(&b).unwrap();
            let env = if harness == HarnessId::Codex {
                "CODEX_HOME"
            } else {
                "CLAUDE_CONFIG_DIR"
            };
            let first = accounts
                .selected_environment(harness, Some(&request(&a.id)))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                accounts.review_home(harness, Some(&a.id)).await.unwrap(),
                std::path::PathBuf::from(first.get(env).unwrap())
            );
            let second = accounts
                .selected_environment(harness, Some(&request(&b.id)))
                .await
                .unwrap()
                .unwrap();
            let mut cmd_a = zuse_providers::process::Command::new("probe");
            let mut cmd_b = zuse_providers::process::Command::new("probe");
            first.apply(&mut cmd_a);
            second.apply(&mut cmd_b);
            let home = |cmd: &mut zuse_providers::process::Command| -> PathBuf {
                cmd.as_std_mut()
                    .get_envs()
                    .find(|(key, _)| *key == env)
                    .unwrap()
                    .1
                    .unwrap()
                    .into()
            };
            let home_a = home(&mut cmd_a);
            let home_b = home(&mut cmd_b);
            assert_ne!(home_a, home_b);
            let auth = if harness == HarnessId::Codex {
                "auth.json"
            } else {
                ".credentials.json"
            };
            assert_eq!(read_json(&home_a.join(auth)), Some(a.credentials.clone()));
            assert_eq!(read_json(&home_b.join(auth)), Some(b.credentials.clone()));
            if harness == HarnessId::ClaudeCode {
                let cfg_a = read_json(&home_a.join(".claude.json")).unwrap();
                let cfg_b = read_json(&home_b.join(".claude.json")).unwrap();
                assert_eq!(cfg_a["oauthAccount"]["emailAddress"], a.profile.email);
                assert_eq!(cfg_b["oauthAccount"]["emailAddress"], b.profile.email);
            }
            std::fs::write(home_a.join(auth), "{\"token\":\"renewed\"}").unwrap();
            accounts
                .selected_environment(harness, Some(&request(&a.id)))
                .await
                .unwrap();
            assert_eq!(read_json(&home_a.join(auth)).unwrap()["token"], "renewed");
            std::fs::remove_file(
                accounts
                    .slots_dir(harness)
                    .unwrap()
                    .join(format!("{}.json", a.id)),
            )
            .unwrap();
            assert!(
                accounts
                    .selected_environment(harness, Some(&request(&a.id)))
                    .await
                    .is_err()
            );
            assert!(
                accounts
                    .selected_environment(harness, Some(&request("../../invalid")))
                    .await
                    .is_err()
            );
            assert!(
                accounts
                    .selected_environment(harness, None)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }

    /// Zuse changes the saved login when it passes on a renewed one or switches
    /// to the account. A chat may have renewed its own since, and a login's old
    /// tokens are dead: installing them would sign the account out.
    #[tokio::test]
    async fn a_changed_saved_login_never_replaces_newer_tokens() {
        for (harness, auth) in [
            (HarnessId::Codex, "auth.json"),
            (HarnessId::ClaudeCode, ".credentials.json"),
        ] {
            let mut slot = slot("aaaaaaaaaaaaaaaa", harness);
            // Codex says when it renewed a login, Claude when it expires.
            let login = |token: &str, at: i64| match harness {
                HarnessId::Codex => serde_json::json!({
                    "tokens": {
                        "id_token": jwt(serde_json::json!({ "email": "aaaaaaaaaaaaaaaa" })),
                        "access_token": token,
                    },
                    "last_refresh": (at > 0).then_some(at),
                }),
                _ => serde_json::json!({
                    "claudeAiOauth": { "accessToken": token, "expiresAt": at },
                }),
            };
            let dir = tempfile::tempdir().unwrap();
            let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(dir.path()));
            let file = accounts.chat_home(harness, &slot.id).join(auth);
            let mut steps = vec![
                // What a chat renewed, the saved login, and what the next chat runs on.
                (None, login("first", 10), login("first", 10)),
                (
                    Some(login("chat", 30)),
                    login("passed on", 20),
                    login("chat", 30),
                ),
                (None, login("signed in", 40), login("signed in", 40)),
                // It doesn't say how old it is.
                (None, login("undated", 0), login("undated", 0)),
            ];
            if harness == HarnessId::ClaudeCode {
                // What its CLI leaves of a login it can't renew.
                steps.push((Some(login("chat", 50)), login("", 0), login("chat", 50)));
            }
            for (renewed, saved, used) in steps {
                if let Some(renewed) = renewed {
                    std::fs::write(&file, renewed.to_string()).unwrap();
                }
                slot.credentials = saved;
                accounts.write_slot(&slot).unwrap();
                accounts
                    .selected_environment(harness, Some(&request(&slot.id)))
                    .await
                    .unwrap();
                assert_eq!(read_json(&file), Some(used));
            }
        }
    }
}
