//! What a conversation runs with, shared by everyone in it. The session row
//! owns it: the latest pick or accepted message wins, in the order of the
//! computer's mailbox revision. A computer's own copy is a cache, brought up
//! to date by its lease poll; a pick made there is sent here.
use super::super::task_commands::{
    catalogs, command_mode, drop_device_model_options, launch_config, require_model, session_config,
};
use super::*;
use crate::access::Access;
use zuse_protocol::{
    ChatConfig,
    messages::{ComputerPick, SettingsPick, SettingsView},
};

/// [`SettingsPick`]'s fields an Intern's conversation does not let anyone
/// change: its access policy decides them.
const INTERN_FIXED: [&str; 1] = ["access"];
/// Conversations one lease page brings up to date.
const PUSHED: i64 = 64;

/// Whether `session` is a conversation with this computer's own Intern: the
/// first coordinator, or one that replaced it.
fn with_intern(row: &Value, session: &str) -> bool {
    crate::store::Workspace::intern_id(row).is_some_and(|intern| {
        zuse_protocol::interns::COORDINATOR_CHAT_PREFIXES
            .iter()
            .filter_map(|prefix| session.strip_prefix(prefix)?.strip_prefix(intern))
            .filter_map(|rest| rest.strip_prefix('-'))
            .any(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn invalid() -> ApiError {
    error("cloud_task_session_config_invalid")
}

impl RuntimeControl {
    /// The session row's sealed metadata and its settings revision.
    async fn conversation_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<(Value, Value), ApiError> {
        let entry: Value = sqlx::query_scalar("SELECT to_jsonb(s) FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND session_id=$2 AND state='active'")
            .bind(required(row, "workspace_id")?).bind(session).fetch_optional(&mut **tx).await?
            .ok_or_else(|| error("cloud_task_session_not_registered"))?;
        let metadata = self.task_session_metadata(row, &entry)?;
        Ok((entry, metadata))
    }

    async fn view_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        entry: &Value,
        metadata: &Value,
    ) -> Result<SettingsView, ApiError> {
        let session = required(entry, "session_id")?;
        let (policy, _) = self.task_policy_tx(tx, row).await?;
        let settings = session_config(row, &policy, session, metadata)
            .map(|saved| {
                let mut selection = saved.config;
                selection["plan"] = json!(selection["plan"] == true);
                if metadata["payer"].is_object() {
                    selection["payer"] = metadata["payer"].clone();
                }
                if with_intern(row, session) {
                    selection["sandbox"] = launch_config(&policy)["sandbox"].clone();
                }
                serde_json::from_value(selection).map_err(|_| invalid())
            })
            .transpose()?;
        Ok(SettingsView {
            session_id: session.into(),
            settings,
            revision: entry["settings_revision"].as_i64().unwrap_or(0),
            changed_by: entry["settings_actor_id"].as_str().map(str::to_owned),
            changed_at: entry["settings_updated_at"].as_i64(),
            fixed: if with_intern(row, session) {
                INTERN_FIXED.map(str::to_owned).to_vec()
            } else {
                vec![]
            },
        })
    }

    /// The settings of `session` for a read that already checked access;
    /// `None` while this part is off or it is no conversation of the row.
    pub(in crate::runtime) async fn settings_view_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
    ) -> Result<Option<SettingsView>, ApiError> {
        if !self.message_parts.on(Part::Settings) || !command_mode(row) {
            return Ok(None);
        }
        match self.conversation_tx(tx, row, session).await {
            Ok((entry, metadata)) => Ok(Some(self.view_tx(tx, row, &entry, &metadata).await?)),
            Err(missing) if missing.code == "cloud_task_session_not_registered" => Ok(None),
            Err(other) => Err(other),
        }
    }

    fn settings_on(&self) -> Result<(), ApiError> {
        if self.message_parts.on(Part::Settings) {
            Ok(())
        } else {
            // An app reads this as a server without the endpoint.
            Err(ApiError::not_found("cloud_conversation_settings_off"))
        }
    }

    pub async fn conversation_settings(
        &self,
        id: &str,
        access: &Access,
        session: &str,
    ) -> Result<SettingsView, ApiError> {
        self.settings_on()?;
        let fresh = self
            .scope_chat_actor(id, access, crate::access::ChatOperation::Read)
            .await?;
        let mut tx = self.pool.begin().await?;
        let row = self
            .task_read_workspace_tx(&mut tx, id, fresh.as_ref().map_or(access, |(a, _)| a))
            .await?;
        if fresh.is_some_and(|(_, policy)| !policy.matches(&row)) {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        let (entry, metadata) = self.conversation_tx(&mut tx, &row, session).await?;
        let view = self.view_tx(&mut tx, &row, &entry, &metadata).await?;
        tx.commit().await?;
        Ok(view)
    }

    /// A pick in an app. It never wakes the computer and never touches a turn.
    pub async fn pick_settings(
        &self,
        id: &str,
        access: &Access,
        session: &str,
        pick: &SettingsPick,
        now: i64,
    ) -> Result<SettingsView, ApiError> {
        self.settings_on()?;
        let fresh = self
            .scope_chat_actor(id, access, crate::access::ChatOperation::Write)
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        if fresh
            .as_ref()
            .is_some_and(|(_, policy)| !policy.matches(&row))
        {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        let access = fresh.as_ref().map_or(access, |(access, _)| access);
        self.authorize_task_command_row(&row, access, true)?;
        // A new Intern's conversation is known from its launch.
        self.expect_coordinator_tx(&mut tx, &row, session, now)
            .await?;
        let view = self
            .pick_tx(
                &mut tx,
                &row,
                Some(&access.actor.account_id),
                session,
                pick,
                now,
            )
            .await?;
        tx.commit().await?;
        let _ = self.mailbox_changes.send(Arc::from(id));
        Ok(view)
    }

    /// A pick made on the computer by an app from before [`Self::pick_settings`].
    /// The computer checked who may change its chats, but not who this was.
    pub async fn runtime_pick_settings(
        &self,
        id: &str,
        credential: &str,
        report: &ComputerPick,
        now: i64,
    ) -> Result<SettingsView, ApiError> {
        self.settings_on()?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        super::super::mailbox::runtime_auth(&row, credential, now)?;
        if !command_mode(&row) || blocked(&row) {
            return Err(error("cloud_workspace_unavailable"));
        }
        let view = self
            .pick_tx(&mut tx, &row, None, &report.session_id, &report.pick, now)
            .await?;
        tx.commit().await?;
        let _ = self.mailbox_changes.send(Arc::from(id));
        Ok(view)
    }

    async fn pick_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        actor: Option<&str>,
        session: &str,
        pick: &SettingsPick,
        now: i64,
    ) -> Result<SettingsView, ApiError> {
        let id = required(row, "workspace_id")?;
        if pick.access.is_some() && with_intern(row, session) {
            return Err(ApiError::forbidden("cloud_task_settings_fixed"));
        }
        let (entry, metadata) = self.conversation_tx(tx, row, session).await?;
        let current = self.view_tx(tx, row, &entry, &metadata).await?;
        let (policy, _) = self.task_policy_tx(tx, row).await?;
        // A conversation nothing was picked or sent in starts from the
        // computer's launch settings, as its first message would.
        let mut config: ChatConfig = serde_json::from_value(
            current
                .settings
                .as_ref()
                .map_or_else(|| launch_config(&policy), |settings| json!(settings)),
        )
        .map_err(|_| invalid())?;
        let mut payer = current.settings.and_then(|settings| settings.payer);
        if let Some(model) = &pick.model {
            let mut options = model.model_options.clone();
            drop_device_model_options(&mut options);
            catalogs::cli::require_run(tx, id, model.harness, &model.model).await?;
            require_model(
                policy.catalog_for(&model.harness)?,
                &model.model,
                model.reasoning,
                &options,
            )?;
            let same = config.harness == model.harness
                && config.model.as_deref() == Some(model.model.as_str());
            payer = model.payer.clone().or(payer.filter(|_| same));
            config.harness = model.harness;
            config.model = Some(model.model.clone());
            config.reasoning = model.reasoning;
            config.model_options = options;
        }
        if let Some(access) = pick.access {
            config.sandbox = access;
        }
        if let Some(plan) = pick.plan {
            config.plan = plan;
        }
        let owner = required(row, "account_id")?;
        let changed = self
            .save_settings_tx(tx, row, session, metadata, config, payer, actor, now)
            .await?;
        if changed {
            sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-progress',$2,$3,'{\"commandAdmissionVersion\":2,\"settingsChanged\":true}'::jsonb,$4)")
                .bind(owner).bind(session).bind(id).bind(now).execute(&mut **tx).await?;
        }
        let (entry, metadata) = self.conversation_tx(tx, row, session).await?;
        self.view_tx(tx, row, &entry, &metadata).await
    }

    /// The conversation's settings follow the message that was just accepted,
    /// and only then: a message promoted later never brings back what it was
    /// queued with. Settings this computer does not offer are not recorded.
    /// The message itself tells apps that something changed.
    pub(in crate::runtime) async fn record_settings_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        sender: &Access,
        session: &str,
        selection: &wire::RunSelection,
        now: i64,
    ) -> Result<(), ApiError> {
        let (policy, _) = self.task_policy_tx(tx, row).await?;
        if !policy
            .catalog_for(&selection.harness)
            .is_ok_and(|catalog| catalog.resolve_model(&selection.model).is_some())
        {
            return Ok(());
        }
        let id = required(row, "workspace_id")?;
        let entry: Value = sqlx::query_scalar("SELECT to_jsonb(s) FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND session_id=$2")
            .bind(id).bind(session).fetch_one(&mut **tx).await?;
        let metadata = self.task_session_metadata(row, &entry)?;
        if !metadata.is_object() {
            return Err(ApiError::unavailable("cloud_task_session_unavailable"));
        }
        let mut options = selection.model_options.clone();
        drop_device_model_options(&mut options);
        let recorded = &metadata["config"];
        let same = recorded["harness"] == json!(selection.harness)
            && recorded["model"] == selection.model.as_str();
        let known = metadata.get("payer").cloned().filter(|_| same);
        let payer = selection
            .payer
            .clone()
            .or_else(|| serde_json::from_value(known?).ok());
        let config = ChatConfig {
            harness: selection.harness,
            model: Some(selection.model.clone()),
            reasoning: selection.reasoning,
            model_options: options,
            sandbox: selection.sandbox,
            plan: selection.plan.unwrap_or(false),
        };
        self.save_settings_tx(
            tx,
            row,
            session,
            metadata,
            config,
            payer,
            Some(&sender.actor.account_id),
            now,
        )
        .await?;
        Ok(())
    }

    /// The one write. Settings that did not change keep their revision.
    #[allow(clippy::too_many_arguments)]
    async fn save_settings_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
        mut metadata: Value,
        config: ChatConfig,
        payer: Option<zuse_protocol::cloud_launch::Payer>,
        actor: Option<&str>,
        now: i64,
    ) -> Result<bool, ApiError> {
        let id = required(row, "workspace_id")?;
        let recorded = serde_json::from_value::<ChatConfig>(metadata["config"].clone()).ok();
        let payer = payer.map_or(Value::Null, |payer| json!(payer));
        if recorded.as_ref() == Some(&config) && metadata["payer"] == payer {
            return Ok(false);
        }
        // Written out in full, as earlier servers read it.
        metadata["config"] = json!({"harness":config.harness,"model":config.model,"reasoning":config.reasoning,"modelOptions":config.model_options,"sandbox":config.sandbox,"plan":config.plan});
        metadata["payer"] = payer;
        let sealed =
            self.seal_session_metadata(required(row, "account_id")?, id, session, &metadata)?;
        let revision = super::super::mailbox::settings_revision(tx, id).await?;
        sqlx::query("UPDATE zuse_rust_task_command_sessions SET metadata_ciphertext=$3,settings_revision=$4,settings_actor_id=$5,settings_updated_at=$6 WHERE workspace_id=$1 AND session_id=$2")
            .bind(id).bind(session).bind(sealed).bind(revision).bind(actor).bind(now).execute(&mut **tx).await?;
        Ok(true)
    }

    /// What changed since the computer last read, oldest first.
    pub(in crate::runtime) async fn settings_since_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        after: Option<i64>,
    ) -> Result<Vec<SettingsView>, ApiError> {
        let Some(after) =
            after.filter(|_| self.message_parts.on(Part::Settings) && command_mode(row))
        else {
            return Ok(vec![]);
        };
        let entries: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(s) FROM zuse_rust_task_command_sessions s WHERE workspace_id=$1 AND settings_revision>$2 AND state='active' ORDER BY settings_revision LIMIT $3")
            .bind(required(row, "workspace_id")?).bind(after).bind(PUSHED).fetch_all(&mut **tx).await?;
        let mut views = Vec::with_capacity(entries.len());
        for entry in &entries {
            let metadata = self.task_session_metadata(row, entry)?;
            views.push(self.view_tx(tx, row, entry, &metadata).await?);
        }
        Ok(views)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_its_own_interns_conversations_have_fixed_access() {
        let row = json!({"request_config":{
            "computerPurpose":zuse_protocol::interns::COMPUTER_PURPOSE,
            zuse_protocol::interns::LAUNCH_KEY:{"zapperId":"release"}}});
        let first = zuse_protocol::interns::first_coordinator_chat("release");
        assert!(with_intern(&row, &first));
        let replaced = format!("{}12", first.strip_suffix('0').unwrap());
        assert!(with_intern(&row, &replaced));
        for other in [
            zuse_protocol::interns::first_coordinator_chat("another"),
            format!("{first}-tab"),
            "session".into(),
        ] {
            assert!(!with_intern(&row, &other), "{other}");
        }
        assert!(!with_intern(&json!({"request_config":{}}), &first));
    }
}
