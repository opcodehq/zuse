use super::*;
use zuse_protocol::interns::InternAction;
use zuse_protocol::lead::LeadCommand;

/// A new Intern's first turn, for its computer to admit.
type Introduction = (String, zuse_doc::SessionCommandEntry);

impl EngineRpc {
    /// A new Intern is asked of the account authority, which answers at once:
    /// its computer creates the Intern and its first turn when it starts, and
    /// the Intern's page shows that start or its failure. Every other call
    /// goes to the computer's engine through the server's relay.
    pub(super) async fn cloud_intern(
        &self,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if !crate::cloud::beta_enabled() {
            return Err(RpcError::Failed(crate::cloud::BETA_MESSAGE.into()));
        }
        use zuse_protocol::interns::CloudInternTarget;
        let failed = |e: anyhow::Error| RpcError::Failed(e.to_string());
        let (target, expected_account, expected_organization) =
            CloudInternTarget::take(&mut params).map_err(RpcError::Failed)?;
        let auth = crate::cloud::identity::CloudIdentity::workspace(self.auth()?.clone())
            .with_account(self.account.clone());
        let account = auth.user_id();
        let organization = auth.state().org_id().map(str::to_owned);
        if params.get("_internActor").is_some() || params.get("_internWorkerChatId").is_some() {
            return Err(RpcError::Failed("This Intern request is invalid.".into()));
        }
        match account_scope(
            &expected_account,
            expected_organization.as_deref(),
            account.as_deref(),
            organization.as_deref(),
        ) {
            AccountScope::Same => {}
            // Signing in, a token refresh, or workspace auth not loaded yet:
            // nothing changed, the next read works (2026-12-21, a team
            // Intern's Automations said "Your account changed").
            AccountScope::NotReady => {
                return Err(RpcError::Failed(
                    "Connecting to your Cloud account. This refreshes on its own.".into(),
                ));
            }
            AccountScope::Changed => {
                return Err(RpcError::Failed(
                    "Your account changed. Choose where this Intern runs again.".into(),
                ));
            }
        }
        let object = params
            .as_object_mut()
            .ok_or_else(|| RpcError::Failed("This Intern request is invalid.".into()))?;
        object.remove("targetDeviceId");
        let workspace = match target {
            CloudInternTarget::Create(create) => {
                if method != zuse_protocol::control::INTERN_COMMAND {
                    return Err(RpcError::Failed(
                        "A cloud computer is only created for a new Intern.".into(),
                    ));
                }
                let create = cloud_create_request(&mut params, create)?;
                let result = crate::cloud::handle(&auth, methods::CLOUD_CREATE, create)
                    .await
                    .map_err(failed)?;
                return RpcReply::value(&accepted_intern(&params, &result)?);
            }
            CloudInternTarget::Computer(workspace) => workspace,
        };
        // A cloud Intern lives on its own computer: deleting the Intern
        // deletes that computer, without waking it first.
        if method == zuse_protocol::control::INTERN_COMMAND
            && let Some(command) = zuse_protocol::interns::parse_command(params.clone())
                .ok()
                .filter(|command| matches!(command.action, InternAction::Delete))
        {
            crate::cloud::handle(
                &auth,
                methods::CLOUD_INTERN_COMPUTER_DELETE,
                serde_json::json!({
                    "internId": command.intern_id,
                    "expectedAccountId": account,
                    "expectedOrganizationId": organization,
                }),
            )
            .await
            .map_err(failed)?;
            return RpcReply::value(
                // Also under its pre-rename key, which apps from before the
                // rename read from a relayed engine.
                &serde_json::json!({
                    "cloudInternDeleted": command.intern_id,
                    "cloudZapperDeleted": command.intern_id,
                }),
            );
        }
        let workspace = workspace.as_str();
        // Relayed by the server, which decides who may make the call; this
        // engine never connects to the computer for it.
        let mut value = crate::cloud::intern_call(
            crate::cloud::CloudApi::shared().map_err(failed)?,
            &auth,
            workspace,
            method,
            params,
            std::time::Duration::from_secs(180),
        )
        .await
        .map_err(failed)?;
        if value.is_object() {
            value["cloudWorkspaceId"] = serde_json::json!(workspace);
        }
        RpcReply::value(&value)
    }

    /// An Intern's automations, for the owner or (with `_internActor`, which
    /// only the control gate sets) the Intern itself.
    pub(super) async fn intern_automations(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let service = self
            .automations
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Automations are unavailable on this engine".into()))?;
        let intern = params["internId"]
            .as_str()
            .ok_or_else(|| RpcError::BadParams("internId is required".into()))?
            .to_owned();
        let by_intern = params.get("_internActor").is_some();
        let action =
            serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?;
        RpcReply::value(
            &service
                .for_intern(&intern, by_intern, action)
                .await
                .map_err(RpcError::Failed)?,
        )
    }

    pub(super) async fn intern_slack(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let failed = |e: anyhow::Error| RpcError::Failed(e.to_string());
        let interns = self
            .interns
            .as_ref()
            .ok_or_else(|| RpcError::Capability("interns.v1".into()))?;
        let intern = params["internId"]
            .as_str()
            .ok_or_else(|| RpcError::BadParams("internId is required".into()))?;
        let intern = interns.get(intern).map_err(failed)?;
        let chat = intern.coordinator_chat_id.clone();
        // The message being answered says whether a person asked for this.
        let turn = self
            .doc_host
            .open_local(&chat)
            .ok()
            .and_then(|handle| handle.doc().read_entries().ok())
            .and_then(|entries| interns.post_turn(&chat, &entries));
        let action =
            serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?;
        RpcReply::value(
            &interns
                .slack_call(&intern, action, turn)
                .await
                .map_err(failed)?,
        )
    }

    pub(super) async fn intern_discord(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let failed = |e: anyhow::Error| RpcError::Failed(e.to_string());
        let interns = self
            .interns
            .as_ref()
            .ok_or_else(|| RpcError::Capability("interns.v1".into()))?;
        let intern = params["internId"]
            .as_str()
            .ok_or_else(|| RpcError::BadParams("internId is required".into()))?;
        let intern = interns.get(intern).map_err(failed)?;
        let chat = intern.coordinator_chat_id.clone();
        let turn = self
            .doc_host
            .open_local(&chat)
            .ok()
            .and_then(|handle| handle.doc().read_entries().ok())
            .and_then(|entries| interns.post_turn(&chat, &entries));
        let action =
            serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?;
        RpcReply::value(
            &interns
                .discord_call(&intern, action, turn)
                .await
                .map_err(failed)?,
        )
    }

    pub(super) async fn team_memory(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let failed = |e: anyhow::Error| RpcError::Failed(e.to_string());
        let interns = self
            .interns
            .as_ref()
            .ok_or_else(|| RpcError::Capability(zuse_protocol::interns::CAPABILITY.into()))?;
        let action = params["action"]
            .as_str()
            .ok_or_else(|| RpcError::BadParams("action is required".into()))?;
        match action {
            "list" => {
                let files = interns.team_memory_list().map_err(failed)?;
                RpcReply::value(&serde_json::json!({ "files": files }))
            }
            "read" => {
                let path = params["path"]
                    .as_str()
                    .ok_or_else(|| RpcError::BadParams("path is required".into()))?;
                let version = params["version"]
                    .as_u64()
                    .map(|v| {
                        u32::try_from(v).map_err(|_| RpcError::BadParams("invalid version".into()))
                    })
                    .transpose()?;
                let file = interns.team_memory_read(path, version).map_err(failed)?;
                RpcReply::value(&file)
            }
            "search" => {
                let query = params["query"]
                    .as_str()
                    .ok_or_else(|| RpcError::BadParams("query is required".into()))?;
                let hits = interns.team_memory_search(query).map_err(failed)?;
                RpcReply::value(&serde_json::json!({ "hits": hits }))
            }
            "history" => {
                let path = params["path"]
                    .as_str()
                    .ok_or_else(|| RpcError::BadParams("path is required".into()))?;
                let versions = interns.team_memory_history(path).map_err(failed)?;
                RpcReply::value(&serde_json::json!({ "path": path, "versions": versions }))
            }
            "write" => {
                let path = params["path"]
                    .as_str()
                    .ok_or_else(|| RpcError::BadParams("path is required".into()))?;
                let content = params["content"]
                    .as_str()
                    .ok_or_else(|| RpcError::BadParams("content is required".into()))?;
                let expected = params["expectedVersion"]
                    .as_u64()
                    .ok_or_else(|| RpcError::BadParams("expectedVersion is required".into()))
                    .and_then(|v| {
                        u32::try_from(v)
                            .map_err(|_| RpcError::BadParams("invalid expectedVersion".into()))
                    })?;
                let command_id = params["commandId"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("team-mem-{}", uuid::Uuid::new_v4()));
                let version = interns
                    .team_memory_write(&command_id, path, content, expected)
                    .map_err(failed)?;
                RpcReply::value(&serde_json::json!({
                    "path": path,
                    "version": version,
                    "ok": true,
                }))
            }
            "seed" => {
                let repo_path = self.resolve_team_memory_seed_repo(&params)?;
                let overwrite = params["overwrite"].as_bool().unwrap_or(false);
                let command_id = params["commandId"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("team-mem-seed-{}", uuid::Uuid::new_v4()));
                let report = interns
                    .team_memory_seed_from_repo(&repo_path, &command_id, overwrite)
                    .map_err(failed)?;
                RpcReply::value(&report)
            }
            other => Err(RpcError::BadParams(format!(
                "Unknown team_memory action: {other}"
            ))),
        }
    }

    /// Resolve the local repository directory for `TeamMemory { action: "seed" }`.
    /// Accepts an explicit `spaceId`, an explicit `repoPath` (restricted to
    /// registered spaces when called by an Intern), or falls back to the first
    /// registered space on this device.
    fn resolve_team_memory_seed_repo(
        &self,
        params: &serde_json::Value,
    ) -> Result<std::path::PathBuf, RpcError> {
        let from_intern = params.get("_internActor").is_some();
        if let Some(space_id) = params["spaceId"].as_str().filter(|s| !s.trim().is_empty()) {
            let space = self
                .workspace
                .space(space_id)
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .ok_or_else(|| RpcError::BadParams("repository is not registered".into()))?;
            if space.device_id != self.doc_host.device_id() {
                return Err(RpcError::BadParams("repository device mismatch".into()));
            }
            return Ok(std::path::PathBuf::from(space.path));
        }
        if let Some(repo_path) = params["repoPath"].as_str().filter(|s| !s.trim().is_empty()) {
            if from_intern {
                let device = self.doc_host.device_id();
                let spaces = self
                    .workspace
                    .read_spaces()
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let registered = spaces
                    .into_iter()
                    .any(|s| s.device_id == device && s.path == repo_path);
                if !registered {
                    return Err(RpcError::BadParams(
                        "repoPath must match a registered repository on this device".into(),
                    ));
                }
            }
            return Ok(std::path::PathBuf::from(repo_path));
        }
        let device = self.doc_host.device_id();
        let space = self
            .workspace
            .read_spaces()
            .map_err(|e| RpcError::Failed(e.to_string()))?
            .into_iter()
            .find(|s| s.device_id == device)
            .ok_or_else(|| {
                RpcError::BadParams(
                    "No registered repository found on this device; pass spaceId or repoPath"
                        .into(),
                )
            })?;
        Ok(std::path::PathBuf::from(space.path))
    }

    pub fn set_website_connector(
        &mut self,
        connector: std::sync::Arc<dyn crate::website::Connector>,
    ) {
        self.website_connector = connector;
    }

    pub(super) async fn intern_website(
        &self,
        intern: zuse_protocol::interns::Intern,
        args: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        use crate::website::{Prompt, Site};
        use zuse_protocol::interns::InternStatus;
        let denied = || RpcError::Failed("Private website request unavailable".into());
        let prompt: Prompt = serde_json::from_value(args).map_err(|_| denied())?;
        let store = self.interns.as_ref().ok_or_else(denied)?;
        let chat = &intern.coordinator_chat_id;
        let turn = self.sessions.website_turn(chat).ok_or_else(denied)?;
        let (owner, session, _) = self
            .account
            .as_ref()
            .and_then(|a| a.website_session())
            .ok_or_else(denied)?;
        if prompt.intern_id != intern.id {
            return Err(denied());
        }
        let url = Site::parse_url(&prompt.url).ok_or_else(denied)?;
        let operation = turn.child_token();
        let site = std::sync::Arc::new(Site {
            store: store.clone(),
            cancel: operation.clone(),
            profile: self.engine_info.profile_id.clone().ok_or_else(denied)?,
            device: self.engine_info.device_id.clone(),
            requested: prompt.fields,
            owner,
            intern_id: prompt.intern_id,
            name: intern.config.name.clone(),
            chat: chat.clone(),
            purpose: prompt.purpose,
            kind: prompt.kind,
            url,
        });
        let current = {
            let site = site.clone();
            let session = session.clone();
            let sessions = self.sessions.clone();
            move || {
                !turn.is_cancelled()
                    && !session.is_cancelled()
                    && sessions.turn_in_flight(&site.chat)
                    && site.store.get(&site.intern_id).is_ok_and(|z| {
                        z.status == InternStatus::Active
                            && z.coordinator_chat_id == site.chat
                            && z.config.name == site.name
                            && z.config.home_device_id == site.device
                    })
            }
        };
        let mut changes = store.watch();
        let registration = {
            let _admission = site.admission(&current).ok_or_else(denied)?;
            site.register()
        };
        let Some(registration) = registration else {
            return RpcReply::value(&serde_json::json!({"outcome": "busy"}));
        };
        let _cancel = operation.drop_guard_ref();
        let request = async {
            let client = tokio::select! {
                biased;
                _ = operation.cancelled() => return Ok("cancelled"),
                client = self.website_connector.connect(&site.url) => client.ok_or_else(denied)?,
            };
            Ok::<_, RpcError>(site.request(client, current.clone(), registration).await)
        };
        tokio::pin!(request);
        let outcome = loop {
            tokio::select! {
                biased;
                _ = session.cancelled() => {
                    operation.cancel();
                    break request.await;
                }
                changed = changes.changed() => {
                    if changed.is_err() || !current() {
                        operation.cancel();
                        break request.await;
                    }
                }
                result = &mut request => break result,
            }
        };
        RpcReply::value(&serde_json::json!({"outcome": outcome?}))
    }

