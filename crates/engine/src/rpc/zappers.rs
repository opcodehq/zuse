use super::*;
use zuse_protocol::zappers::ZapperAction;

/// A new Zapper's first turn, for its computer to admit.
type Introduction = (String, zuse_doc::SessionCommandEntry);

impl EngineRpc {
    /// Provision through the account authority, then call the computer's
    /// engine through the server's relay. Stable create and command
    /// identities let retries repair a partial launch.
    pub(super) async fn cloud_zapper(
        &self,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if !crate::cloud::beta_enabled() {
            return Err(RpcError::Failed(crate::cloud::BETA_MESSAGE.into()));
        }
        use zuse_protocol::zappers::CloudZapperTarget;
        let failed = |e: anyhow::Error| RpcError::Failed(e.to_string());
        let (target, expected_account, expected_organization) =
            CloudZapperTarget::take(&mut params).map_err(RpcError::Failed)?;
        let auth = crate::cloud::identity::CloudIdentity::workspace(self.auth()?.clone())
            .with_account(self.account.clone());
        let account = auth.user_id();
        let organization = auth.state().org_id().map(str::to_owned);
        if expected_account != account
            || expected_organization != organization
            || params.get("_zapperActor").is_some()
            || params.get("_zapperWorkerChatId").is_some()
        {
            return Err(RpcError::Failed(
                "Your account changed. Choose where this Zapper runs again.".into(),
            ));
        }
        let object = params
            .as_object_mut()
            .ok_or_else(|| RpcError::Failed("This Zapper request is invalid.".into()))?;
        object.remove("targetDeviceId");
        let (workspace, computer) = match target {
            CloudZapperTarget::Create(create) => {
                if method != zuse_protocol::control::ZAPPER_COMMAND {
                    return Err(RpcError::Failed(
                        "A cloud computer is only created for a new Zapper.".into(),
                    ));
                }
                let create = cloud_create_request(&mut params, create)?;
                let result = crate::cloud::handle(&auth, methods::CLOUD_CREATE, create)
                    .await
                    .map_err(failed)?;
                let (workspace, computer) = created_zapper_computer(&result)?;
                params["cloudInitialize"] = true.into();
                (workspace, Some(computer))
            }
            CloudZapperTarget::Computer(workspace) => (workspace, None),
        };
        // A cloud Zapper lives on its own computer: deleting the Zapper
        // deletes that computer, without waking it first.
        if computer.is_none()
            && method == zuse_protocol::control::ZAPPER_COMMAND
            && let Some(command) = zuse_protocol::zappers::parse_command(params.clone())
                .ok()
                .filter(|command| matches!(command.action, ZapperAction::Delete))
        {
            crate::cloud::handle(
                &auth,
                methods::CLOUD_ZAPPER_COMPUTER_DELETE,
                serde_json::json!({
                    "zapperId": command.zapper_id,
                    "expectedAccountId": account,
                    "expectedOrganizationId": organization,
                }),
            )
            .await
            .map_err(failed)?;
            return RpcReply::value(
                &serde_json::json!({ "cloudZapperDeleted": command.zapper_id }),
            );
        }
        let workspace = workspace.as_str();
        // Relayed by the server, which decides who may make the call; this
        // engine never connects to the computer for it.
        let mut value = crate::cloud::zapper_call(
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
            if let Some(computer) = computer {
                value["cloudComputer"] = computer;
            }
        }
        RpcReply::value(&value)
    }

    /// A Zapper's automations, for the owner or (with `_zapperActor`, which
    /// only the control gate sets) the Zapper itself.
    pub(super) async fn zapper_automations(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let service = self
            .automations
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Automations are unavailable on this engine".into()))?;
        let zapper = params["zapperId"]
            .as_str()
            .ok_or_else(|| RpcError::BadParams("zapperId is required".into()))?
            .to_owned();
        let by_zapper = params.get("_zapperActor").is_some();
        let action =
            serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?;
        RpcReply::value(
            &service
                .for_zapper(&zapper, by_zapper, action)
                .await
                .map_err(RpcError::Failed)?,
        )
    }

    pub(super) async fn zapper_slack(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let failed = |e: anyhow::Error| RpcError::Failed(e.to_string());
        let zappers = self
            .zappers
            .as_ref()
            .ok_or_else(|| RpcError::Capability("zappers.v1".into()))?;
        let zapper = params["zapperId"]
            .as_str()
            .ok_or_else(|| RpcError::BadParams("zapperId is required".into()))?;
        let zapper = zappers.get(zapper).map_err(failed)?;
        let chat = zapper.coordinator_chat_id.clone();
        // The message being answered says whether a person asked for this.
        let turn = self
            .doc_host
            .open_local(&chat)
            .ok()
            .and_then(|handle| handle.doc().read_entries().ok())
            .and_then(|entries| zappers.post_turn(&chat, &entries));
        let action =
            serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?;
        RpcReply::value(
            &zappers
                .slack_call(&zapper, action, turn)
                .await
                .map_err(failed)?,
        )
    }

