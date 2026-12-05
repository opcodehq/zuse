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
        let home = self
            .inner
            .config
            .private_root()
            .map_err(HarnessError::Io)?
            .join("chat-homes")
            .join(harness_slug(harness))
            .join(id);
        private_dir(&home).map_err(HarnessError::Io)?;
        let (source, auth, env) = match harness {
            HarnessId::Codex => (&self.inner.config.codex_home, "auth.json", "CODEX_HOME"),
            HarnessId::ClaudeCode => (
                &self.inner.config.claude_config_dir,
                ".credentials.json",
                "CLAUDE_CONFIG_DIR",
            ),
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
            #[cfg(target_os = "macos")]
            if harness == HarnessId::ClaudeCode {
                let service = claude_keychain_service(Some(&home));
                if keychain::has_item(&service).await {
                    keychain::write_credentials(&service, &slot.credentials.to_string())
                        .await
                        .map_err(|_| fail())?;
                }
            }
            write_file_atomic(
                &home.join(auth),
                slot.credentials.to_string().as_bytes(),
                true,
            )
            .map_err(|_| fail())?;
            if harness == HarnessId::ClaudeCode {
                let mut config = read_json(&self.inner.config.claude_config_file)
                    .unwrap_or_else(|| serde_json::json!({}));
                if let Some(object) = config.as_object_mut() {
                    object.remove("oauthAccount");
                    object.remove("userID");
                    if let Some(identity) = slot
                        .claude_config
                        .as_ref()
                        .and_then(serde_json::Value::as_object)
                    {
                        object.extend(identity.clone());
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
    #[cfg(unix)]
    #[tokio::test]
    async fn two_claude_accounts_run_concurrently_without_switching_the_device_login() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(dir.path()));
        let a = slot("aaaaaaaaaaaaaaaa", HarnessId::ClaudeCode);
        let b = slot("bbbbbbbbbbbbbbbb", HarnessId::ClaudeCode);
        accounts.write_slot(&a).unwrap();
        accounts.write_slot(&b).unwrap();
        let global_auth = accounts
            .inner
            .config
            .claude_config_dir
            .join(".credentials.json");
        private_dir(&accounts.inner.config.claude_config_dir).unwrap();
        std::fs::write(&global_auth, r#"{"token":"device-login"}"#).unwrap();
        let resolver = super::super::ClaudeConnections(accounts.clone());
        let request_a = request(&a.id);
        let request_b = request(&b.id);
        let (env_a, env_b) = tokio::join!(
            resolver.environment_for(Some(&request_a)),
            resolver.environment_for(Some(&request_b)),
        );
        let env_a = env_a.unwrap().unwrap();
        let env_b = env_b.unwrap().unwrap();
        assert_ne!(
            env_a.get("CLAUDE_CONFIG_DIR"),
            env_b.get("CLAUDE_CONFIG_DIR")
        );
        let launch = |environment: &ChildEnvironment, side: &str, other: &str| {
            let mut command = zuse_providers::process::Command::new("sh");
            environment.apply(&mut command);
            command
                .env("PAIR_DIR", dir.path())
                .env("SIDE", side)
                .env("OTHER", other);
            command.args([
                "-c",
                r#"
                touch "$PAIR_DIR/$SIDE"
                while [ ! -f "$PAIR_DIR/$OTHER" ]; do sleep 0.01; done
                cat "$CLAUDE_CONFIG_DIR/.credentials.json"
            "#,
            ]);
            command.kill_on_drop(true);
            command
        };
        let mut command_a = launch(&env_a, "a-ready", "b-ready");
        let mut command_b = launch(&env_b, "b-ready", "a-ready");
        let (out_a, out_b) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(command_a.output(), command_b.output())
        })
        .await
        .expect("both account processes must run at the same time");
        for (output, expected) in [
            (out_a.unwrap(), a.credentials),
            (out_b.unwrap(), b.credentials),
        ] {
            assert!(output.status.success());
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
                expected
            );
        }
        assert_eq!(read_json(&global_auth).unwrap()["token"], "device-login");
    }
}