    pub(super) async fn intern_command(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let rpc = self.clone();
        let (result, introduction) =
            super::blocking_interns(move || rpc.intern_command_blocking(params)).await?;
        self.admit_introduction(introduction).await?;
        RpcReply::value(&result)
    }

    /// The command itself. It takes the Interns locks and may wait on the
    /// Drive, so it never runs on a runtime worker.
    fn intern_command_blocking(
        &self,
        mut params: serde_json::Value,
    ) -> Result<(serde_json::Value, Option<Introduction>), RpcError> {
        let initialize = params["cloudInitialize"] == true;
        if let Some(object) = params.as_object_mut() {
            object.remove("cloudInitialize");
        }
        let actor = params["_internActor"].as_str().map(str::to_owned);
        let worker = params["_internWorkerChatId"].as_str().map(str::to_owned);
        let introduce = actor.is_none() && worker.is_none() && params["introduce"] == true;
        let mut command =
            zuse_protocol::interns::parse_command(params).map_err(RpcError::BadParams)?;
        // The lead always opens its own chat; the repair below runs once, for
        // the command that made it.
        let introduce = (introduce && matches!(command.action, InternAction::Create { .. }))
            || (actor.is_none() && worker.is_none() && sets_lead_mode(&command.action));
        let interns = self
            .interns
            .as_ref()
            .ok_or_else(|| RpcError::Capability("interns.v1".into()))?;
        let failed = |e: anyhow::Error| RpcError::Failed(e.to_string());
        let from_coordinator = actor.is_some() && worker.is_none();
        if let Some(worker) = worker {
            let issue_id = match &command.action {
                InternAction::CommentIssue { issue_id, .. }
                | InternAction::LinkIssuePullRequest { issue_id, .. } => issue_id,
                _ => return Err(RpcError::Capability("worker.issue_scope".into())),
            };
            let intern = interns.get(&command.intern_id).map_err(failed)?;
            if !intern.workers.iter().any(|w| w.chat_id == worker)
                || !intern
                    .issues
                    .iter()
                    .any(|i| i.id == *issue_id && i.threads.contains(&worker))
            {
                return Err(RpcError::Capability("worker.issue_scope".into()));
            }
        }

        if let Some(result) = interns.receipt(&command).map_err(failed)? {
            let introduction = self.repair_intern_conversation(&command.command_id, introduce)?;
            let result = serde_json::to_value(&result).map_err(|e| failed(e.into()))?;
            return Ok((result, introduction));
        }
        let input = serde_json::to_string(&command).map_err(|e| failed(e.into()))?;
        if let InternAction::Create { config } = &mut command.action {
            if initialize {
                if self.doc_host.native_provider_import_allowed() || actor.is_some() {
                    return Err(RpcError::BadParams(
                        "Cloud initialization requires a cloud computer".into(),
                    ));
                }
                config.home_device_id = self.doc_host.device_id().to_owned();
                config.worker_device_id = config.home_device_id.clone();
                config.repositories = self.computer_repositories()?;
            }
            claude_model(&mut config.coordinator_model, None)?;
        }
        match &mut command.action {
            InternAction::Create { config } | InternAction::Configure { config } => {
                // A cloud Intern works in its computer's checkout. The app
                // names it by cloud project, not by this computer's spaces,
                // so it sends none; the computer fills them in.
                if config.repositories.is_empty() && self.on_cloud_computer(interns) {
                    config.repositories = self.computer_repositories()?;
                }
                for repository in &mut config.repositories {
                    if repository.device_id.is_empty() {
                        repository.device_id = self.doc_host.device_id().to_owned();
                    }
                }
            }
            InternAction::Delegate {
                worker,
                model,
                reasoning,
                ..
            } => self.choose_thread_model(interns, &command.intern_id, worker, model, reasoning)?,
            InternAction::Lead {
                lead: LeadCommand::SetMode { model, .. },
            } if interns.get(&command.intern_id).is_err() => {
                if model.is_none() {
                    *model = Some(self.lead_model()?);
                }
                if let Some(model) = model {
                    claude_model(model, None)?;
                }
            }
            _ => {}
        }
        if let InternAction::Create { config } | InternAction::Configure { config } =
            &command.action
        {
            let _: HarnessId =
                serde_json::from_value(serde_json::json!(config.coordinator_model.harness))
                    .map_err(|e| RpcError::BadParams(e.to_string()))?;
            for repository in &config.repositories {
                let space = self
                    .workspace
                    .space(&repository.space_id)
                    .map_err(|e| RpcError::Failed(e.to_string()))?
                    .ok_or_else(|| RpcError::BadParams("repository is not registered".into()))?;
                if space.device_id != repository.device_id {
                    return Err(RpcError::BadParams("repository device mismatch".into()));
                }
            }
        }
        if let InternAction::AdoptWorker { worker } = &command.action {
            let chat = self
                .workspace
                .chat(&worker.chat_id)
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .ok_or_else(|| RpcError::BadParams("worker conversation does not exist".into()))?;
            if chat.device_id != worker.device_id
                || chat.space_id.as_deref() != Some(&worker.space_id)
                || chat.parent_chat_id.is_some()
                || interns.coordinator(&chat.id).map_err(failed)?.is_some()
            {
                return Err(RpcError::BadParams(
                    "worker must be an ordinary conversation in the selected repository".into(),
                ));
            }
        }
        if let InternAction::Delegate {
            worker,
            model,
            base,
            ..
        } = &command.action
        {
            if self
                .workspace
                .chat(&worker.chat_id)
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .is_some()
            {
                return Err(RpcError::BadParams(
                    "delegation requires a new conversation identity".into(),
                ));
            }
            if !zuse_protocol::interns::worker_chat_id_for(&worker.chat_id, &command.command_id)
                || base.trim().is_empty()
            {
                return Err(RpcError::BadParams(
                    "delegate chatId must be zapper-worker-<commandId>, with an explicit base ref"
                        .into(),
                ));
            }
            let _: HarnessId = serde_json::from_value(serde_json::json!(model.harness))
                .map_err(|e| RpcError::BadParams(e.to_string()))?;
        }
        let old = interns.get(&command.intern_id).ok();
        if matches!(
            command.action,
            InternAction::FreshConversation | InternAction::Delete
        ) && old
            .as_ref()
            .is_some_and(|z| self.sessions.turn_in_flight(&z.coordinator_chat_id))
        {
            return Err(RpcError::Failed(
                "stop the active coordinator turn first".into(),
            ));
        }
        if let (InternAction::MessageWorker { chat_id, .. }, Some(intern), true) =
            (&command.action, &old, from_coordinator)
            && let Err(error) =
                interns.read_person(&self.doc_host, &self.workspace, intern, chat_id)
        {
            // Looked at again before the message leaves.
            tracing::warn!(chat = %chat_id, %error, "thread's Stops not read yet");
        }
        // Whether the owner answered the lead's card is read from its chat.
        if let (InternAction::Lead { .. }, Some(intern), true) =
            (&command.action, &old, from_coordinator)
        {
            interns
                .read_person(
                    &self.doc_host,
                    &self.workspace,
                    intern,
                    &intern.coordinator_chat_id,
                )
                .map_err(failed)?;
        }
        let result = interns
            .command_received(
                &input,
                command.clone(),
                actor.as_deref(),
                from_coordinator,
                |intern, model| {
                    let chat = self.workspace.chat(&intern.coordinator_chat_id)?;
                    anyhow::ensure!(
                        chat.as_ref()
                            .is_none_or(|chat| chat.device_id == intern.config.home_device_id),
                        "Move the coordinator chat back to its Intern home before configuring it"
                    );
                    let baseline = chat.and_then(|chat| chat.config);
                    claude_model(model, baseline.as_ref())?;
                    Ok(baseline)
                },
            )
            .map_err(failed)?;
        match (&command.action, &old) {
            // A deleted captain leaves no stored attention behind.
            (InternAction::Delete, Some(old)) => {
                self.workspace
                    .delete_attention(&zuse_protocol::AttentionTarget::intern(old));
            }
            // The owner writing to a thread directly is a human message.
            (
                InternAction::MessageWorker {
                    chat_id,
                    automatic: false,
                    ..
                },
                _,
            ) if actor.is_none() => {
                self.reopen_for_human_message(chat_id);
            }
            _ => {}
        }
        let introduction = self.repair_intern_conversation(&command.command_id, introduce)?;
        let result = serde_json::to_value(&result).map_err(|e| failed(e.into()))?;
        Ok((result, introduction))
    }
    fn repair_intern_conversation(
        &self,
        id: &str,
        introduce: bool,
    ) -> Result<Option<Introduction>, RpcError> {
        let interns = self
            .interns
            .as_ref()
            .ok_or_else(|| RpcError::Capability("interns.v1".into()))?;
        let mut introduction = None;
        interns
            .repair_receipt(id, |intern, apply_model, expected| {
                let chat = &intern.coordinator_chat_id;
                let device = &intern.config.home_device_id;
                let initial = crate::interns::Interns::coordinator_config(intern, &self.workspace)?;
                self.workspace.create_chat_with_parent(
                    chat,
                    None,
                    Some(device),
                    Some(initial.clone()),
                    Some(
                        interns
                            .coordinator_workdir(intern)?
                            .to_string_lossy()
                            .into_owned(),
                    ),
                    None,
                )?;
                self.workspace.rename_chat(chat, &intern.config.name)?;
                let current = self.workspace.chat(chat)?.and_then(|chat| chat.config);
                let mut config = current.clone().unwrap_or(initial);
                if apply_model
                    && expected.is_none_or(|previous| {
                        previous.harness == config.harness
                            && previous.model == config.model
                            && previous.model_options == config.model_options
                    })
                {
                    let model = &intern.config.coordinator_model;
                    config.harness = serde_json::from_value(serde_json::json!(model.harness))?;
                    config.model = model.model.clone();
                    config.model_options = model.model_options.clone().unwrap_or_default();
                }
                crate::interns::Interns::set_access(&mut config);
                if current.as_ref() != Some(&config) {
                    anyhow::ensure!(
                        self.workspace
                            .compare_set_chat_config(chat, device, &current, &config)?,
                        "Coordinator chat configuration changed; retry the command"
                    );
                }
                if introduce && intern.previous_coordinator_chats.is_empty() {
                    introduction = self.introduce_intern(interns, intern)?;
                }
                Ok(())
            })
            .map_err(|error| RpcError::Failed(error.to_string()))?;
        Ok(introduction)
    }

    /// A cloud computer starts the introduction itself, through the same
    /// durable admission as its mailbox, once the Intern is stored.
    async fn admit_introduction(&self, introduction: Option<Introduction>) -> Result<(), RpcError> {
        if let Some((chat, entry)) = introduction {
            self.doc_host
                .admit_computer_command(&chat, entry)
                .await
                .map_err(|error| RpcError::Failed(error.to_string()))?;
        }
        Ok(())
    }

    /// What a new lead runs on, on its own default model: the agent the owner
    /// used last, a signed in one before one that isn't known to be. One they
    /// never used comes after all of those.
    fn lead_model(&self) -> Result<zuse_protocol::interns::InternModel, RpcError> {
        let agents = tokio::runtime::Handle::current().block_on(self.descriptors_with_logins());
        let signed_in = |harness: HarnessId| {
            agents
                .iter()
                .find(|agent| {
                    agent.id == harness
                        && harness != HarnessId::Mock
                        && agent.installed
                        && agent.enabled != Some(false)
                })
                .map(|agent| agent.signed_in)
        };
        let mut chats = self
            .workspace
            .read_chats()
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        chats.sort_by_key(|chat| std::cmp::Reverse(chat.last_message_at));
        let used: Vec<HarnessId> = chats
            .iter()
            .filter(|chat| chat.is_top_level())
            .filter_map(|chat| chat.config.as_ref())
            .map(|config| config.harness)
            .collect();
        let harness =
            used.iter()
                .copied()
                .find(|harness| signed_in(*harness) == Some(Some(true)))
                .or_else(|| {
                    used.into_iter()
                        .find(|harness| signed_in(*harness).is_some())
                })
                .or_else(|| {
                    agents.iter().map(|agent| agent.id).find(|harness| {
                        signed_in(*harness).is_some_and(|known| known != Some(false))
                    })
                })
                .ok_or_else(|| RpcError::Failed("Sign in to an agent first".into()))?;
        Ok(zuse_protocol::interns::InternModel {
            harness: zuse_protocol::thread_launch::harness_id(harness),
            model: None,
            model_options: None,
        })
    }