    pub(super) async fn zapper_discord(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let failed = |e: anyhow::Error| RpcError::Failed(e.to_string());
        let zappers = self
            .zappers
            .as_ref()
            .ok_or_else(|| RpcError::Capability("zappers.v1".into()))?;
        let zapper = params["zapperId"]
            .as_str()
            .ok_or_else(|| RpcError::BadParams("zapperId is required".into()))?;
        let zapper = zappers.get(zapper).map_err(failed)?;
        let chat = zapper.coordinator_chat_id.clone();
        let turn = self
            .doc_host
            .open_local(&chat)
            .ok()
            .and_then(|handle| handle.doc().read_entries().ok())
            .and_then(|entries| zappers.post_turn(&chat, &entries));
        let action =
            serde_json::from_value(params).map_err(|e| RpcError::BadParams(e.to_string()))?;
        RpcReply::value(
            &zappers
                .discord_call(&zapper, action, turn)
                .await
                .map_err(failed)?,
        )
    }

    pub fn set_website_connector(
        &mut self,
        connector: std::sync::Arc<dyn crate::website::Connector>,
    ) {
        self.website_connector = connector;
    }

    pub(super) async fn zapper_website(
        &self,
        zapper: zuse_protocol::zappers::Zapper,
        args: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        use crate::website::{Prompt, Site};
        use zuse_protocol::zappers::ZapperStatus;
        let denied = || RpcError::Failed("Private website request unavailable".into());
        let prompt: Prompt = serde_json::from_value(args).map_err(|_| denied())?;
        let store = self.zappers.as_ref().ok_or_else(denied)?;
        let chat = &zapper.coordinator_chat_id;
        let turn = self.sessions.website_turn(chat).ok_or_else(denied)?;
        let (owner, session, _) = self
            .account
            .as_ref()
            .and_then(|a| a.website_session())
            .ok_or_else(denied)?;
        if prompt.zapper_id != zapper.id {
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
            zapper_id: prompt.zapper_id,
            name: zapper.config.name.clone(),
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
                    && site.store.get(&site.zapper_id).is_ok_and(|z| {
                        z.status == ZapperStatus::Active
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

    pub(super) async fn zapper_command(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let rpc = self.clone();
        let (result, introduction) =
            super::blocking_zappers(move || rpc.zapper_command_blocking(params)).await?;
        self.admit_introduction(introduction).await?;
        RpcReply::value(&result)
    }

    /// The command itself. It takes the Zappers locks and may wait on the
    /// Drive, so it never runs on a runtime worker.
    fn zapper_command_blocking(
        &self,
        mut params: serde_json::Value,
    ) -> Result<(serde_json::Value, Option<Introduction>), RpcError> {
        let initialize = params["cloudInitialize"] == true;
        if let Some(object) = params.as_object_mut() {
            object.remove("cloudInitialize");
        }
        let actor = params["_zapperActor"].as_str().map(str::to_owned);
        let worker = params["_zapperWorkerChatId"].as_str().map(str::to_owned);
        let introduce = actor.is_none() && worker.is_none() && params["introduce"] == true;
        let mut command =
            zuse_protocol::zappers::parse_command(params).map_err(RpcError::BadParams)?;
        let introduce = introduce && matches!(command.action, ZapperAction::Create { .. });
        let zappers = self
            .zappers
            .as_ref()
            .ok_or_else(|| RpcError::Capability("zappers.v1".into()))?;
        let failed = |e: anyhow::Error| RpcError::Failed(e.to_string());
        let from_coordinator = actor.is_some() && worker.is_none();
        if let Some(worker) = worker {
            let issue_id = match &command.action {
                ZapperAction::CommentIssue { issue_id, .. }
                | ZapperAction::LinkIssuePullRequest { issue_id, .. } => issue_id,
                _ => return Err(RpcError::Capability("worker.issue_scope".into())),
            };
            let zapper = zappers.get(&command.zapper_id).map_err(failed)?;
            if !zapper.workers.iter().any(|w| w.chat_id == worker)
                || !zapper
                    .issues
                    .iter()
                    .any(|i| i.id == *issue_id && i.threads.contains(&worker))
            {
                return Err(RpcError::Capability("worker.issue_scope".into()));
            }
        }

        if let Some(result) = zappers.receipt(&command).map_err(failed)? {
            let introduction = self.repair_zapper_conversation(&command.command_id, introduce)?;
            let result = serde_json::to_value(&result).map_err(|e| failed(e.into()))?;
            return Ok((result, introduction));
        }
        let input = serde_json::to_string(&command).map_err(|e| failed(e.into()))?;
        if let ZapperAction::Create { config } = &mut command.action {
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
            ZapperAction::Create { config } | ZapperAction::Configure { config } => {
                // A cloud Zapper works in its computer's checkout. The app
                // names it by cloud project, not by this computer's spaces,
                // so it sends none; the computer fills them in.
                if config.repositories.is_empty() && self.on_cloud_computer(zappers) {
                    config.repositories = self.computer_repositories()?;
                }
                for repository in &mut config.repositories {
                    if repository.device_id.is_empty() {
                        repository.device_id = self.doc_host.device_id().to_owned();
                    }
                }
            }
            ZapperAction::Delegate { model, .. } => claude_model(model, None)?,
            _ => {}
        }
        if let ZapperAction::Create { config } | ZapperAction::Configure { config } =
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
        if let ZapperAction::AdoptWorker { worker } = &command.action {
            let chat = self
                .workspace
                .chat(&worker.chat_id)
                .map_err(|e| RpcError::Failed(e.to_string()))?
                .ok_or_else(|| RpcError::BadParams("worker conversation does not exist".into()))?;
            if chat.device_id != worker.device_id
                || chat.space_id.as_deref() != Some(&worker.space_id)
                || chat.parent_chat_id.is_some()
                || zappers.coordinator(&chat.id).map_err(failed)?.is_some()
            {
                return Err(RpcError::BadParams(
                    "worker must be an ordinary conversation in the selected repository".into(),
                ));
            }
        }
        if let ZapperAction::Delegate {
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
            if !zuse_protocol::zappers::worker_chat_id_for(&worker.chat_id, &command.command_id)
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
        let old = zappers.get(&command.zapper_id).ok();
        if matches!(
            command.action,
            ZapperAction::FreshConversation | ZapperAction::Delete
        ) && old
            .as_ref()
            .is_some_and(|z| self.sessions.turn_in_flight(&z.coordinator_chat_id))
        {
            return Err(RpcError::Failed(
                "stop the active coordinator turn first".into(),
            ));
        }
        let result = zappers
            .command_received(
                &input,
                command.clone(),
                actor.as_deref(),
                from_coordinator,
                |zapper, model| {
                    let chat = self.workspace.chat(&zapper.coordinator_chat_id)?;
                    anyhow::ensure!(
                        chat.as_ref()
                            .is_none_or(|chat| chat.device_id == zapper.config.home_device_id),
                        "Move the coordinator chat back to its Zapper home before configuring it"
                    );
                    let baseline = chat.and_then(|chat| chat.config);
                    claude_model(model, baseline.as_ref())?;
                    Ok(baseline)
                },
            )
            .map_err(failed)?;
        match (&command.action, &old) {
            // A deleted captain leaves no stored attention behind.
            (ZapperAction::Delete, Some(old)) => {
                self.workspace
                    .delete_attention(&zuse_protocol::AttentionTarget::zapper(old));
            }
            // The owner writing to a thread directly is a human message.
            (
                ZapperAction::MessageWorker {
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
        let introduction = self.repair_zapper_conversation(&command.command_id, introduce)?;
        let result = serde_json::to_value(&result).map_err(|e| failed(e.into()))?;
        Ok((result, introduction))
    }
    fn repair_zapper_conversation(
        &self,
        id: &str,
        introduce: bool,
    ) -> Result<Option<Introduction>, RpcError> {
        let zappers = self
            .zappers
            .as_ref()
            .ok_or_else(|| RpcError::Capability("zappers.v1".into()))?;
        let mut introduction = None;
        zappers
            .repair_receipt(id, |zapper, apply_model, expected| {
                let chat = &zapper.coordinator_chat_id;
                let device = &zapper.config.home_device_id;
                let initial = crate::zappers::Zappers::coordinator_config(zapper, &self.workspace)?;
                self.workspace.create_chat_with_parent(
                    chat,
                    None,
                    Some(device),
                    Some(initial.clone()),
                    Some(
                        zappers
                            .workspace(&zapper.id)?
                            .to_string_lossy()
                            .into_owned(),
                    ),
                    None,
                )?;
                self.workspace.rename_chat(chat, &zapper.config.name)?;
                let current = self.workspace.chat(chat)?.and_then(|chat| chat.config);
                let mut config = current.clone().unwrap_or(initial);
                if apply_model
                    && expected.is_none_or(|previous| {
                        previous.harness == config.harness
                            && previous.model == config.model
                            && previous.model_options == config.model_options
                    })
                {
                    let model = &zapper.config.coordinator_model;
                    config.harness = serde_json::from_value(serde_json::json!(model.harness))?;
                    config.model = model.model.clone();
                    config.model_options = model.model_options.clone().unwrap_or_default();
                }
                config.sandbox = zuse_protocol::SandboxLevel::Auto;
                config.plan = false;
                if current.as_ref() != Some(&config) {
                    anyhow::ensure!(
                        self.workspace
                            .compare_set_chat_config(chat, device, &current, &config)?,
                        "Coordinator chat configuration changed; retry the command"
                    );
                }
                if introduce && zapper.previous_coordinator_chats.is_empty() {
                    introduction = self.introduce_zapper(zappers, zapper)?;
                }
                Ok(())
            })
            .map_err(|error| RpcError::Failed(error.to_string()))?;
        Ok(introduction)
    }

    /// A cloud computer starts the introduction itself, through the same
    /// durable admission as its mailbox, once the Zapper is stored.
    async fn admit_introduction(&self, introduction: Option<Introduction>) -> Result<(), RpcError> {
        if let Some((chat, entry)) = introduction {
            self.doc_host
                .admit_computer_command(&chat, entry)
                .await
                .map_err(|error| RpcError::Failed(error.to_string()))?;
        }
        Ok(())
    }

    /// A cloud computer: it hosts its thread's chats and imports nothing
    /// from a person's own agents.
    fn on_cloud_computer(&self, zappers: &crate::zappers::Zappers) -> bool {
        !self.doc_host.native_provider_import_allowed() && zappers.hosted_thread().is_some()
    }

    /// The projects on this computer. On a cloud computer that is its
    /// checkout (`cloud-project:<workspace>`).
    /// Read from the registry itself: the spaces watch is published after
    /// the write, so a space registered a moment ago may not be in it yet.
    fn computer_repositories(
        &self,
    ) -> Result<Vec<zuse_protocol::zappers::ZapperRepository>, RpcError> {
        let device = self.doc_host.device_id();
        Ok(self
            .workspace
            .read_spaces()
            .map_err(|e| RpcError::Failed(e.to_string()))?
            .into_iter()
            .filter(|space| space.device_id == device)
            .map(|space| zuse_protocol::zappers::ZapperRepository {
                device_id: space.device_id,
                space_id: space.id,
            })
            .collect())
    }
}

impl EngineRpc {
    /// Queue the new Zapper's own first turn. Creation may retry: the saved
    /// text and the command id keep it one message, and an owner who already
    /// wrote keeps the floor. A cloud computer runs only admitted commands:
    /// there this returns the turn for [`DocHost::admit_computer_command`].
    ///
    /// [`DocHost::admit_computer_command`]: crate::doc_host::DocHost::admit_computer_command
    fn introduce_zapper(
        &self,
        zappers: &crate::zappers::Zappers,
        zapper: &zuse_protocol::zappers::Zapper,
    ) -> anyhow::Result<Option<(String, zuse_doc::SessionCommandEntry)>> {
        let chat = &zapper.coordinator_chat_id;
        if !self.doc_host.open(chat)?.doc().read_entries()?.is_empty() {
            return Ok(None);
        }
        let owner = self
            .account
            .as_ref()
            .and_then(|account| account.status().user)
            .and_then(|user| user.name);
        let projects: Vec<String> = zapper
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
        let text = zappers.introduction(zapper, owner.as_deref(), &projects)?;
        let id = zuse_protocol::presentation::zapper_message::introduction_id(chat);
        zappers.record_turn_summary(&id, "Introduction")?;
        let notice = zuse_protocol::presentation::zapper_message::activity(zapper, &text);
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
                    crate::zappers::turn_issuer(&zapper.id),
                ),
            )));
        }
        self.doc_host
            .queue_identified_command(chat, payload, vec![], id)?;
        Ok(None)
    }
}

/// The Zapper computer's launch, carrying the Zapper itself: the server
/// seals the command and the computer creates the Zapper when it starts.
/// `command` becomes that sealed command, so the request sent to the computer
/// once it is up is the same one and returns the same Zapper.
/// The computer `cloud.create` made for a new Zapper: its id and row.
fn created_zapper_computer(
    reply: &serde_json::Value,
) -> Result<(String, serde_json::Value), RpcError> {
    let row = zuse_protocol::zappers::created_computer(reply).ok_or_else(|| {
        RpcError::Failed("The cloud computer for this Zapper didn't start. Try again.".into())
    })?;
    Ok((
        row["workspaceId"].as_str().unwrap_or_default().to_owned(),
        row.clone(),
    ))
}

fn cloud_create_request(
    command: &mut serde_json::Value,
    mut create: serde_json::Value,
) -> Result<serde_json::Value, RpcError> {
    let mut sealed =
        zuse_protocol::zappers::parse_command(command.clone()).map_err(RpcError::Failed)?;
    if sealed.zapper_id.is_empty()
        || !matches!(sealed.action, ZapperAction::Create { .. })
        || !create.is_object()
    {
        return Err(RpcError::Failed(
            "A cloud computer is only created for a new Zapper.".into(),
        ));
    }
    let agent = match create["agent"].as_str() {
        Some("claude") => HarnessId::ClaudeCode,
        _ => serde_json::from_value(create["agent"].clone())
            .map_err(|_| RpcError::Failed("Choose an agent for this Zapper".into()))?,
    };
    let model = create["model"]
        .as_str()
        .filter(|model| !model.is_empty())
        .ok_or_else(|| RpcError::Failed("Choose a model for this Zapper".into()))?
        .to_owned();
    let options = create["modelOptions"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    if let ZapperAction::Create { config } = &mut sealed.action {
        config.coordinator_model =
            zuse_protocol::zappers::ZapperModel::for_launch(agent, &model, &options);
    }
    // One computer per Zapper, created once: retries carry the same command.
    sealed.command_id = format!("zapper-launch-{}", sealed.zapper_id);
    sealed.expected_revision = None;
    let sealed = serde_json::to_value(&sealed).map_err(|e| RpcError::Failed(e.to_string()))?;
    if let (Some(target), Some(fields)) = (command.as_object_mut(), sealed.as_object()) {
        for (key, value) in fields {
            target.insert(key.clone(), value.clone());
        }
        target.remove("expectedRevision");
    }
    create["purpose"] = serde_json::json!(zuse_protocol::zappers::COMPUTER_PURPOSE);
    create[zuse_protocol::zappers::LAUNCH_FIELD] = sealed;
    create["firstMessage"] = serde_json::Value::Null;
    create["sizeId"] = serde_json::Value::Null;
    create["forkSource"] = serde_json::Value::Null;
    create["attachments"] = serde_json::json!([]);
    create["pendingAttachments"] = serde_json::json!([]);
    create["idempotencyKey"] = serde_json::json!(zuse_protocol::zappers::computer_key(
        create[zuse_protocol::zappers::LAUNCH_FIELD]["zapperId"]
            .as_str()
            .unwrap_or_default()
    ));
    Ok(create)
}

fn claude_model(
    model: &mut zuse_protocol::zappers::ZapperModel,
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
    use zuse_protocol::zappers::*;

    #[test]
    fn cloud_creation_has_one_computer_and_no_chat_turn_or_size_override() {
        let command = serde_json::to_value(crate::zappers::tests::command(
            "captain",
            "attempt-one",
            ZapperAction::Create {
                config: crate::zappers::tests::config(),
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
        assert_eq!(first["purpose"], "zapper");
        assert_eq!(first["idempotencyKey"], "zapper:captain");
        assert!(first["firstMessage"].is_null());
        assert!(first["sizeId"].is_null());
        assert!(first["forkSource"].is_null());
        assert_eq!(first["attachments"], serde_json::json!([]));
        // The launch carries the Zapper, coordinated on the launch's model
        // (a native GPT model runs on Zuse's own harness, paid by Codex).
        let sealed = &first[LAUNCH_FIELD];
        assert_eq!(sealed["commandId"], "zapper-launch-captain");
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
        let command = crate::zappers::tests::command(
            "cloud",
            "create-cloud",
            ZapperAction::Create {
                config: crate::zappers::tests::config(),
            },
        );
        let mut params = serde_json::to_value(command).unwrap();
        params["cloudInitialize"] = true.into();
        // A local engine cannot accept the guest-only initialization marker.
        assert!(
            service
                .handle(zuse_protocol::control::ZAPPER_COMMAND, params.clone())
                .await
                .is_err()
        );
        core.doc_host.disable_native_provider_import();
        core.set_hosted_thread("coordinator-computer");
        for _ in 0..2 {
            service
                .handle(zuse_protocol::control::ZAPPER_COMMAND, params.clone())
                .await
                .unwrap();
        }
        let zapper = core.zappers.get("cloud").unwrap();
        assert_eq!(zapper.config.home_device_id, core.device_id);
        assert_eq!(zapper.config.worker_device_id, core.device_id);
        assert!(
            zapper
                .config
                .repositories
                .iter()
                .all(|r| r.device_id == core.device_id)
        );
        assert_eq!(core.zappers.list().unwrap().len(), 1);
    }

    /// A cloud Zapper works in its computer's checkout: created, launched or
    /// configured with no repositories, it names the computer's project.
    #[tokio::test]
    async fn a_cloud_zapper_works_in_its_computers_checkout() {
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
        let checkout = vec![zuse_protocol::zappers::ZapperRepository {
            device_id: core.device_id.clone(),
            space_id: "cloud-project:computer".into(),
        }];
        let service = core.rpc_service();
        let mut config = crate::zappers::tests::config();
        config.home_device_id = core.device_id.clone();
        config.worker_device_id = core.device_id.clone();
        config.repositories.clear();
        let create = crate::zappers::tests::command(
            "seo",
            "create-seo",
            ZapperAction::Create {
                config: config.clone(),
            },
        );
        service
            .handle(
                zuse_protocol::control::ZAPPER_COMMAND,
                serde_json::to_value(create).unwrap(),
            )
            .await
            .unwrap();
        let zapper = core.zappers.get("seo").unwrap();
        assert_eq!(zapper.config.repositories, checkout);
        let mut configure = crate::zappers::tests::command(
            "seo",
            "configure-seo",
            ZapperAction::Configure { config },
        );
        configure.expected_revision = Some(zapper.revision);
        service
            .handle(
                zuse_protocol::control::ZAPPER_COMMAND,
                serde_json::to_value(configure).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            core.zappers.get("seo").unwrap().config.repositories,
            checkout
        );
    }

    #[tokio::test]
    async fn a_new_zapper_opens_its_own_conversation_once() {
        use zuse_protocol::presentation::zapper_message;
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
            let mut config = crate::zappers::tests::config();
            config.home_device_id = core.device_id.clone();
            config.worker_device_id = core.device_id.clone();
            config.repositories.clear();
            config.name = format!("{id} agent");
            config.purpose = purpose.into();
            let command = crate::zappers::tests::command(id, id, ZapperAction::Create { config });
            let mut params = serde_json::to_value(command).unwrap();
            if introduce {
                params["introduce"] = true.into();
            }
            params
        };
        let opening_runs = |id: &str| {
            let chat = core.zappers.get(id).unwrap().coordinator_chat_id;
            let opening = zapper_message::introduction_id(&chat);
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
            "ZapperCommand",
            create("content", "Plan posts", false),
        )
        .await;
        assert!(opening_runs("content").is_empty());
        core.zappers
            .command(crate::zappers::tests::command(
                "content",
                "learned",
                ZapperAction::WriteFile {
                    path: "USER.md".into(),
                    expected_version: 1,
                    content: "Prefers short drafts.".into(),
                },
            ))
            .unwrap();

        let params = create("seo", "", true);
        value(&service, "ZapperCommand", params.clone()).await;
        value(&service, "ZapperCommand", params).await;
        let runs = opening_runs("seo");
        assert_eq!(runs.len(), 1, "a retried creation sends one opening");
        let bot = core.zappers.get("seo").unwrap();
        let (_, text) = zapper_message::parse(&runs[0].prompt).unwrap();
        for known in ["content agent", "Plan posts", "Prefers short drafts."] {
            assert!(text.contains(known), "{known}");
        }

        // The queued run may already have been prepared; start from nothing.
        core.zappers
            .forget_coordinator_turn(&bot.coordinator_chat_id)
            .unwrap();
        let prompt = |message: &str| {
            let mut request: zuse_protocol::RunRequest = serde_json::from_value(
                serde_json::json!({"prompt":message, "cwd":"/tmp","sandbox":"workspace-write"}),
            )
            .unwrap();
            core.zappers
                .prepare_request(&bot.coordinator_chat_id, HarnessId::Codex, &mut request)
                .unwrap();
            request.prompt
        };
        let first = prompt(&runs[0].prompt);
        assert!(first.contains("## New conversation") && first.contains("You are seo agent"));
        assert!(!first.contains("Automated update"));
        // The same words later, or any other update, carry no such standing.
        assert!(prompt(&runs[0].prompt).contains("Automated update"));
        let wake = zapper_message::activity(&bot, "Build passed");
        assert!(prompt(&wake).contains("Automated update"));

        // It records the responsibility the owner settles on, once.
        let write = |id: &str, version: u32| {
            core.zappers.command_as(
                crate::zappers::tests::command(
                    "seo",
                    id,
                    ZapperAction::WriteFile {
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
            core.zappers.get("seo").unwrap().config.purpose,
            "Grow organic signups."
        );
        assert!(write("rewrite", 2).is_err());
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
        let mut config = crate::zappers::tests::config();
        config.home_device_id = core.device_id.clone();
        config.worker_device_id = core.device_id.clone();
        config.repositories.clear();
        let create =
            crate::zappers::tests::command("release", "create", ZapperAction::Create { config });
        value(
            &service,
            "ZapperCommand",
            serde_json::to_value(create).unwrap(),
        )
        .await;
        let before = core.zappers.get("release").unwrap();
        let chat = &before.coordinator_chat_id;
        let mut updated = before.config.clone();
        updated.coordinator_model.model = Some("new-model".into());
        let configure = crate::zappers::tests::command(
            "release",
            "configure",
            ZapperAction::Configure { config: updated },
        );
        assert!(core.workspace.set_chat_host(chat, "other").unwrap());
        assert!(
            service
                .handle("ZapperCommand", serde_json::to_value(&configure).unwrap())
                .await
                .is_err()
        );
        assert!(core.zappers.receipt(&configure).unwrap().is_none());
        assert_eq!(
            core.zappers.get("release").unwrap().revision,
            before.revision
        );
        assert!(core.workspace.set_chat_host(chat, &core.device_id).unwrap());
        value(
            &service,
            "ZapperCommand",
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
        value(&service, "ZapperCommand", serde_json::json!({"commandId":"create","zapperId":"release","expectedRevision":null,"action":{"type":"create","config":{"name":"Release","purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[{"deviceId":"","spaceId":"repo"}],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}})).await;
        value(&service, "ZapperCommand", serde_json::json!({"commandId":"adopt","zapperId":"release","expectedRevision":null,"action":{"type":"adoptWorker","worker":{"chatId":"worker","deviceId":core.device_id,"spaceId":"repo","objective":"Work","followups":0}}})).await;
        for id in ["linked", "unlinked"] {
            value(&service,"ZapperCommand",serde_json::json!({"commandId":format!("create-{id}"),"zapperId":"release","expectedRevision":null,"action":{"type":"createIssue","issueId":id,"details":{"title":"Work","description":"","dueDate":null}}})).await;
        }
        value(&service,"ZapperCommand",serde_json::json!({"commandId":"link","zapperId":"release","expectedRevision":null,"action":{"type":"linkIssueThread","issueId":"linked","chatId":"worker"}})).await;
        let worker_command = |id: &str, issue: &str| serde_json::json!({"commandId":id,"zapperId":"release","expectedRevision":null,"_zapperActor":"worker","_zapperWorkerChatId":"worker","action":{"type":"commentIssue","issueId":issue,"text":"Tests passed"}});
        value(
            &service,
            "ZapperCommand",
            worker_command("report", "linked"),
        )
        .await;
        assert!(
            service
                .handle("ZapperCommand", worker_command("foreign", "unlinked"))
                .await
                .is_err()
        );
        let mut forbidden = worker_command("close", "linked");
        forbidden["action"] = serde_json::json!({"type":"editIssue","issueId":"linked","details":{"title":"Closed","description":"","status":"done","dueDate":null}});
        assert!(service.handle("ZapperCommand", forbidden).await.is_err());
        let zapper = core.zappers.get("release").unwrap();
        assert_eq!(
            zapper.issues[0].activity.last().unwrap().actor.as_deref(),
            Some("worker")
        );
        assert_eq!(zapper.issues[1].activity.len(), 1);
        // Simulate a crash after the Zapper receipt commits but before the
        // registry chat configuration is applied by RPC.
        let mut wanted = core.zappers.get("release").unwrap().config;
        wanted.coordinator_model.model = Some("repaired-model".into());
        let configure = ZapperCommand {
            command_id: "interrupted-configure".into(),
            zapper_id: "release".into(),
            expected_revision: None,
            action: ZapperAction::Configure { config: wanted },
        };
        core.zappers.command(configure.clone()).unwrap();
        value(&service,"ZapperCommand",serde_json::json!({"commandId":"after-configure","zapperId":"release","expectedRevision":null,"action":{"type":"createIssue","issueId":"another","details":{"title":"Another","description":"","dueDate":null}}})).await;
        let reply = value(
            &service,
            "ZapperCommand",
            serde_json::to_value(&configure).unwrap(),
        )
        .await;
        assert_eq!(
            reply["config"]["coordinatorModel"]["model"],
            "repaired-model"
        );
        let coordinator = core.zappers.get("release").unwrap().coordinator_chat_id;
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
            "ZapperCommand",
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
        let mut renamed = core.zappers.get("release").unwrap().config;
        renamed.name = "Renamed".into();
        let rename = ZapperCommand {
            command_id: "rename-only".into(),
            zapper_id: "release".into(),
            expected_revision: None,
            action: ZapperAction::Configure { config: renamed },
        };
        core.zappers.command(rename.clone()).unwrap();
        value(
            &service,
            "ZapperCommand",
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
        let fresh = ZapperCommand {
            command_id: "fresh-after-crash".into(),
            zapper_id: "release".into(),
            expected_revision: None,
            action: ZapperAction::FreshConversation,
        };
        let next = core
            .zappers
            .command(fresh.clone())
            .unwrap()
            .unwrap()
            .coordinator_chat_id;
        value(
            &service,
            "ZapperCommand",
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
        let created = value(&service, "ZotCommand", serde_json::json!({"commandId":"create","zotId":"release","expectedRevision":null,"action":{"type":"create","config":{"name":"Release","purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[{"deviceId":core.device_id,"spaceId":"repo"}],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}})).await;
        assert_eq!(created["coordinatorChatId"], "zapper-release-0");
        value(&service, "ZotCommand", serde_json::json!({"commandId":"adopt","zotId":"release","expectedRevision":null,"action":{"type":"adoptWorker","worker":{"chatId":"worker","deviceId":core.device_id,"spaceId":"repo","objective":"Work","followups":0}}})).await;
        value(&service, "ZotCommand", serde_json::json!({"commandId":"issue","zotId":"release","expectedRevision":null,"action":{"type":"createIssue","issueId":"linked","details":{"title":"Work","description":"","dueDate":null}}})).await;
        value(&service, "ZotCommand", serde_json::json!({"commandId":"link","zotId":"release","expectedRevision":null,"action":{"type":"linkIssueThread","issueId":"linked","chatId":"worker"}})).await;
        // A worker's report as an older peer engine forwards it.
        value(&service, "ZotCommand", serde_json::json!({"commandId":"report","zotId":"release","expectedRevision":null,"_zotActor":"worker","_zotWorkerChatId":"worker","action":{"type":"commentIssue","issueId":"linked","text":"Tests passed"}})).await;
        let zapper = core.zappers.get("release").unwrap();
        assert_eq!(
            zapper.issues[0].activity.last().unwrap().actor.as_deref(),
            Some("worker")
        );
        // Old names read the same data, in the shape older clients parse.
        let files = value(&service, "ZotFiles", serde_json::json!({"zotId":"release"})).await;
        assert!(!files.as_array().unwrap().is_empty());
        let events = value(
            &service,
            "ZotEvents",
            serde_json::json!({"zotId":"release"}),
        )
        .await;
        let current = value(
            &service,
            "ZapperEvents",
            serde_json::json!({"zapperId":"release"}),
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
            assert_eq!(old["zotId"], "release");
            assert!(old.get("zapperId").is_none());
            assert_eq!(new["zapperId"], "release");
        }
        let board = value(
            &service,
            "ZotIssue",
            serde_json::json!({"zotId":"release","issueId":"ZAP-1"}),
        )
        .await;
        assert_eq!(board["id"], "linked");
        // Control calls from tools started before the rename.
        let token = std::fs::read_to_string(store_root.join("zappers/control-token")).unwrap();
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
                .contains(&"zots.v1".into())
        );
        let via_call = value(
            &service,
            zuse_protocol::control::CALL,
            serde_json::json!({"token":token,"method":"ZotFiles","params":{"zotId":"release"}}),
        )
        .await;
        assert_eq!(via_call, files);
        core.shutdown().await;
    }

    /// What a Zapper reaches with its own turn's credential, through the gate
    /// its tools use.
    #[tokio::test]
    async fn a_zapper_acts_as_itself_on_its_automations_and_channel() {
        use zuse_protocol::{
            automation,
            control::{CALL, ZAPPER_AUTOMATIONS, ZAPPER_SLACK},
            slack::ZapperSlackRequest,
        };
        #[derive(Default, Clone)]
        struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<ZapperSlackRequest>>>);
        impl crate::zappers::RemoteSlack for Recorder {
            fn call(
                &self,
                _: &Zapper,
                request: ZapperSlackRequest,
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
            value(&service, "ZapperCommand", serde_json::json!({"commandId":format!("create-{id}"),"zapperId":id,"expectedRevision":null,"action":{"type":"create","config":{"name":id,"purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}})).await;
        }
        // Not linked to a channel on this computer: an answer, not an error.
        let zapper = core.zappers.get("release").unwrap();
        let unlinked = core
            .zappers
            .slack_call(
                &zapper,
                zuse_protocol::slack::ZapperSlackAction::Read {
                    channel: None,
                    since: None,
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(unlinked["linked"], false);
        let slack = Recorder::default();
        core.zappers.set_slack(std::sync::Arc::new(slack.clone()));

        let token = core.zappers.grant(&zapper.coordinator_chat_id);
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
        let list = serde_json::json!({"zapperId":"release","action":"list"});
        // The credential is only good during its turn.
        assert!(ask(ZAPPER_AUTOMATIONS, list.clone()).await.is_err());
        core.zappers
            .deliver_automation("release", "zapper:release", "automation-one", "Look")
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), running.recv())
            .await
            .unwrap()
            .unwrap();

        assert_eq!(
            ask(ZAPPER_AUTOMATIONS, list).await.unwrap(),
            serde_json::json!([])
        );
        let made = ask(ZAPPER_AUTOMATIONS, serde_json::json!({"zapperId":"release","action":"save","automation":{"name":"Morning","prompt":"Look","enabled":true,"triggers":[{"_tag":"schedule","cron":"0 9 * * *","timezone":"UTC"}]}})).await.unwrap();
        // Zappers run with full access: what one creates is on.
        assert_eq!(made["config"]["enabled"], true);
        // `needsApproval` is left out when false.
        assert_ne!(made["needsApproval"], true);
        // Once off, only the owner turns it back on.
        let made = ask(ZAPPER_AUTOMATIONS, serde_json::json!({"zapperId":"release","action":"setEnabled","id":made["id"],"expectedRevision":made["revision"],"enabled":false})).await.unwrap();
        assert_eq!(made["config"]["enabled"], false);
        let on = serde_json::json!({"zapperId":"release","action":"setEnabled","id":made["id"],"expectedRevision":made["revision"],"enabled":true});
        assert!(ask(ZAPPER_AUTOMATIONS, on.clone()).await.is_err());
        // Nor by going round its own method, or for another Zapper.
        let mut config = made["config"].clone();
        config["enabled"] = true.into();
        assert!(ask(automation::SAVE, serde_json::json!({"zapperId":"release","id":made["id"],"expectedRevision":made["revision"],"config":config})).await.is_err());
        assert!(
            ask(
                ZAPPER_AUTOMATIONS,
                serde_json::json!({"zapperId":"other","action":"list"})
            )
            .await
            .is_err()
        );
        // The owner can.
        assert_eq!(
            value(&service, ZAPPER_AUTOMATIONS, on).await["config"]["enabled"],
            true
        );

        // An automation woke it, so what it posts is nobody's request.
        ask(
            ZAPPER_SLACK,
            serde_json::json!({"zapperId":"release","action":"post","text":"hi","unprompted":false}),
        )
        .await
        .unwrap();
        let posts = slack.0.lock().unwrap().clone();
        assert_eq!(posts.len(), 1);
        assert!(posts[0].unprompted && !posts[0].message_id.is_empty());
        let _ = core.sessions.interrupt(&zapper.coordinator_chat_id).await;
        core.shutdown().await;
    }

    #[tokio::test]
    async fn issue_lists_and_pending_events_are_opt_in_for_old_callers() {
        use zuse_protocol::control::{ZAPPER_EVENTS, ZAPPER_ISSUE};
        let dir = tempfile::tempdir().unwrap();
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(dir.path()).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let service = core.rpc_service();
        value(&service, "ZapperCommand", serde_json::json!({"commandId":"create","zapperId":"release","expectedRevision":null,"action":{"type":"create","config":{"name":"Release","purpose":"Coordinate","homeDeviceId":core.device_id,"repositories":[],"coordinatorModel":{"harness":"mock","model":null},"workerDeviceId":core.device_id,"maxConcurrentWorkers":1,"maxFollowups":3}}})).await;
        for (id, status) in [("open", "todo"), ("shipped", "done")] {
            value(&service,"ZapperCommand",serde_json::json!({"commandId":format!("create-{id}"),"zapperId":"release","expectedRevision":null,"action":{"type":"createIssue","issueId":id,"details":{"title":id,"description":"x".repeat(3000),"status":status,"dueDate":null}}})).await;
        }
        for id in ["handled", "new"] {
            core.zappers
                .record_event(&ZapperEvent {
                    id: id.into(),
                    zapper_id: "release".into(),
                    worker_chat_id: "w".into(),
                    kind: "settled".into(),
                    summary: "Status: done".into(),
                    acknowledged: false,
                })
                .unwrap();
        }
        core.zappers
            .acknowledge("release", &["handled".into()])
            .unwrap();

        // Callers from before the flags read what they always did.
        let board = value(
            &service,
            ZAPPER_ISSUE,
            serde_json::json!({"zapperId":"release"}),
        )
        .await;
        assert!(board["config"].is_object());
        assert_eq!(board["issues"].as_array().unwrap().len(), 2);
        let all = value(
            &service,
            ZAPPER_EVENTS,
            serde_json::json!({"zapperId":"release"}),
        )
        .await;
        assert_eq!(all.as_array().unwrap().len(), 2);

        let list = value(
            &service,
            ZAPPER_ISSUE,
            serde_json::json!({"zapperId":"release","list":true}),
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
            ZAPPER_ISSUE,
            serde_json::json!({"zapperId":"release","list":true,"closed":true}),
        )
        .await;
        assert_eq!(with_closed["issues"].as_array().unwrap().len(), 2);
        let one = value(
            &service,
            ZAPPER_ISSUE,
            serde_json::json!({"zapperId":"release","issueId":"ZAP-2","list":true}),
        )
        .await;
        assert_eq!(one["details"]["description"].as_str().unwrap().len(), 3000);

        let pending = value(
            &service,
            ZAPPER_EVENTS,
            serde_json::json!({"zapperId":"release","pending":true}),
        )
        .await;
        let pending = pending.as_array().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0]["id"], "new");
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