    /// Decide what a delegated thread runs on before anything is stored: the
    /// Intern's choice, with its own chat's values for what it left out, or a
    /// refusal it can act on. A thread on its own cloud computer is checked
    /// against what the server says runs there; the server decides again when
    /// it creates the computer, also when it could not be asked here.
    fn choose_thread_model(
        &self,
        interns: &crate::interns::Interns,
        intern: &str,
        worker: &zuse_protocol::interns::InternWorker,
        model: &mut zuse_protocol::interns::InternModel,
        reasoning: &mut Option<zuse_protocol::ReasoningLevel>,
    ) -> Result<(), RpcError> {
        use zuse_protocol::thread_launch;
        let failed = |e: anyhow::Error| RpcError::Failed(e.to_string());
        let harness = thread_launch::harness(model)
            .ok_or_else(|| RpcError::BadParams(format!("unknown harness {:?}", model.harness)))?;
        let intern = interns.get(intern).map_err(failed)?;
        let own = match self.workspace.chat_config(&intern.coordinator_chat_id) {
            Some(own) => own,
            None => crate::interns::Interns::coordinator_config(&intern, &self.workspace)
                .map_err(failed)?,
        };
        let remote = interns.remote_threads();
        let usable = match remote {
            Some(remote) => remote
                .usable_models(&intern.coordinator_chat_id)
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, "Thread models unavailable; the server decides");
                    None
                }),
            // Another computer's agents are its own to answer for.
            None if worker.device_id != self.doc_host.device_id() => None,
            None => tokio::runtime::Handle::current()
                .block_on(self.local_thread_models(harness, model, &own))
                .map(Into::into),
        };
        // A chat that runs on its agent's default passes that on.
        let named = model.model.is_some() || own.model.is_some() || own.harness != harness;
        let chosen = match usable.filter(|_| named) {
            Some(usable) => match thread_launch::choose(Some(model), *reasoning, &own, &usable) {
                Ok(thread) => Some(thread),
                // The server decides when the thread starts, once it can read
                // the list.
                Err(thread_launch::Undecided::Unread) => None,
                Err(thread_launch::Undecided::Refused(refusal)) => {
                    return Err(RpcError::BadParams(thread_launch::explain(
                        &refusal,
                        model,
                        *reasoning,
                        &usable.catalog,
                    )));
                }
            },
            None => None,
        };
        if let Some(thread) = chosen {
            let sign_in = model
                .model_options
                .as_ref()
                .map(zuse_protocol::claude_connection_options)
                .unwrap_or_default();
            model.harness = thread_launch::harness_id(thread.harness);
            model.model = thread.model;
            model.model_options = Some(thread.model_options);
            *reasoning = thread.reasoning;
            if remote.is_none() {
                model.model_options.get_or_insert_default().extend(sign_in);
            }
        }
        if remote.is_some() {
            return Ok(());
        }
        // The Claude sign-in the Intern's own turns use on this device.
        claude_model(model, Some(&own))
    }

    /// What this device runs for `harness`, or `None` when it can't say (a
    /// list that didn't load). Agents a thread could use instead are named
    /// without their models.
    async fn local_thread_models(
        &self,
        harness: HarnessId,
        model: &zuse_protocol::interns::InternModel,
        own: &zuse_protocol::ChatConfig,
    ) -> Option<zuse_protocol::cloud_catalog::CloudAgentCatalog> {
        use zuse_protocol::cloud_catalog::{CloudAgentCatalog, CloudAgentModels};
        let agents = self.descriptors_with_logins().await;
        let usable = |agent: &crate::registry::HarnessDescriptor| {
            agent.installed && agent.signed_in != Some(false)
        };
        let runs = usable(agents.iter().find(|agent| agent.id == harness)?);
        // Claude chats on this device's proxy run the proxy's models.
        let mut on = harness;
        let mut options = model.model_options.clone().unwrap_or_default();
        crate::agent_accounts::claude_chat_config(&mut on, &mut options, Some(own), None);
        let proxied = options
            .get(zuse_protocol::CLAUDE_CONNECTION_OPTION)
            .and_then(|connection| connection.as_str())
            .is_some_and(|connection| connection.starts_with("proxy"));
        let models = if !runs {
            vec![]
        } else if proxied {
            self.agent_accounts.claude_proxy_models().await.ok()?
        } else {
            let lease = std::sync::Arc::new(self.registry.execution_lease(harness).await);
            let models = crate::model_catalogs::list_with_lease(
                self.repos.data_dir(),
                self.registry.resolve(harness).ok()?,
                false,
                Some(lease),
                self.registry.pinned_models(harness),
            )
            .await
            .ok()
            .filter(|models| !models.is_empty())?;
            // Hidden in the pickers is still the Intern's to name.
            let (mut shown, hidden) = self.registry.split_model_prefs(harness, models);
            shown.extend(hidden);
            shown
        };
        let row = |agent: &crate::registry::HarnessDescriptor, models| CloudAgentModels {
            id: agent.id,
            name: agent.name.clone(),
            default_model: String::new(),
            models,
        };
        Some(CloudAgentCatalog {
            providers: agents
                .iter()
                .filter(|agent| usable(agent))
                .map(|agent| {
                    let models = if agent.id == harness {
                        models.clone()
                    } else {
                        vec![]
                    };
                    row(agent, models)
                })
                .collect(),
        })
    }

    /// A cloud computer: it hosts its thread's chats and imports nothing
    /// from a person's own agents.
    fn on_cloud_computer(&self, interns: &crate::interns::Interns) -> bool {
        !self.doc_host.native_provider_import_allowed() && interns.hosted_thread().is_some()
    }

    /// The projects on this computer. On a cloud computer that is its
    /// checkout (`cloud-project:<workspace>`).
    /// Read from the registry itself: the spaces watch is published after
    /// the write, so a space registered a moment ago may not be in it yet.
    fn computer_repositories(
        &self,
    ) -> Result<Vec<zuse_protocol::interns::InternRepository>, RpcError> {
        let device = self.doc_host.device_id();
        Ok(self
            .workspace
            .read_spaces()
            .map_err(|e| RpcError::Failed(e.to_string()))?
            .into_iter()
            .filter(|space| space.device_id == device)
            .map(|space| zuse_protocol::interns::InternRepository {
                device_id: space.device_id,
                space_id: space.id,
            })
            .collect())
    }
}

impl EngineRpc {
    /// Queue the new Intern's own first turn. Creation may retry: the saved
    /// text and the command id keep it one message, and an owner who already
    /// wrote keeps the floor. A cloud computer runs only admitted commands:
    /// there this returns the turn for [`DocHost::admit_computer_command`].
    ///
    /// [`DocHost::admit_computer_command`]: crate::doc_host::DocHost::admit_computer_command
    fn introduce_intern(
        &self,
        interns: &crate::interns::Interns,
        intern: &zuse_protocol::interns::Intern,
    ) -> anyhow::Result<Option<(String, zuse_doc::SessionCommandEntry)>> {
        let chat = &intern.coordinator_chat_id;
        if !self.doc_host.open(chat)?.doc().read_entries()?.is_empty() {
            return Ok(None);
        }
        let owner = self
            .account
            .as_ref()
            .and_then(|account| account.status().user)
            .and_then(|user| user.name);
        let projects: Vec<String> = intern
            .config
            .repositories
            .iter()
            .filter_map(|r| self.workspace.space(&r.space_id).ok().flatten())
            .filter_map(|space| {
                space.name.clone().or_else(|| {
                    std::path::Path::new(&space.path)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
            })
            .collect();
        let replies = intern
            .lead
            .is_some()
            .then(|| interns.owner_replies(&self.doc_host, &self.workspace))
            .transpose()?;
        let text = interns.introduction(intern, owner.as_deref(), &projects, replies)?;
        let id = zuse_protocol::presentation::intern_message::introduction_id(chat);
        interns.record_turn_summary(&id, "Introduction")?;
        let notice = zuse_protocol::presentation::intern_message::activity(intern, &text);
        let mut request = self
            .doc_host
            .request_from_chat_row(chat, &notice)
            .ok_or_else(|| anyhow::anyhow!("The new conversation can't start yet"))?;
        request.plan = false;
        let payload = zuse_doc::SessionCommandPayload::Run {
            request,
            message_id: id.clone(),
        };
        if self.doc_host.canonical_cloud_commands() {
            return Ok(Some((
                chat.clone(),
                crate::doc_host::computer_turn(
                    id,
                    payload,
                    crate::interns::turn_issuer(&intern.id),
                ),
            )));
        }
        self.doc_host
            .queue_identified_command(chat, payload, vec![], id)?;
        Ok(None)
    }
}

/// The Intern computer's launch, carrying the Intern itself: the server
/// seals the command and the computer creates the Intern when it starts.
/// `command` becomes that sealed command.
fn cloud_create_request(
    command: &mut serde_json::Value,
    mut create: serde_json::Value,
) -> Result<serde_json::Value, RpcError> {
    let mut sealed =
        zuse_protocol::interns::parse_command(command.clone()).map_err(RpcError::Failed)?;
    if sealed.intern_id.is_empty()
        || !matches!(sealed.action, InternAction::Create { .. })
        || !create.is_object()
    {
        return Err(RpcError::Failed(
            "A cloud computer is only created for a new Intern.".into(),
        ));
    }
    let agent = match create["agent"].as_str() {
        Some("claude") => HarnessId::ClaudeCode,
        _ => serde_json::from_value(create["agent"].clone())
            .map_err(|_| RpcError::Failed("Choose an agent for this Intern".into()))?,
    };
    let model = create["model"]
        .as_str()
        .filter(|model| !model.is_empty())
        .ok_or_else(|| RpcError::Failed("Choose a model for this Intern".into()))?
        .to_owned();
    let options = create["modelOptions"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    if let InternAction::Create { config } = &mut sealed.action {
        config.coordinator_model =
            zuse_protocol::interns::InternModel::for_launch(agent, &model, &options);
    }
    // One computer per Intern, created once: retries carry the same command.
    // The pre-rename prefix: a desktop from before Zappers were renamed
    // Interns retries this same launch under it.
    sealed.command_id = format!("zapper-launch-{}", sealed.intern_id);
    sealed.expected_revision = None;
    let sealed = serde_json::to_value(&sealed).map_err(|e| RpcError::Failed(e.to_string()))?;
    if let (Some(target), Some(fields)) = (command.as_object_mut(), sealed.as_object()) {
        for (key, value) in fields {
            target.insert(key.clone(), value.clone());
        }
        target.remove("expectedRevision");
    }
    let key = zuse_protocol::interns::computer_key(&sealed_id(&sealed));
    // Pre-rename purpose, field and command fields (`zapperId`): a server or
    // computer from before Zappers were renamed Interns only reads those;
    // newer ones read both.
    use zuse_protocol::interns::legacy;
    create["purpose"] = serde_json::json!(legacy::COMPUTER_PURPOSE);
    create[legacy::LAUNCH_FIELD] = legacy::to_legacy_params(sealed);
    create["firstMessage"] = serde_json::Value::Null;
    create["sizeId"] = serde_json::Value::Null;
    create["forkSource"] = serde_json::Value::Null;
    create["attachments"] = serde_json::json!([]);
    create["pendingAttachments"] = serde_json::json!([]);
    create["idempotencyKey"] = serde_json::json!(key);
    Ok(create)
}

/// The answer for a new Intern the server accepted: the Intern `command` (the
/// sealed one) makes, and the computer it makes it on.
fn accepted_intern(
    command: &serde_json::Value,
    reply: &serde_json::Value,
) -> Result<serde_json::Value, RpcError> {
    let failed =
        || RpcError::Failed("The cloud computer for this Intern didn't start. Try again.".into());
    let row = zuse_protocol::interns::created_computer(reply).ok_or_else(failed)?;
    let intern = zuse_protocol::interns::launch_placeholder(command).ok_or_else(failed)?;
    let mut value = serde_json::to_value(intern).map_err(|e| RpcError::Failed(e.to_string()))?;
    value["cloudWorkspaceId"] = row["workspaceId"].clone();
    Ok(value)
}

fn sealed_id(sealed: &serde_json::Value) -> String {
    sealed["internId"].as_str().unwrap_or_default().to_owned()
}

fn sets_lead_mode(action: &InternAction) -> bool {
    matches!(
        action,
        InternAction::Lead {
            lead: LeadCommand::SetMode { .. }
        }
    )
}

fn claude_model(
    model: &mut zuse_protocol::interns::InternModel,
    chat: Option<&zuse_protocol::ChatConfig>,
) -> Result<(), RpcError> {
    let bad = |e: serde_json::Error| RpcError::BadParams(e.to_string());
    let mut harness: HarnessId =
        serde_json::from_value(serde_json::json!(model.harness)).map_err(bad)?;
    let options = model.model_options.get_or_insert_with(|| {
        chat.filter(|c| {
            c.harness == harness
                || (harness == HarnessId::ClaudeProxy && c.harness == HarnessId::ClaudeCode)
        })
        .map(|c| c.model_options.clone())
        .unwrap_or_default()
    });
    crate::agent_accounts::claude_chat_config(&mut harness, options, chat, None);
    model.harness = serde_json::to_value(harness)
        .map_err(bad)?
        .as_str()
        .unwrap_or_default()
        .to_owned();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EngineCore, EngineProfile};
    use zuse_protocol::interns::*;

    #[test]
    fn cloud_creation_has_one_computer_and_no_chat_turn_or_size_override() {
        let command = serde_json::to_value(crate::interns::tests::command(
            "captain",
            "attempt-one",
            InternAction::Create {
                config: crate::interns::tests::config(),
            },
        ))
        .unwrap();
        let launch = serde_json::json!({"projectId":"repo", "agent":"codex", "model":"chatgpt/gpt-6.1-sol", "sizeId":"large", "firstMessage":"run", "forkSource":{}, "attachments":[{}]});
        let mut sent = command.clone();
        let first = cloud_create_request(&mut sent, launch.clone()).unwrap();
        let mut retry = command.clone();
        retry["commandId"] = serde_json::json!("attempt-two");
        let second = cloud_create_request(&mut retry, launch.clone()).unwrap();
        assert_eq!(first, second);
        // Pre-rename names, which servers and computers of every version read.
        assert_eq!(first["purpose"], "zapper");
        assert_eq!(first["idempotencyKey"], "zapper:captain");
        assert!(first.get(LAUNCH_FIELD).is_none());
        assert!(first["firstMessage"].is_null());
        assert!(first["sizeId"].is_null());
        assert!(first["forkSource"].is_null());
        assert_eq!(first["attachments"], serde_json::json!([]));
        // The launch carries the Intern, coordinated on the launch's model
        // (a native GPT model runs on Zuse's own harness, paid by Codex).
        let sealed = &first[legacy::LAUNCH_FIELD];
        assert_eq!(sealed["commandId"], "zapper-launch-captain");
        assert_eq!(sealed["zapperId"], "captain");
        assert!(sealed.get("internId").is_none());
        assert_eq!(
            sealed["action"]["config"]["coordinatorModel"],
            serde_json::json!({"harness":"zuse","model":"chatgpt/gpt-6.1-sol"})
        );
        // What the app sends the computer afterwards is that same command.
        assert_eq!(
            parse_command(sent.clone()).unwrap().command_id,
            "zapper-launch-captain"
        );
        assert_eq!(sent["action"], sealed["action"]);
        let mut delete = command.clone();
        delete["action"] = serde_json::json!({"type":"delete"});
        assert!(cloud_create_request(&mut delete, launch).is_err());
    }

    /// Create answers once the server has accepted the Intern, with the
    /// Intern its computer will make, and never waits for that computer: one
    /// that can't start held New Intern on "Creating…" for three minutes.
    /// The same draft sent again asks for the same computer.
    #[tokio::test]
    async fn a_new_cloud_intern_is_answered_before_its_computer_starts() {
        use axum::{Json, Router, routing::post};
        type Seen = std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>;
        let creates = Seen::default();
        let seen = creates.clone();
        // The computer never answers a call: only the create is served.
        let app = Router::new().route(
            "/v1/cloud/workspaces",
            post(move |Json(body): Json<serde_json::Value>| {
                seen.lock().unwrap().push(body);
                async {
                    Json(
                        serde_json::json!({"workspace": {"workspaceId": "computer-1",
                        "state": "provisioning", "desiredState": "ready"}}),
                    )
                }
            }),
        );
        let app = app.fallback(|| std::future::pending::<()>());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        // SAFETY: each test runs in its own process, and nothing reads the
        // environment at the same time.
        unsafe {
            std::env::set_var("ZUSE_CLOUD_API_URL", &origin);
            std::env::set_var("ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP", "1");
        }
        let dir = tempfile::tempdir().unwrap();
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let account = crate::account::Account::ephemeral_fixture(
            "https://a.test",
            "https://a.test",
            "public",
        )
        .unwrap();
        account.fixture_install("owner");
        let mut rpc = (*core.rpc_service()).clone();
        rpc.auth = Some(crate::auth::Auth::new(crate::auth::AuthConfig::new(
            origin.as_str(),
            dir.path(),
        )));
        rpc.account = Some(account);
        let command = crate::interns::tests::command(
            "captain",
            "attempt",
            InternAction::Create {
                config: crate::interns::tests::config(),
            },
        );
        let target = CloudInternTarget::create(serde_json::json!({"projectId": "repo",
            "providerId": "boxd", "baseRef": "main", "agent": "codex", "model": "gpt-6.1-sol",
            "idempotencyKey": "draft", "expectedAccountId": "owner",
            "expectedOrganizationId": null}))
        .unwrap();
        for attempt in ["attempt-one", "attempt-two"] {
            let mut params = serde_json::to_value(&command).unwrap();
            params["commandId"] = attempt.into();
            params["introduce"] = true.into();
            target.clone().attach(&mut params, Some("owner"), None);
            let reply = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                rpc.cloud_intern(zuse_protocol::control::INTERN_COMMAND, params),
            )
            .await
            .expect("Create waits for the computer")
            .unwrap();
            let RpcReply::Value(value) = reply else {
                panic!("expected the Intern")
            };
            assert_eq!(value["cloudWorkspaceId"], "computer-1");
            let intern: Intern = serde_json::from_value(value).unwrap();
            assert_eq!(intern.id, "captain");
            assert_eq!(
                intern.coordinator_chat_id,
                first_coordinator_chat("captain")
            );
        }
        let creates = creates.lock().unwrap();
        assert_eq!(creates.len(), 2);
        assert_eq!(creates[0], creates[1], "one computer, however often sent");
    }

    #[tokio::test]
    async fn cloud_initialization_uses_the_guest_authority_and_retries_once() {
        let dir = tempfile::tempdir().unwrap();
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let service = core.rpc_service();
        let command = crate::interns::tests::command(
            "cloud",
            "create-cloud",
            InternAction::Create {
                config: crate::interns::tests::config(),
            },
        );
        let mut params = serde_json::to_value(command).unwrap();
        params["cloudInitialize"] = true.into();
        // A local engine cannot accept the guest-only initialization marker.
        assert!(
            service
                .handle(zuse_protocol::control::INTERN_COMMAND, params.clone())
                .await
                .is_err()
        );
        core.doc_host.disable_native_provider_import();
        core.set_hosted_thread("coordinator-computer");
        for _ in 0..2 {
            service
                .handle(zuse_protocol::control::INTERN_COMMAND, params.clone())
                .await
                .unwrap();
        }
        let intern = core.interns.get("cloud").unwrap();
        assert_eq!(intern.config.home_device_id, core.device_id);
        assert_eq!(intern.config.worker_device_id, core.device_id);
        assert!(
            intern
                .config
                .repositories
                .iter()
                .all(|r| r.device_id == core.device_id)
        );
        assert_eq!(core.interns.list().unwrap().len(), 1);
    }

    /// A cloud Intern works in its computer's checkout: created, launched or
    /// configured with no repositories, it names the computer's project.
    #[tokio::test]
    async fn a_cloud_intern_works_in_its_computers_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        core.doc_host.disable_native_provider_import();
        core.set_hosted_thread("coordinator-computer");
        // Registered just before: read from the registry, not its watch.
        core.workspace
            .create_space(
                "cloud-project:computer",
                &core.device_id,
                dir.path().to_str().unwrap(),
                Some("Cloud project".into()),
                true,
            )
            .unwrap();
        let checkout = vec![zuse_protocol::interns::InternRepository {
            device_id: core.device_id.clone(),
            space_id: "cloud-project:computer".into(),
        }];
        let service = core.rpc_service();
        let mut config = crate::interns::tests::config();
        config.home_device_id = core.device_id.clone();
        config.worker_device_id = core.device_id.clone();
        config.repositories.clear();
        let create = crate::interns::tests::command(
            "seo",
            "create-seo",
            InternAction::Create {
                config: config.clone(),
            },
        );
        service
            .handle(
                zuse_protocol::control::INTERN_COMMAND,
                serde_json::to_value(create).unwrap(),
            )
            .await
            .unwrap();
        let intern = core.interns.get("seo").unwrap();
        assert_eq!(intern.config.repositories, checkout);
        let mut configure = crate::interns::tests::command(
            "seo",
            "configure-seo",
            InternAction::Configure { config },
        );
        configure.expected_revision = Some(intern.revision);
        service
            .handle(
                zuse_protocol::control::INTERN_COMMAND,
                serde_json::to_value(configure).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            core.interns.get("seo").unwrap().config.repositories,
            checkout
        );
    }

    /// An engine with Intern `captain` in a repository of this device, its
    /// chat on `mock-fable-5` at high reasoning.
    async fn captain(
        dir: &std::path::Path,
        remote: Option<std::sync::Arc<dyn crate::interns::RemoteThreads>>,
    ) -> EngineCore {
        let registry = HarnessRegistry::new();
        registry.register(std::sync::Arc::new(zuse_providers::mock::MockHarness {
            script: vec![],
        }));
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir).unwrap(),
            std::sync::Arc::new(registry),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        core.workspace
            .create_space("repo", &core.device_id, dir.to_str().unwrap(), None, true)
            .unwrap();
        if let Some(remote) = remote {
            core.interns.set_remote_threads(remote);
        }
        let mut config = crate::interns::tests::config();
        config.home_device_id = core.device_id.clone();
        config.worker_device_id = core.device_id.clone();
        config.repositories[0].device_id = core.device_id.clone();
        config.coordinator_model.model = Some("mock-fable-5".into());
        let create = crate::interns::tests::command(
            "captain",
            "create-captain",
            InternAction::Create { config },
        );
        core.rpc_service()
            .handle(
                zuse_protocol::control::INTERN_COMMAND,
                serde_json::to_value(create).unwrap(),
            )
            .await
            .unwrap();
        let chat = core.interns.get("captain").unwrap().coordinator_chat_id;
        let mut own = core.workspace.chat_config(&chat).unwrap();
        own.reasoning = Some(zuse_protocol::ReasoningLevel::High);
        core.workspace.set_chat_config(&chat, &own).unwrap();
        core
    }
    async fn delegate(
        core: &EngineCore,
        id: &str,
        model: serde_json::Value,
        reasoning: Option<&str>,
    ) -> Result<(), String> {
        let mut action = serde_json::json!({
            "type": "delegate", "base": "main", "model": model,
            "worker": {"chatId": format!("zapper-worker-{id}"), "deviceId": core.device_id,
                       "spaceId": "repo", "objective": "Fix it", "followups": 0},
        });
        if let Some(level) = reasoning {
            action["reasoning"] = level.into();
        }
        core.rpc_service()
            .handle(
                zuse_protocol::control::INTERN_COMMAND,
                serde_json::json!({"commandId": id, "internId": "captain", "action": action}),
            )
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    /// What the Intern's threads were stored to run on, in order.
    fn threads(core: &EngineCore) -> Vec<(String, String, Option<&'static str>)> {
        core.interns
            .delegations()
            .into_iter()
            .map(|(_, model, reasoning)| {
                let level = reasoning.map(|level| match level {
                    zuse_protocol::ReasoningLevel::Low => "low",
                    zuse_protocol::ReasoningLevel::High => "high",
                    _ => "other",
                });
                (model.harness, model.model.unwrap_or_default(), level)
            })
            .collect()
    }
    /// Wait for a background pass to make `done` true.
    async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..400 {
            if done() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("{what} never happened");
    }

    /// The same rule on this device as on cloud computers: the named model
    /// runs, what is left out follows the Intern's chat, and a model this
    /// device doesn't have is refused before a thread exists.
    #[tokio::test]
    async fn a_local_thread_runs_on_what_its_intern_named() {
        let dir = tempfile::tempdir().unwrap();
        let core = captain(dir.path(), None).await;
        let mock = |model: &str| serde_json::json!({"harness": "mock", "model": model});
        delegate(&core, "own-level", mock("mock-fable-5"), None)
            .await
            .unwrap();
        delegate(&core, "named-level", mock("mock-fable-5"), Some("low"))
            .await
            .unwrap();
        // `mock-1` has no high reasoning: the chat's level isn't carried over.
        delegate(&core, "other-model", mock("mock-1"), None)
            .await
            .unwrap();
        let error = delegate(&core, "gone", mock("mock-9"), None)
            .await
            .unwrap_err();
        assert!(
            error.contains("mock-9 on mock") && error.contains("mock: mock-1, mock-fable-5"),
            "{error}"
        );
        let error = delegate(&core, "level", mock("mock-1"), Some("high"))
            .await
            .unwrap_err();
        assert!(error.contains("it has medium"), "{error}");
        let row = |model: &str, level| ("mock".to_owned(), model.to_owned(), level);
        assert_eq!(
            threads(&core),
            [
                row("mock-fable-5", Some("high")),
                row("mock-fable-5", Some("low")),
                row("mock-1", None),
            ]
        );
        // The thread's own chat, which its picker reads, says the same.
        let thread = |id: &str| core.workspace.chat_config(&format!("zapper-worker-{id}"));
        until("the threads starting", || {
            thread("own-level").is_some()
                && thread("named-level").is_some()
                && thread("other-model").is_some()
        })
        .await;
        let named = thread("named-level").unwrap();
        assert_eq!(named.model.as_deref(), Some("mock-fable-5"));
        assert_eq!(named.reasoning, Some(zuse_protocol::ReasoningLevel::Low));
        let other = thread("other-model").unwrap();
        assert_eq!(other.model.as_deref(), Some("mock-1"));
        assert_eq!(other.reasoning, None);
        core.shutdown().await;
    }

    /// A server: what it lists for the account's sign-ins and credits, and
    /// what it answers a thread's creation until `.2` is set. `.3`: when it
    /// was asked for one.
    struct Server(
        Option<serde_json::Value>,
        &'static str,
        std::sync::atomic::AtomicBool,
        std::sync::Mutex<Vec<tokio::time::Instant>>,
    );
    impl crate::interns::RemoteThreads for Server {
        fn start(
            &self,
            _: &zuse_protocol::cloud_orchestration::InternThread,
            _: &str,
            _: &str,
            _: &InternModel,
            _: Option<zuse_protocol::ReasoningLevel>,
        ) -> anyhow::Result<crate::interns::RemoteThread> {
            self.3.lock().unwrap().push(tokio::time::Instant::now());
            anyhow::ensure!(self.2.load(std::sync::atomic::Ordering::SeqCst), self.1);
            Ok(crate::interns::RemoteThread {
                workspace: "computer".into(),
                session: "session".into(),
            })
        }
        fn usable_models(
            &self,
            _: &str,
        ) -> anyhow::Result<Option<zuse_protocol::thread_launch::ThreadModels>> {
            Ok(self.0.clone().map(serde_json::from_value).transpose()?)
        }
        fn message(&self, _: &crate::interns::CloudThread, _: &str, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn stop(&self, _: &crate::interns::CloudThread, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn archive(&self, _: &crate::interns::CloudThread, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn transcript(
            &self,
            _: &crate::interns::CloudThread,
        ) -> anyhow::Result<crate::interns::ThreadTranscript> {
            Ok(Default::default())
        }
    }

    /// `captain` sends one command, as its own conversation or (`by_person`)
    /// as its owner from the app.
    async fn act(
        core: &EngineCore,
        id: &str,
        by_person: bool,
        action: serde_json::Value,
    ) -> Result<(), String> {
        let mut params =
            serde_json::json!({"commandId": id, "internId": "captain", "action": action});
        if !by_person {
            let chat = core.interns.get("captain").unwrap().coordinator_chat_id;
            params["_internActor"] = chat.into();
        }
        core.rpc_service()
            .handle(zuse_protocol::control::INTERN_COMMAND, params)
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    fn to_thread(automatic: bool) -> serde_json::Value {
        serde_json::json!({"type": "messageWorker", "chatId": "thread", "text": "Go on", "automatic": automatic})
    }
    /// The owner's conversation `thread`, taken on by `captain`.
    async fn taken_on(core: &EngineCore) {
        core.workspace
            .create_chat_with_parent("thread", Some("repo"), None, None, None, None)
            .unwrap();
        act(core, "adopt", true, adopt(core)).await.unwrap();
    }
    fn adopt(core: &EngineCore) -> serde_json::Value {
        serde_json::json!({"type": "adoptWorker", "worker": {
            "chatId": "thread", "deviceId": core.device_id, "spaceId": "repo",
            "objective": "Fix it", "followups": 0}})
    }
    fn stop_at(core: &EngineCore, id: &str, at: i64) {
        let stop = zuse_doc::SessionCommandEntry {
            id: id.into(),
            payload: zuse_doc::SessionCommandPayload::Interrupt {},
            issued_by: "laptop".into(),
            issued_at: at,
            based_on: None,
            expires_at: None,
            status: zuse_doc::SessionCommandStatus::Pending,
            resolution: None,
        };
        let thread = core.doc_host.open("thread").unwrap();
        thread.doc().queue_command(&stop).unwrap();
    }
    fn wrote_at(core: &EngineCore, chat: &str, id: &str, text: &str, at: i64) {
        let chat = core.doc_host.open(chat).unwrap();
        chat.write_user_message(id, text, at).unwrap();
    }

    /// The server runs a message again whose computer was lost before its turn
    /// began, marked as cut off. The agent is told so; the conversation keeps
    /// the words that were sent, so an Intern's own message is still its own
    /// and doesn't end a person's Stop.
    #[tokio::test]
    async fn an_interns_message_that_runs_again_is_not_a_persons() {
        use zuse_protocol::{cloud_task_commands::mark_cut_off, presentation::intern_message};
        let dir = tempfile::tempdir().unwrap();
        let core = captain(dir.path(), None).await;
        taken_on(&core).await;
        let intern = core.interns.get("captain").unwrap();
        let sent = intern_message::envelope(&intern, "Go on");
        stop_at(&core, "their-stop", crate::now_ms() - 1_000);
        let mut again = crate::sessions::tests::request();
        again.prompt = mark_cut_off(&sent);
        again.model = None;
        again.cwd = dir.path().to_str().unwrap().into();
        core.sessions
            .dispatch("thread", HarnessId::Mock, again, Some("own".into()))
            .await
            .unwrap();
        let error = act(&core, "a1", false, to_thread(false)).await.unwrap_err();
        assert!(error.contains("a person stopped this thread"), "{error}");
        let thread = core.doc_host.open("thread").unwrap();
        let entries = thread.doc().read_entries().unwrap();
        let stored = entries.iter().find(|entry| entry.id == "own").unwrap();
        assert!(
            matches!(&stored.parts[0], zuse_model::MessagePart::Text { text, .. } if text.starts_with(&sent)),
            "{:?}",
            stored.parts
        );
        core.shutdown().await;
    }

    /// The owner's rule (2026-12-24): an Intern messages its own threads
    /// without asking, but never one a person stopped, until a person writes
    /// to that thread or to the Intern after that Stop.
    #[tokio::test]
    async fn a_persons_stop_holds_until_a_person_writes() {
        use zuse_protocol::presentation::intern_message;
        let dir = tempfile::tempdir().unwrap();
        let core = captain(dir.path(), None).await;
        taken_on(&core).await;
        let intern = core.interns.get("captain").unwrap();
        let chat = intern.coordinator_chat_id.clone();
        let start = crate::now_ms() - 600_000;
        let held = |answer: Result<(), String>, when: &str| {
            let error = answer.expect_err(when);
            assert!(
                error.contains("a person stopped this thread"),
                "{when}: {error}"
            );
        };

        // Written before the Stop, and read only after it.
        wrote_at(&core, &chat, "before", "Keep going", start);
        stop_at(&core, "their-stop", start + 1_000);
        held(
            act(&core, "a1", false, to_thread(false)).await,
            "not a follow-up",
        );
        held(
            act(&core, "a2", false, to_thread(true)).await,
            "a follow-up",
        );

        // Nothing here was written by a person.
        for (id, text) in [
            ("wake", intern_message::activity(&intern, "Two updates")),
            ("zapper-report-1", "Status: completed".into()),
            ("automation-message:1", "Check the build".into()),
            ("github-4f2a", "The check `test` failed.".into()),
            (
                "agent",
                "[Message from Zuse chat B (b). Reply to it with the Zuse `send_message` tool, chat b.]\n\nGo".into(),
            ),
            ("cloud", "[Message from cloud workspace w, session s.]\n\nGo".into()),
        ] {
            wrote_at(&core, &chat, id, &text, start + 2_000);
            wrote_at(&core, "thread", id, &text, start + 2_000);
        }
        held(
            act(&core, "a3", false, to_thread(false)).await,
            "internal messages",
        );

        // The same, stored behind the brief the Intern reads with it.
        for (id, typed, text) in [
            ("late-wake", false, "1 thread report"),
            (
                "late-agent",
                true,
                "[Message from cloud workspace w, session s.]\n\nGo",
            ),
        ] {
            wrote_at(&core, &chat, id, "Your brief.\n\nGo", start + 2_000);
            let source = zuse_protocol::slack::MessageSource::Intern {
                text: text.into(),
                typed,
                sender: intern_message::parse(&intern_message::envelope(&intern, "x"))
                    .unwrap()
                    .0,
            };
            let doc = core.doc_host.open(&chat).unwrap();
            doc.record_message_source(id, &source).unwrap();
        }
        held(
            act(&core, "a3-late", false, to_thread(false)).await,
            "behind a brief",
        );

        // The Intern's own Stop doesn't take the person's over, and giving
        // the thread up and taking it back doesn't lift it.
        let stop = serde_json::json!({"type": "stopWorker", "chatId": "thread"});
        act(&core, "a4", false, stop.clone()).await.unwrap();
        held(
            act(&core, "a5", false, to_thread(true)).await,
            "its own Stop",
        );
        let release = serde_json::json!({"type": "releaseWorker", "chatId": "thread"});
        act(&core, "a6", false, release).await.unwrap();
        act(&core, "a7", false, adopt(&core)).await.unwrap();
        held(
            act(&core, "a8", false, to_thread(false)).await,
            "taken back",
        );

        // To the Intern, after the Stop.
        wrote_at(&core, &chat, "resume", "Yes, resume it", start + 3_000);
        act(&core, "b1", false, to_thread(false)).await.unwrap();
        // The next Stop holds again, until a person writes to the thread.
        stop_at(&core, "their-second-stop", start + 4_000);
        held(
            act(&core, "b2", false, to_thread(false)).await,
            "a new Stop",
        );
        wrote_at(
            &core,
            "thread",
            "theirs",
            "Use the other branch",
            start + 5_000,
        );
        act(&core, "b3", false, to_thread(true)).await.unwrap();

        // Stopped from the Intern's page, and answered on an issue.
        act(&core, "c1", true, stop.clone()).await.unwrap();
        held(
            act(&core, "c2", false, to_thread(true)).await,
            "the Intern's page",
        );
        act(&core, "c3", true, serde_json::json!({"type": "createIssue", "issueId": "issue", "details": {"title": "Login", "description": "", "status": "backlog", "priority": "normal", "labels": []}})).await.unwrap();
        held(
            act(&core, "c4", false, to_thread(true)).await,
            "an edit is no message",
        );
        act(&core, "c5", true, serde_json::json!({"type": "commentIssue", "issueId": "issue", "text": "Go on with it"})).await.unwrap();
        act(&core, "c6", false, to_thread(true)).await.unwrap();

        // The owner's own message to a stopped thread always goes, and frees it.
        act(&core, "d1", true, stop.clone()).await.unwrap();
        act(&core, "d2", true, to_thread(false)).await.unwrap();
        act(&core, "d3", false, to_thread(true)).await.unwrap();

        // A thread the Intern stopped itself is its own to resume.
        act(&core, "e1", false, stop).await.unwrap();
        act(&core, "e2", false, to_thread(true)).await.unwrap();
        core.shutdown().await;
    }

    /// An Intern saying a message isn't a follow-up starts its count over
    /// only when a person wrote to it since the last time.
    #[tokio::test]
    async fn follow_ups_start_over_only_after_a_person_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let core = captain(dir.path(), None).await;
        let chat = core.interns.get("captain").unwrap().coordinator_chat_id;
        let limit = core.interns.get("captain").unwrap().config.max_followups;
        wrote_at(
            &core,
            &chat,
            "ask",
            "Fix the login",
            crate::now_ms() - 1_000,
        );
        taken_on(&core).await;
        for n in 0..limit {
            act(&core, &format!("a{n}"), false, to_thread(false))
                .await
                .unwrap();
        }
        let refused = |answer: Result<(), String>| {
            let error = answer.unwrap_err();
            assert!(error.contains("follow-up limit reached"), "{error}");
        };
        refused(act(&core, "b1", false, to_thread(false)).await);
        let release = serde_json::json!({"type": "releaseWorker", "chatId": "thread"});
        act(&core, "b2", false, release).await.unwrap();
        act(&core, "b3", false, adopt(&core)).await.unwrap();
        refused(act(&core, "b4", false, to_thread(false)).await);

        wrote_at(&core, &chat, "more", "And the logout", crate::now_ms());
        act(&core, "c1", false, to_thread(false)).await.unwrap();
        // That message counts once: these are follow-ups again.
        for n in 0..limit {
            act(&core, &format!("d{n}"), false, to_thread(false))
                .await
                .unwrap();
        }
        refused(act(&core, "d-last", false, to_thread(false)).await);
        core.shutdown().await;
    }

    /// A server whose one thread has the transcript in `.0`, when it can be
    /// read; `.1` is what was sent to the thread.
    #[derive(Default)]
    struct OneThread(
        std::sync::Mutex<Option<serde_json::Value>>,
        std::sync::Mutex<Vec<String>>,
    );
    impl crate::interns::RemoteThreads for OneThread {
        fn start(
            &self,
            _: &zuse_protocol::cloud_orchestration::InternThread,
            _: &str,
            _: &str,
            _: &InternModel,
            _: Option<zuse_protocol::ReasoningLevel>,
        ) -> anyhow::Result<crate::interns::RemoteThread> {
            Ok(crate::interns::RemoteThread {
                workspace: "computer".into(),
                session: "session".into(),
            })
        }
        fn usable_models(
            &self,
            _: &str,
        ) -> anyhow::Result<Option<zuse_protocol::thread_launch::ThreadModels>> {
            Ok(Some(serde_json::from_value(
                serde_json::json!({"providers": [
                {"id": "codex", "name": "Codex", "defaultModel": "gpt-5",
                 "models": [{"id": "gpt-5", "label": "5"}]}]}),
            )?))
        }
        fn message(
            &self,
            _: &crate::interns::CloudThread,
            id: &str,
            _: &str,
        ) -> anyhow::Result<()> {
            self.1.lock().unwrap().push(id.into());
            Ok(())
        }
        fn stop(&self, _: &crate::interns::CloudThread, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn archive(&self, _: &crate::interns::CloudThread, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn transcript(
            &self,
            _: &crate::interns::CloudThread,
        ) -> anyhow::Result<crate::interns::ThreadTranscript> {
            let transcript = self.0.lock().unwrap().clone();
            Ok(serde_json::from_value(
                transcript.ok_or_else(|| anyhow::anyhow!("server unreachable"))?,
            )?)
        }
    }

    /// The same rule for a thread on its own cloud computer, whose Stops only
    /// the server has. When it can't be asked, the message waits here, and is
    /// looked at again before it leaves.
    #[tokio::test]
    async fn a_persons_stop_holds_for_a_thread_on_its_own_computer() {
        let dir = tempfile::tempdir().unwrap();
        let server = std::sync::Arc::new(OneThread::default());
        let core = captain(dir.path(), Some(server.clone())).await;
        let model = serde_json::json!({"harness": "codex", "model": "gpt-5"});
        delegate(&core, "codex", model, None).await.unwrap();
        until("the thread starting", || {
            core.interns.delegations()[0].0 == "sent"
        })
        .await;
        // Its first turn is over, so messages leave at once.
        core.interns.outbox_phase("codex", "settled", None).unwrap();
        let message = |text: &str| serde_json::json!({"type": "messageWorker", "chatId": "zapper-worker-codex", "text": text, "automatic": true});
        let now = crate::now_ms();
        let transcript = |stops: serde_json::Value, theirs: Option<i64>| {
            let mut messages = vec![
                serde_json::json!({"id": "a1", "role": "assistant", "text": "Working", "createdAt": now}),
            ];
            if let Some(at) = theirs {
                messages.push(
                    serde_json::json!({"id": "u2", "role": "user", "text": "Go on", "createdAt": at}),
                );
            }
            Some(serde_json::json!({"available": true, "messages": messages, "stops": stops}))
        };
        let person = serde_json::json!([{"id": "their-stop", "at": now}]);

        // The server is out of reach: taken here, told once it is known.
        *server.0.lock().unwrap() = None;
        act(&core, "a1", false, message("Go on")).await.unwrap();
        *server.0.lock().unwrap() = transcript(person.clone(), None);
        until("the Intern being told", || {
            let events = core.interns.events("captain").unwrap();
            events
                .iter()
                .any(|event| event.summary.contains("a person stopped this thread"))
        })
        .await;
        assert!(core.interns.outbox().unwrap().is_empty());
        assert!(server.1.lock().unwrap().is_empty());

        let error = act(&core, "a2", false, message("Go on")).await.unwrap_err();
        assert!(error.contains("a person stopped this thread"), "{error}");

        *server.0.lock().unwrap() = transcript(person, Some(now + 1));
        act(&core, "a3", false, message("Go on")).await.unwrap();
        until("the message leaving", || {
            *server.1.lock().unwrap() == ["a3"]
        })
        .await;

        core.interns.outbox_phase("a3", "settled", None).unwrap();
        // Its own Stop comes back from the server under its own id.
        let stop = serde_json::json!({"type": "stopWorker", "chatId": "zapper-worker-codex"});
        act(&core, "own-stop", false, stop).await.unwrap();
        *server.0.lock().unwrap() =
            transcript(serde_json::json!([{"id": "own-stop", "at": now + 5}]), None);
        act(&core, "a4", false, message("Go on")).await.unwrap();
        until("the last message leaving", || {
            server.1.lock().unwrap().len() == 2
        })
        .await;
        core.shutdown().await;
    }

    /// The Intern hears at once that a model can't run, with what can. The
    /// computer's own agents (here: only `mock`) don't decide it.
    #[tokio::test]
    async fn a_cloud_thread_is_checked_against_what_the_server_says_runs() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server(
            Some(serde_json::json!({"providers": [
            {"id": "claude-code", "name": "Claude", "defaultModel": "claude-opus-5-5",
             "models": [{"id": "claude-opus-5-5", "label": "Opus"}]},
            {"id": "zuse", "name": "Zuse", "defaultModel": "",
             "models": [{"id": "managed/claude-opus-5.5", "label": "Opus"}]}]})),
            "runtime_authority_unreachable",
            Default::default(),
            Default::default(),
        );
        let core = captain(dir.path(), Some(std::sync::Arc::new(server))).await;
        let model =
            |harness: &str, model: &str| serde_json::json!({"harness": harness, "model": model});
        delegate(
            &core,
            "claude",
            model("claude-code", "claude-opus-5-5"),
            None,
        )
        .await
        .unwrap();
        delegate(
            &core,
            "credits",
            model("zuse", "managed/claude-opus-5.5"),
            None,
        )
        .await
        .unwrap();
        for (id, harness, name) in [
            ("signed-out", "codex", "gpt-6"),
            ("gone", "claude-code", "claude-opus-9"),
            ("own-computers", "mock", "mock-1"),
        ] {
            let error = delegate(&core, id, model(harness, name), None)
                .await
                .unwrap_err();
            assert!(
                error.contains(&format!("{name} on {harness}"))
                    && error
                        .contains("claude-code: claude-opus-5-5; zuse: managed/claude-opus-5.5"),
                "{error}"
            );
        }
        let row = |harness: &str, model: &str| (harness.to_owned(), model.to_owned(), None);
        assert_eq!(
            threads(&core),
            [
                row("claude-code", "claude-opus-5-5"),
                row("zuse", "managed/claude-opus-5.5"),
            ]
        );
        core.shutdown().await;
    }

    /// When the list could not be read first, the choice goes out as the
    /// Intern made it and the server decides. Its refusal ends the delivery
    /// and wakes the Intern; it is not tried again for ever.
    #[tokio::test]
    async fn a_thread_the_server_refuses_is_reported_and_not_retried() {
        let dir = tempfile::tempdir().unwrap();
        let server = std::sync::Arc::new(Server(
            None,
            "agent_connection_required",
            Default::default(),
            Default::default(),
        ));
        let core = captain(dir.path(), Some(server)).await;
        let model = serde_json::json!({"harness": "codex", "model": "gpt-6"});
        delegate(&core, "codex", model, None).await.unwrap();
        assert_eq!(
            threads(&core),
            [("codex".to_owned(), "gpt-6".to_owned(), None)]
        );
        until("the refusal", || {
            core.interns.delegations()[0].0 == "cancelled"
        })
        .await;
        let refused = || {
            core.interns
                .events("captain")
                .unwrap()
                .into_iter()
                .find(|event| event.kind == "failed")
        };
        until("the report", || refused().is_some()).await;
        let summary = refused().unwrap().summary;
        assert!(
            summary.contains("gpt-6 on codex") && summary.contains("agent_connection_required"),
            "{summary}"
        );
        core.shutdown().await;
    }

    /// The provider is down, so its list lacks the model: nothing is refused,
    /// here or by the server. The thread waits, the Intern is told it does,
    /// and it starts by itself once the list is back.
    #[tokio::test]
    async fn a_thread_waits_for_a_list_that_could_not_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let server = std::sync::Arc::new(Server(
            Some(serde_json::json!({"providers": [
                {"id": "codex", "name": "Codex", "defaultModel": "gpt-5",
                 "models": [{"id": "gpt-5", "label": "5"}]}],
                "unread": ["codex"]})),
            zuse_protocol::thread_launch::UNREAD,
            Default::default(),
            Default::default(),
        ));
        let core = captain(dir.path(), Some(server.clone())).await;
        let model = serde_json::json!({"harness": "codex", "model": "gpt-6"});
        delegate(&core, "codex", model, None).await.unwrap();
        let event = |kind: &str| {
            let events = core.interns.events("captain").unwrap();
            events.into_iter().find(|event| event.kind == kind)
        };
        until("the wait being told", || event("deliveryPending").is_some()).await;
        let summary = event("deliveryPending").unwrap().summary;
        assert!(summary.contains("tried again by itself"), "{summary}");
        assert_eq!(core.interns.delegations()[0].0, "sending");
        server.2.store(true, std::sync::atomic::Ordering::SeqCst);
        until("the thread starting", || {
            core.interns.delegations()[0].0 == "sent"
        })
        .await;
        assert!(event("failed").is_none());
        assert_eq!(
            threads(&core),
            [("codex".to_owned(), "gpt-6".to_owned(), None)]
        );
        core.shutdown().await;
    }

    /// Found 2026-12-24 by reading: every waiting thread asked again every 3
    /// seconds for as long as it waited, and each time the server asked the
    /// account's provider for its models.
    #[tokio::test]
    async fn a_waiting_thread_is_tried_less_often_until_somebody_writes_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let server = std::sync::Arc::new(Server(
            None,
            zuse_protocol::thread_launch::UNREAD,
            Default::default(),
            Default::default(),
        ));
        let core = captain(dir.path(), Some(server.clone())).await;
        let model = serde_json::json!({"harness": "codex", "model": "gpt-6"});
        delegate(&core, "codex", model, None).await.unwrap();
        let tries = || server.3.lock().unwrap().clone();
        until("the first try", || !tries().is_empty()).await;
        // From here only sleeping moves the clock. A try goes out with the
        // pass after its wait, and passes are 3 seconds apart.
        tokio::time::pause();
        tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        let gaps = |tries: &[tokio::time::Instant]| -> Vec<f32> {
            let pairs = tries.windows(2);
            pairs.map(|w| (w[1] - w[0]).as_secs_f32()).collect()
        };
        let waited = gaps(&tries());
        let expected = [3., 6., 12., 24., 48., 60., 60.];
        assert!(waited.len() >= expected.len(), "{waited:?}");
        for (n, gap) in waited.iter().enumerate() {
            let wait = expected.get(n).copied().unwrap_or(60.);
            assert!((wait - 0.6..wait + 3.6).contains(gap), "{n}: {waited:?}");
        }

        let before = tries().len();
        let text = "Is it running yet?".into();
        let message = InternAction::MessageWorker {
            chat_id: "zapper-worker-codex".into(),
            text,
            automatic: false,
        };
        let message = crate::interns::tests::command("captain", "ask", message);
        core.interns.command(message).unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        let after = tries()[before..].to_vec();
        assert!(after.len() >= 2, "{} tries in 8 seconds", after.len());
        assert!(gaps(&after)[0] < 6.6, "{:?}", gaps(&after));
        tokio::time::resume();
        core.shutdown().await;
    }

    /// Its first run ends before the agent has a conversation, as when it is
    /// not signed in yet; later runs work.
    struct FailsToStartOnce(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    #[async_trait::async_trait]
    impl zuse_providers::Harness for FailsToStartOnce {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Fails to start once"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> zuse_protocol::SteeringMode {
            zuse_protocol::SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[zuse_protocol::ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<zuse_protocol::Model>, zuse_providers::HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            request: zuse_protocol::RunRequest,
            _: zuse_providers::RunControls,
        ) -> Result<
            futures::stream::BoxStream<
                'static,
                Result<zuse_protocol::AgentEvent, zuse_providers::HarnessError>,
            >,
            zuse_providers::HarnessError,
        > {
            use futures::StreamExt;
            use zuse_protocol::{AgentEvent, DoneStatus};
            let mut prompts = self.0.lock().unwrap();
            prompts.push(request.prompt);
            let done = |status, error: Option<&str>, session: Option<&str>| {
                Ok(AgentEvent::Done {
                    status,
                    result: None,
                    error: error.map(Into::into),
                    session_id: session.map(Into::into),
                })
            };
            let events = if prompts.len() == 1 {
                vec![done(
                    DoneStatus::Errored,
                    Some("Sign in to this agent first."),
                    None,
                )]
            } else {
                vec![
                    Ok(AgentEvent::SessionStarted {
                        harness: HarnessId::Mock,
                        model: "mock-1".into(),
                        tools: vec![],
                        cwd: request.cwd,
                        session_id: "conversation".into(),
                        assistant_message_id: format!("reply-{}", prompts.len()),
                    }),
                    done(DoneStatus::Completed, None, Some("conversation")),
                ]
            };
            Ok(futures::stream::iter(events).boxed())
        }
    }

    /// A new Intern's opening never reached an agent. The owner's message
    /// then starts the agent's conversation, so it says who the Intern is;
    /// the message after that doesn't say it again. (ZAP-68)
    #[tokio::test]
    async fn an_agent_that_starts_fresh_is_told_who_the_intern_is() {
        let dir = tempfile::tempdir().unwrap();
        let prompts = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let mut registry = HarnessRegistry::new();
        registry.register(std::sync::Arc::new(FailsToStartOnce(prompts.clone())));
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir.path()).unwrap(),
            std::sync::Arc::new(registry),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let mut config = crate::interns::tests::config();
        config.home_device_id = core.device_id.clone();
        config.worker_device_id = core.device_id.clone();
        config.repositories.clear();
        config.name = "seo agent".into();
        let command =
            crate::interns::tests::command("seo", "create", InternAction::Create { config });
        let mut params = serde_json::to_value(command).unwrap();
        params["introduce"] = true.into();
        value(&core.rpc_service(), "InternCommand", params).await;
        let chat = core.interns.get("seo").unwrap().coordinator_chat_id;
        let ran = async |count: usize| {
            tokio::time::timeout(std::time::Duration::from_secs(20), async {
                while prompts.lock().unwrap().len() < count || core.sessions.turn_in_flight(&chat) {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            prompts.lock().unwrap()[count - 1].clone()
        };
        let opening = ran(1).await;
        assert!(opening.contains("## New conversation"), "{opening}");
        assert!(opening.contains("You are seo agent"), "{opening}");
        for (message, count) in [("Grow organic signups", 2), ("Start with the blog", 3)] {
            let request = serde_json::from_value(serde_json::json!({
                "prompt": message, "cwd": "/tmp", "sandbox": "workspace-write"}))
            .unwrap();
            core.sessions
                .dispatch(&chat, HarnessId::Mock, request, Some(format!("m{count}")))
                .await
                .unwrap();
            let prompt = ran(count).await;
            assert!(prompt.ends_with(&format!("## User message\n{message}")));
            assert_eq!(
                prompt.contains("You are seo agent"),
                count == 2,
                "message {count}: {prompt}"
            );
        }
        core.shutdown().await;
    }

    #[tokio::test]
    async fn a_new_intern_opens_its_own_conversation_once() {
        use zuse_protocol::presentation::intern_message;
        let dir = tempfile::tempdir().unwrap();
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let service = core.rpc_service();
        let create = |id: &str, purpose: &str, introduce: bool| {
            let mut config = crate::interns::tests::config();
            config.home_device_id = core.device_id.clone();
            config.worker_device_id = core.device_id.clone();
            config.repositories.clear();
            config.name = format!("{id} agent");
            config.purpose = purpose.into();
            let command = crate::interns::tests::command(id, id, InternAction::Create { config });
            let mut params = serde_json::to_value(command).unwrap();
            if introduce {
                params["introduce"] = true.into();
            }
            params
        };
        let opening_runs = |id: &str| {
            let chat = core.interns.get(id).unwrap().coordinator_chat_id;
            let opening = intern_message::introduction_id(&chat);
            core.doc_host
                .open(&chat)
                .unwrap()
                .doc()
                .read_commands()
                .unwrap()
                .into_iter()
                .filter_map(|command| match command.payload {
                    zuse_doc::SessionCommandPayload::Run {
                        request,
                        message_id,
                    } if message_id == opening => Some(request),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // Clients that don't ask for an opening keep a quiet start.
        value(
            &service,
            "InternCommand",
            create("content", "Plan posts", false),
        )
        .await;
        assert!(opening_runs("content").is_empty());
        core.interns
            .command(crate::interns::tests::command(
                "content",
                "learned",
                InternAction::WriteFile {
                    path: "USER.md".into(),
                    expected_version: 1,
                    content: "Prefers short drafts.".into(),
                },
            ))
            .unwrap();

        let params = create("seo", "", true);
        value(&service, "InternCommand", params.clone()).await;
        value(&service, "InternCommand", params).await;
        let runs = opening_runs("seo");
        assert_eq!(runs.len(), 1, "a retried creation sends one opening");
        let bot = core.interns.get("seo").unwrap();
        let (_, text) = intern_message::parse(&runs[0].prompt).unwrap();
        for known in ["content agent", "Plan posts", "Prefers short drafts."] {
            assert!(text.contains(known), "{known}");
        }

        // The engine sends the queued opening itself, and preparing it is
        // part of that send. Wait for the send to be settled before preparing
        // anything here: two preparations of one chat at once would each
        // count the other as the conversation's earlier turn.
        let settled = || {
            core.doc_host
                .open(&bot.coordinator_chat_id)
                .unwrap()
                .doc()
                .read_commands()
                .unwrap()
                .iter()
                .all(|command| command.status != zuse_doc::SessionCommandStatus::Pending)
        };
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while !settled() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the engine never settled the opening"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        // Whatever that send left behind, start from nothing.
        core.interns
            .forget_coordinator_turn(&bot.coordinator_chat_id)
            .unwrap();
        let prompt = |message: &str| {
            let mut request: zuse_protocol::RunRequest = serde_json::from_value(
                serde_json::json!({"prompt":message, "cwd":"/tmp","sandbox":"workspace-write"}),
            )
            .unwrap();
            core.interns
                .prepare_request(&bot.coordinator_chat_id, HarnessId::Codex, &mut request)
                .unwrap();
            request.prompt
        };
        let first = prompt(&runs[0].prompt);
        assert!(first.contains("## New conversation") && first.contains("You are seo agent"));
        assert!(!first.contains("Automated update"));
        // The same words later, or any other update, carry no such standing.
        assert!(prompt(&runs[0].prompt).contains("Automated update"));
        let wake = intern_message::activity(&bot, "Build passed");
        assert!(prompt(&wake).contains("Automated update"));

        // It records its responsibility, and can revise it later.
        let write = |id: &str, version: u32| {
            core.interns.command_as(
                crate::interns::tests::command(
                    "seo",
                    id,
                    InternAction::WriteFile {
                        path: "INSTRUCTIONS.md".into(),
                        expected_version: version,
                        content: "Grow organic signups.".into(),
                    },
                ),
                Some(&bot.coordinator_chat_id),
                true,
            )
        };
        write("settle", 1).unwrap();
        assert_eq!(
            core.interns.get("seo").unwrap().config.purpose,
            "Grow organic signups."
        );
        write("rewrite", 2).unwrap();
    }

    #[tokio::test]
    async fn configure_rejects_a_moved_coordinator_before_committing() {
        let dir = tempfile::tempdir().unwrap();
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let service = core.rpc_service();
        let mut config = crate::interns::tests::config();
        config.home_device_id = core.device_id.clone();
        config.worker_device_id = core.device_id.clone();
        config.repositories.clear();
        let create =
            crate::interns::tests::command("release", "create", InternAction::Create { config });
        value(
            &service,
            "InternCommand",
            serde_json::to_value(create).unwrap(),
        )
        .await;
        let before = core.interns.get("release").unwrap();
        let chat = &before.coordinator_chat_id;
        let mut updated = before.config.clone();
        updated.coordinator_model.model = Some("new-model".into());
        let configure = crate::interns::tests::command(
            "release",
            "configure",
            InternAction::Configure { config: updated },
        );
        assert!(core.workspace.set_chat_host(chat, "other").unwrap());
        assert!(
            service
                .handle("InternCommand", serde_json::to_value(&configure).unwrap())
                .await
                .is_err()
        );
        assert!(core.interns.receipt(&configure).unwrap().is_none());
        assert_eq!(
            core.interns.get("release").unwrap().revision,
            before.revision
        );
        assert!(core.workspace.set_chat_host(chat, &core.device_id).unwrap());
        value(
            &service,
            "InternCommand",
            serde_json::to_value(configure).unwrap(),
        )
        .await;
        assert_eq!(
            core.workspace.chat_config(chat).unwrap().model.as_deref(),
            Some("new-model")
        );
        core.shutdown().await;
    }

    #[tokio::test]
    async fn worker_issue_commands_are_limited_to_linked_issues() {
        let dir = tempfile::tempdir().unwrap();
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        core.workspace
            .create_space(
                "repo",
                &core.device_id,
                dir.path().to_str().unwrap(),
                None,
                false,
            )
            .unwrap();
        let service = core.rpc_service();
        value(&service, "Mutate", serde_json::json!({"op":"createChat","chatId":"worker","deviceId":core.device_id,"spaceId":"repo"})).await;
        value(&service, "InternCommand", serde_json::json!({"commandId":"create","internId":"release","expectedRevision":null,"action":{"type":"create","config":{"name":"Release","purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[{"deviceId":"","spaceId":"repo"}],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}})).await;
        value(&service, "InternCommand", serde_json::json!({"commandId":"adopt","internId":"release","expectedRevision":null,"action":{"type":"adoptWorker","worker":{"chatId":"worker","deviceId":core.device_id,"spaceId":"repo","objective":"Work","followups":0}}})).await;
        for id in ["linked", "unlinked"] {
            value(&service,"InternCommand",serde_json::json!({"commandId":format!("create-{id}"),"internId":"release","expectedRevision":null,"action":{"type":"createIssue","issueId":id,"details":{"title":"Work","description":"","dueDate":null}}})).await;
        }
        value(&service,"InternCommand",serde_json::json!({"commandId":"link","internId":"release","expectedRevision":null,"action":{"type":"linkIssueThread","issueId":"linked","chatId":"worker"}})).await;
        let worker_command = |id: &str, issue: &str| serde_json::json!({"commandId":id,"internId":"release","expectedRevision":null,"_internActor":"worker","_internWorkerChatId":"worker","action":{"type":"commentIssue","issueId":issue,"text":"Tests passed"}});
        value(
            &service,
            "InternCommand",
            worker_command("report", "linked"),
        )
        .await;
        assert!(
            service
                .handle("InternCommand", worker_command("foreign", "unlinked"))
                .await
                .is_err()
        );
        let mut forbidden = worker_command("close", "linked");
        forbidden["action"] = serde_json::json!({"type":"editIssue","issueId":"linked","details":{"title":"Closed","description":"","status":"done","dueDate":null}});
        assert!(service.handle("InternCommand", forbidden).await.is_err());
        let intern = core.interns.get("release").unwrap();
        assert_eq!(
            intern.issues[0].activity.last().unwrap().actor.as_deref(),
            Some("worker")
        );
        assert_eq!(intern.issues[1].activity.len(), 1);
        // Simulate a crash after the Intern receipt commits but before the
        // registry chat configuration is applied by RPC.
        let mut wanted = core.interns.get("release").unwrap().config;
        wanted.coordinator_model.model = Some("repaired-model".into());
        let configure = InternCommand {
            command_id: "interrupted-configure".into(),
            intern_id: "release".into(),
            expected_revision: None,
            action: InternAction::Configure { config: wanted },
        };
        core.interns.command(configure.clone()).unwrap();
        value(&service,"InternCommand",serde_json::json!({"commandId":"after-configure","internId":"release","expectedRevision":null,"action":{"type":"createIssue","issueId":"another","details":{"title":"Another","description":"","dueDate":null}}})).await;
        let reply = value(
            &service,
            "InternCommand",
            serde_json::to_value(&configure).unwrap(),
        )
        .await;
        assert_eq!(
            reply["config"]["coordinatorModel"]["model"],
            "repaired-model"
        );
        let coordinator = core.interns.get("release").unwrap().coordinator_chat_id;
        assert_eq!(
            core.workspace
                .chat_config(&coordinator)
                .unwrap()
                .model
                .as_deref(),
            Some("repaired-model")
        );
        // A completed repair does not overwrite a subsequent model picker edit.
        let mut selected = core.workspace.chat_config(&coordinator).unwrap();
        selected.model = Some("picked-later".into());
        core.workspace
            .set_chat_config(&coordinator, &selected)
            .unwrap();
        value(
            &service,
            "InternCommand",
            serde_json::to_value(&configure).unwrap(),
        )
        .await;
        assert_eq!(
            core.workspace
                .chat_config(&coordinator)
                .unwrap()
                .model
                .as_deref(),
            Some("picked-later")
        );
        let mut renamed = core.interns.get("release").unwrap().config;
        renamed.name = "Renamed".into();
        let rename = InternCommand {
            command_id: "rename-only".into(),
            intern_id: "release".into(),
            expected_revision: None,
            action: InternAction::Configure { config: renamed },
        };
        core.interns.command(rename.clone()).unwrap();
        value(
            &service,
            "InternCommand",
            serde_json::to_value(&rename).unwrap(),
        )
        .await;
        assert_eq!(
            core.workspace.chat_config(&coordinator).unwrap().model,
            selected.model
        );
        selected
            .model_options
            .insert("effort".into(), "high".into());
        core.workspace
            .set_chat_config(&coordinator, &selected)
            .unwrap();
        let fresh = InternCommand {
            command_id: "fresh-after-crash".into(),
            intern_id: "release".into(),
            expected_revision: None,
            action: InternAction::FreshConversation,
        };
        let next = core
            .interns
            .command(fresh.clone())
            .unwrap()
            .unwrap()
            .coordinator_chat_id;
        value(
            &service,
            "InternCommand",
            serde_json::to_value(&fresh).unwrap(),
        )
        .await;
        let restored = core.workspace.chat_config(&next).unwrap();
        assert_eq!(restored.harness, selected.harness);
        assert_eq!(restored.model, selected.model);
        assert_eq!(restored.model_options, selected.model_options);
        core.shutdown().await;
    }

    /// Clients, peers and coordinators from before the rename keep working:
    /// old method names, `zotId` and the old internal fields are served as
    /// current ones (legacy, remove after one release).
    #[tokio::test]
    async fn pre_rename_method_names_and_fields_are_still_served() {
        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::local(dir.path()).unwrap();
        let store_root = profile.store_root().to_path_buf();
        let core = EngineCore::assemble_with_profile(
            profile,
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        core.workspace
            .create_space(
                "repo",
                &core.device_id,
                dir.path().to_str().unwrap(),
                None,
                false,
            )
            .unwrap();
        let service = core.rpc_service();
        value(&service, "Mutate", serde_json::json!({"op":"createChat","chatId":"worker","deviceId":core.device_id,"spaceId":"repo"})).await;
        let created = value(&service, "ZapperCommand", serde_json::json!({"commandId":"create","zapperId":"release","expectedRevision":null,"action":{"type":"create","config":{"name":"Release","purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[{"deviceId":core.device_id,"spaceId":"repo"}],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}})).await;
        assert_eq!(created["coordinatorChatId"], "zapper-release-0");
        value(&service, "ZapperCommand", serde_json::json!({"commandId":"adopt","zapperId":"release","expectedRevision":null,"action":{"type":"adoptWorker","worker":{"chatId":"worker","deviceId":core.device_id,"spaceId":"repo","objective":"Work","followups":0}}})).await;
        value(&service, "ZapperCommand", serde_json::json!({"commandId":"issue","zapperId":"release","expectedRevision":null,"action":{"type":"createIssue","issueId":"linked","details":{"title":"Work","description":"","dueDate":null}}})).await;
        value(&service, "ZapperCommand", serde_json::json!({"commandId":"link","zapperId":"release","expectedRevision":null,"action":{"type":"linkIssueThread","issueId":"linked","chatId":"worker"}})).await;
        // A worker's report as an older peer engine forwards it.
        value(&service, "ZapperCommand", serde_json::json!({"commandId":"report","zapperId":"release","expectedRevision":null,"_zapperActor":"worker","_zapperWorkerChatId":"worker","action":{"type":"commentIssue","issueId":"linked","text":"Tests passed"}})).await;
        let intern = core.interns.get("release").unwrap();
        assert_eq!(
            intern.issues[0].activity.last().unwrap().actor.as_deref(),
            Some("worker")
        );
        // Old names read the same data, in the shape older clients parse.
        let files = value(
            &service,
            "ZapperFiles",
            serde_json::json!({"zapperId":"release"}),
        )
        .await;
        assert!(!files.as_array().unwrap().is_empty());
        let events = value(
            &service,
            "ZapperEvents",
            serde_json::json!({"zapperId":"release"}),
        )
        .await;
        let current = value(
            &service,
            "InternEvents",
            serde_json::json!({"internId":"release"}),
        )
        .await;
        assert_eq!(
            events.as_array().unwrap().len(),
            current.as_array().unwrap().len()
        );
        for (old, new) in events
            .as_array()
            .unwrap()
            .iter()
            .zip(current.as_array().unwrap())
        {
            assert_eq!(old["zapperId"], "release");
            assert!(old.get("internId").is_none());
            assert_eq!(new["internId"], "release");
        }
        let board = value(
            &service,
            "ZapperIssue",
            serde_json::json!({"zapperId":"release","issueId":"ZAP-1"}),
        )
        .await;
        assert_eq!(board["id"], "linked");
        // Control calls from tools started before the rename.
        let token = std::fs::read_to_string(store_root.join("interns/control-token")).unwrap();
        let info = value(
            &service,
            zuse_protocol::control::API_INFO,
            serde_json::json!({}),
        )
        .await;
        assert!(
            info["capabilities"]
                .as_array()
                .unwrap()
                .contains(&"zappers.v1".into())
        );
        let via_call = value(
            &service,
            zuse_protocol::control::CALL,
            serde_json::json!({"token":token,"method":"ZapperFiles","params":{"zapperId":"release"}}),
        )
        .await;
        assert_eq!(via_call, files);
        // A control call by a pre-rename name is answered in the old shape.
        let events_via_call = value(
            &service,
            zuse_protocol::control::CALL,
            serde_json::json!({"token":token,"method":"ZapperEvents","params":{"zapperId":"release"}}),
        )
        .await;
        assert_eq!(events_via_call, events);
        // Hosted web tabs and engines from before the rename send Zot names.
        let zot_files = value(&service, "ZotFiles", serde_json::json!({"zotId":"release"})).await;
        assert_eq!(zot_files, files);
        core.shutdown().await;
    }

    /// What an Intern reaches with its own turn's credential, through the gate
    /// its tools use.
    #[tokio::test]
    async fn a_intern_acts_as_itself_on_its_automations_and_channel() {
        use zuse_protocol::{
            automation,
            control::{CALL, INTERN_AUTOMATIONS, INTERN_SLACK},
            slack::InternSlackRequest,
        };
        #[derive(Default, Clone)]
        struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<InternSlackRequest>>>);
        impl crate::interns::RemoteSlack for Recorder {
            fn call(
                &self,
                _: &Intern,
                request: InternSlackRequest,
            ) -> futures::future::BoxFuture<'static, anyhow::Result<serde_json::Value>>
            {
                self.0.lock().unwrap().push(request);
                Box::pin(async { Ok(serde_json::json!({"linked":true})) })
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let (sent, mut running) = tokio::sync::mpsc::unbounded_channel();
        let registry = std::sync::Arc::new(HarnessRegistry::new());
        registry.register(std::sync::Arc::new(crate::rpc::mcp_access::tests::HeldRun(
            sent,
            HarnessId::Mock,
            false,
        )));
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir.path()).unwrap(),
            registry,
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let service = core.rpc_service();
        for id in ["release", "other"] {
            value(&service, "InternCommand", serde_json::json!({"commandId":format!("create-{id}"),"internId":id,"expectedRevision":null,"action":{"type":"create","config":{"name":id,"purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}})).await;
        }
        // Not linked to a channel on this computer: an answer, not an error.
        let intern = core.interns.get("release").unwrap();
        let unlinked = core
            .interns
            .slack_call(
                &intern,
                zuse_protocol::slack::InternSlackAction::Read {
                    channel: None,
                    since: None,
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(unlinked["linked"], false);
        let slack = Recorder::default();
        core.interns.set_slack(std::sync::Arc::new(slack.clone()));

        let token = core.interns.grant(&intern.coordinator_chat_id);
        let ask = |method: &str, params: serde_json::Value| {
            let call = serde_json::json!({"token":token,"method":method,"params":params});
            let service = &service;
            async move {
                match service.handle(CALL, call).await? {
                    RpcReply::Value(value) => Ok::<_, RpcError>(value),
                    _ => panic!("expected a unary reply"),
                }
            }
        };
        let list = serde_json::json!({"internId":"release","action":"list"});
        // The credential is only good during its turn.
        assert!(ask(INTERN_AUTOMATIONS, list.clone()).await.is_err());
        core.interns
            .deliver_automation("release", "intern:release", "automation-one", "Look")
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), running.recv())
            .await
            .unwrap()
            .unwrap();

        assert_eq!(
            ask(INTERN_AUTOMATIONS, list).await.unwrap(),
            serde_json::json!([])
        );
        let made = ask(INTERN_AUTOMATIONS, serde_json::json!({"internId":"release","action":"save","automation":{"name":"Morning","prompt":"Look","enabled":true,"triggers":[{"_tag":"schedule","cron":"0 9 * * *","timezone":"UTC"}]}})).await.unwrap();
        // Interns run with full access: what one creates is on.
        assert_eq!(made["config"]["enabled"], true);
        // `needsApproval` is left out when false.
        assert_ne!(made["needsApproval"], true);
        // Once off, only the owner turns it back on.
        let made = ask(INTERN_AUTOMATIONS, serde_json::json!({"internId":"release","action":"setEnabled","id":made["id"],"expectedRevision":made["revision"],"enabled":false})).await.unwrap();
        assert_eq!(made["config"]["enabled"], false);
        let on = serde_json::json!({"internId":"release","action":"setEnabled","id":made["id"],"expectedRevision":made["revision"],"enabled":true});
        assert!(ask(INTERN_AUTOMATIONS, on.clone()).await.is_err());
        // Nor by going round its own method, or for another Intern.
        let mut config = made["config"].clone();
        config["enabled"] = true.into();
        assert!(ask(automation::SAVE, serde_json::json!({"internId":"release","id":made["id"],"expectedRevision":made["revision"],"config":config})).await.is_err());
        assert!(
            ask(
                INTERN_AUTOMATIONS,
                serde_json::json!({"internId":"other","action":"list"})
            )
            .await
            .is_err()
        );
        // The owner can.
        assert_eq!(
            value(&service, INTERN_AUTOMATIONS, on).await["config"]["enabled"],
            true
        );

        // An automation woke it, so what it posts is nobody's request.
        ask(
            INTERN_SLACK,
            serde_json::json!({"internId":"release","action":"post","text":"hi","unprompted":false}),
        )
        .await
        .unwrap();
        let posts = slack.0.lock().unwrap().clone();
        assert_eq!(posts.len(), 1);
        assert!(posts[0].unprompted && !posts[0].message_id.is_empty());
        let _ = core.sessions.interrupt(&intern.coordinator_chat_id).await;
        core.shutdown().await;
    }

    #[tokio::test]
    async fn issue_lists_and_pending_events_are_opt_in_for_old_callers() {
        use zuse_protocol::control::{INTERN_EVENTS, INTERN_ISSUE};
        let dir = tempfile::tempdir().unwrap();
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let service = core.rpc_service();
        value(&service, "InternCommand", serde_json::json!({"commandId":"create","internId":"release","expectedRevision":null,"action":{"type":"create","config":{"name":"Release","purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}})).await;
        for (id, status) in [("open", "todo"), ("shipped", "done")] {
            value(&service,"InternCommand",serde_json::json!({"commandId":format!("create-{id}"),"internId":"release","expectedRevision":null,"action":{"type":"createIssue","issueId":id,"details":{"title":id,"description":"x".repeat(3000),"status":status,"dueDate":null}}})).await;
        }
        for id in ["handled", "new"] {
            core.interns
                .record_event(&InternEvent {
                    id: id.into(),
                    intern_id: "release".into(),
                    worker_chat_id: "w".into(),
                    kind: "settled".into(),
                    summary: "Status: done".into(),
                    acknowledged: false,
                })
                .unwrap();
        }
        core.interns
            .acknowledge("release", &["handled".into()])
            .unwrap();

        // Callers from before the flags read what they always did.
        let board = value(
            &service,
            INTERN_ISSUE,
            serde_json::json!({"internId":"release"}),
        )
        .await;
        assert!(board["config"].is_object());
        assert_eq!(board["issues"].as_array().unwrap().len(), 2);
        let all = value(
            &service,
            INTERN_EVENTS,
            serde_json::json!({"internId":"release"}),
        )
        .await;
        assert_eq!(all.as_array().unwrap().len(), 2);

        let list = value(
            &service,
            INTERN_ISSUE,
            serde_json::json!({"internId":"release","list":true}),
        )
        .await;
        let issues = list["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0]["code"], "ZAP-1");
        assert_eq!(issues[0]["status"], "todo");
        assert_eq!(issues[0]["pullRequests"], 0);
        assert_eq!(list["closedIssues"], 1);
        assert!(list.to_string().len() < 1000, "{list}");
        let with_closed = value(
            &service,
            INTERN_ISSUE,
            serde_json::json!({"internId":"release","list":true,"closed":true}),
        )
        .await;
        assert_eq!(with_closed["issues"].as_array().unwrap().len(), 2);
        let one = value(
            &service,
            INTERN_ISSUE,
            serde_json::json!({"internId":"release","issueId":"ZAP-2","list":true}),
        )
        .await;
        assert_eq!(one["details"]["description"].as_str().unwrap().len(), 3000);

        let pending = value(
            &service,
            INTERN_EVENTS,
            serde_json::json!({"internId":"release","pending":true}),
        )
        .await;
        let pending = pending.as_array().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0]["id"], "new");
        core.shutdown().await;
    }

    #[tokio::test]
    async fn intern_digest_rpc_returns_structured_work_and_team_memory_summary() {
        use zuse_protocol::control::{INTERN_DIGEST, TEAM_MEMORY};
        let dir = tempfile::tempdir().unwrap();
        let profile = EngineProfile::local(dir.path()).unwrap();
        let core = EngineCore::assemble_with_profile(
            profile,
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let service = core.rpc_service();
        value(
            &service,
            "InternCommand",
            serde_json::json!({"commandId":"create","internId":"release","expectedRevision":null,"action":{"type":"create","config":{"name":"Release","purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}}),
        )
        .await;
        value(
            &service,
            "InternCommand",
            serde_json::json!({"commandId":"i1","internId":"release","expectedRevision":null,"action":{"type":"createIssue","issueId":"ship","details":{"title":"Ship v2","description":"","dueDate":null}}}),
        )
        .await;
        value(
            &service,
            "InternCommand",
            serde_json::json!({"commandId":"c1","internId":"release","expectedRevision":null,"action":{"type":"closeIssue","issueId":"ship","outcome":"completed","note":"Shipped to production."}}),
        )
        .await;
        value(
            &service,
            TEAM_MEMORY,
            serde_json::json!({"action":"write","path":"TEAM.md","content":"# Team\nRelease window is Thursday.","expectedVersion":0}),
        )
        .await;

        let digest = value(
            &service,
            INTERN_DIGEST,
            serde_json::json!({"internId":"release","limit":5}),
        )
        .await;
        assert_eq!(digest["internId"], "release");
        assert_eq!(digest["shippedTotal"], 1);
        assert_eq!(digest["shipped"][0]["code"], "ZAP-1");
        assert_eq!(digest["teamMemoryTotal"], 1);
        assert_eq!(digest["teamMemory"][0]["path"], "TEAM.md");
        let markdown = digest["markdown"].as_str().unwrap();
        assert!(markdown.contains("## Shipped"));
        assert!(markdown.contains("## Shared Team Memory"));
        core.shutdown().await;
    }

    async fn value(
        service: &EngineRpc,
        method: &str,
        params: serde_json::Value,
    ) -> serde_json::Value {
        match service.handle(method, params).await.unwrap() {
            RpcReply::Value(v) => v,
            _ => panic!("expected a unary reply"),
        }
    }
}

/// What the engine's current account means for an Intern request made for
/// `expected` (in `expected_org`), by the rule a cloud computer's connection
/// uses (`state::cloud_account::Check::ends_connection` in the app): only
/// another user, or the same user in another named organization, is a
/// change. No account or no organization yet is a passing state.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AccountScope {
    Same,
    NotReady,
    Changed,
}

pub(crate) fn account_scope(
    expected: &Option<String>,
    expected_org: Option<&str>,
    account: Option<&str>,
    organization: Option<&str>,
) -> AccountScope {
    let Some(account) = account.filter(|id| !id.is_empty()) else {
        return AccountScope::NotReady;
    };
    if expected.as_deref() != Some(account) {
        return AccountScope::Changed;
    }
    match (expected_org, organization) {
        (a, b) if a == b => AccountScope::Same,
        (Some(_), None) => AccountScope::NotReady,
        _ => AccountScope::Changed,
    }
}

#[cfg(test)]
mod account_scope_tests {
    use super::*;

    /// ZAP-50. A team Intern's Automations said "Your account changed.
    /// Choose where this Intern runs again." while nothing changed: the
    /// engine's organization was not loaded yet (2026-12-21). Only another
    /// user or another named organization is a change.
    #[test]
    fn only_another_user_or_named_organization_is_an_account_change() {
        let owner = Some("owner".to_owned());
        assert_eq!(
            account_scope(&owner, Some("team"), Some("owner"), Some("team")),
            AccountScope::Same
        );
        assert_eq!(
            account_scope(&owner, None, Some("owner"), None),
            AccountScope::Same
        );
        assert_eq!(
            account_scope(&owner, Some("team"), None, None),
            AccountScope::NotReady
        );
        assert_eq!(
            account_scope(&owner, Some("team"), Some("owner"), None),
            AccountScope::NotReady
        );
        assert_eq!(
            account_scope(&owner, Some("team"), Some("other"), Some("team")),
            AccountScope::Changed
        );
        assert_eq!(
            account_scope(&owner, Some("team"), Some("owner"), Some("elsewhere")),
            AccountScope::Changed
        );
        assert_eq!(
            account_scope(&owner, None, Some("owner"), Some("team")),
            AccountScope::Changed
        );
    }
}
