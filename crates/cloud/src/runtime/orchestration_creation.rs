//! Fresh cloud threads inherit their source project and execution policy.
//! Creation still owns billing, authorization, image readiness and idempotency.
use super::*;
use crate::access::Access;
use zuse_protocol::{
    ChatConfig, HarnessId, SandboxLevel,
    cloud::CloudWorkspaceCreateRequest,
    thread_launch::{ThreadModels, UNREAD, Undecided},
};

pub(super) struct SourceFence<'a> {
    pub snapshot: &'a Value,
    pub session: &'a str,
    pub config: &'a ChatConfig,
    pub credential: &'a str,
    pub policy: &'a task_commands::Policy,
    pub sharing_policy: Option<crate::access::ChatRevision>,
    /// The Intern the new computer runs a thread for. Stamped into the
    /// computer's row when it is created, so it is never listed as a chat.
    pub intern_thread: Option<&'a zuse_protocol::cloud_orchestration::InternThread>,
    /// Identifies the request as it was asked; see [`ThreadRequest`].
    pub request_digest: String,
}

/// A thread as the computer asked for it.
pub(crate) struct ThreadRequest<'a> {
    pub request_id: &'a str,
    pub prompt: &'a str,
    pub branch: Option<String>,
    pub intern_thread: Option<&'a zuse_protocol::cloud_orchestration::InternThread>,
    /// The Intern's choice. Software from before 2026-12-24 sends none and
    /// the thread runs on what the coordinator itself runs on, unchecked
    /// against any list: its own turns run on it now. Once no computer runs
    /// that software, a thread without a named model can be refused instead.
    pub model: Option<&'a zuse_protocol::interns::InternModel>,
    pub reasoning: Option<zuse_protocol::ReasoningLevel>,
}

impl ThreadRequest<'_> {
    /// Whether the Intern chose anything, so the lists decide.
    pub fn chooses(&self) -> bool {
        self.model.is_some() || self.reasoning.is_some()
    }
}

/// What the thread launches on: the Intern's choice with the coordinator's
/// own values for what it left out, or the refusal
/// ([`zuse_protocol::thread_launch::choose`]). `usable` is `None` for a
/// request that chooses nothing.
fn launch_config(
    policy: &task_commands::Policy,
    source: &ChatConfig,
    request: &ThreadRequest<'_>,
    usable: Option<&ThreadModels>,
) -> Result<ChatConfig, ApiError> {
    let mut own = source.clone();
    if own.model.is_none() && policy.catalog.id == own.harness {
        own.model = Some(policy.initial_model.clone());
    }
    if request.model.is_none() && own.model.is_none() {
        return Err(ApiError::forbidden(
            "cloud_orchestration_source_config_missing",
        ));
    }
    let Some(usable) = usable else {
        return Ok(own);
    };
    zuse_protocol::thread_launch::choose(request.model, request.reasoning, &own, usable).map_err(
        |undecided| match undecided {
            Undecided::Refused(refusal) => ApiError::conflict(refusal.code()),
            Undecided::Unread => ApiError::unavailable(UNREAD),
        },
    )
}

fn thread_idempotency(row: &Value, request_id: &str) -> Result<String, ApiError> {
    Ok(format!(
        "agent-thread:{}",
        super::hash(&format!(
            "{}\n{}",
            required(row, "workspace_id")?,
            request_id
        ))
    ))
}

/// The computer to create: `launch` on the source's project, size and access.
fn inherited_request(
    row: &Value,
    launch: &ChatConfig,
    request_id: &str,
    prompt: &str,
    branch: Option<String>,
) -> Result<CloudWorkspaceCreateRequest, ApiError> {
    if launch.plan {
        return Err(ApiError::forbidden("cloud_orchestration_plan_mode"));
    }
    if request_id.is_empty()
        || request_id.len() > 200
        || prompt.trim().is_empty()
        || prompt.len() > 128 * 1024
    {
        return Err(ApiError::bad_request("cloud_orchestration_create_invalid"));
    }
    if config_permissions_unsupported(&row["request_config"]) {
        return Err(ApiError::conflict("runtime_permission_import_required"));
    }
    // A child cannot select another project, resource size or access mode.
    let model = launch
        .model
        .clone()
        .ok_or_else(|| ApiError::forbidden("cloud_orchestration_source_config_missing"))?;
    let agent = zuse_protocol::cloud_launch::Billing::of(launch.harness, &model)
        .and_then(task_commands::agents::payer_agent)
        .ok_or_else(|| ApiError::conflict("cloud_task_agent_not_installed"))?;
    let config = &row["request_config"];
    let idempotency = thread_idempotency(row, request_id)?;
    Ok(CloudWorkspaceCreateRequest {
        // The caller binds it; see `thread_connection_tx`.
        agent_connection_id: None,
        environment_revision: config["environmentRevision"].as_i64(),
        attachments: vec![],
        pending_attachments: vec![],
        project_id: required(row, "project_id")?.into(),
        provider_id: required(row, "provider")?.into(),
        provider_connection_id: config["providerConnectionId"].as_str().map(str::to_owned),
        base_ref: required(row, "base_ref")?.into(),
        agent: agent.into(),
        model,
        reasoning: launch.reasoning,
        model_options: launch.model_options.clone().into_iter().collect(),
        idempotency_key: idempotency.clone(),
        branch: Some(
            branch.unwrap_or_else(|| format!("zuse/agent-{}", &super::hash(&idempotency)[..12])),
        ),
        size_id: Some(
            config["computerSizeId"]
                .as_str()
                .unwrap_or("default")
                .into(),
        ),
        runtime_mode: Some(match launch.sandbox {
            SandboxLevel::DangerFullAccess => zuse_protocol::cloud::CloudRuntimeMode::FullAccess,
            SandboxLevel::Auto => zuse_protocol::cloud::CloudRuntimeMode::Auto,
            _ => zuse_protocol::cloud::CloudRuntimeMode::ApprovalRequired,
        }),
        permissions: None,
        secret_bindings: Some(
            serde_json::from_value(
                config
                    .get("workloadSecretBindings")
                    .cloned()
                    .unwrap_or_else(|| json!([])),
            )
            .map_err(|_| ApiError::conflict("cloud_orchestration_source_policy_invalid"))?,
        ),
        local_device_id: None,
        first_message: Some(prompt.into()),
        initial_message_delivery: Some(zuse_protocol::cloud_task_commands::MODE.into()),
        fork_source: None,
        purpose: None,
        intern: None,
    })
}

fn config_permissions_unsupported(config: &Value) -> bool {
    config.get("permissions").is_some_and(|value| {
        !value.is_null() && value.as_array().is_none_or(|rules| !rules.is_empty())
    })
}

impl RuntimeControl {
    /// The connection a thread launches with: the one its source
    /// conversation's own turns use for `agent`, else the account's own under
    /// the same access rules. None for credits.
    async fn thread_connection_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        agent: &str,
        model: &str,
    ) -> Result<Option<String>, ApiError> {
        if agent == "zuse" {
            return Ok(None);
        }
        let binding = self
            .thread_agent_connection_tx(tx, row, agent)
            .await?
            .ok_or_else(|| ApiError::conflict("agent_connection_required"))?;
        // This agent refuses a model its sign-in does not advertise, so the
        // thread's computer would start only to fail.
        if agent == "antigravity"
            && let Some(models) = crate::connections::advertised::read(
                &mut **tx,
                &binding.owner_id,
                &binding.connection_id,
                agent,
            )
            .await?
            && !models.iter().any(|offered| offered.id == model)
        {
            return Err(ApiError::conflict(
                zuse_protocol::cloud_launch::Refusal::ModelUnavailable.code(),
            ));
        }
        Ok(Some(binding.connection_id))
    }

    pub(super) async fn orchestration_creation_fence_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        fence: SourceFence<'_>,
    ) -> Result<(), ApiError> {
        let id = required(fence.snapshot, "workspace_id")?;
        let (source, _, _) = locked_workspace_with(tx, id, WorkspaceLock::Command).await?;
        mailbox::runtime_auth(
            &source,
            fence.credential,
            chrono::Utc::now().timestamp_millis(),
        )?;
        self.authorize_task_command_row(&source, access, true)?;
        if matches!(access.scope, crate::access::Scope::Organization { .. })
            && super::cloud_orchestration::orchestration_sender(&mut **tx, id, fence.session)
                .await?
                != access.actor.account_id
        {
            return Err(ApiError::conflict("cloud_orchestration_source_changed"));
        }
        if !crate::access::WorkspaceChat::from_row(&fence.snapshot)?.same_revision(&source)?
            || source["request_config"]["rustActorId"]
                != fence.snapshot["request_config"]["rustActorId"]
            || fence
                .sharing_policy
                .as_ref()
                .is_some_and(|policy| !policy.matches(&source))
        {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        for key in ["project_id", "provider", "base_ref"] {
            if source[key] != fence.snapshot[key] {
                return Err(ApiError::conflict("cloud_orchestration_source_changed"));
            }
        }
        for key in [
            "computerSizeId",
            "environmentRevision",
            "workloadSecretBindings",
            "permissions",
        ] {
            if source["request_config"][key] != fence.snapshot["request_config"][key] {
                return Err(ApiError::conflict("cloud_orchestration_source_changed"));
            }
        }
        let registered: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND thread_id=$3 AND state='active')")
            .bind(id).bind(fence.session).bind(required(&source,"chat_id")?).fetch_one(&mut **tx).await?;
        let saved: Option<ChatConfig> = self
            .task_session_saved_config_tx(tx, &source, fence.session)
            .await?
            .map(|saved| serde_json::from_value(saved.config))
            .transpose()
            .map_err(|_| ApiError::forbidden("cloud_orchestration_source_config_missing"))?;
        if !registered || saved.as_ref() != Some(fence.config) || fence.config.plan {
            return Err(ApiError::conflict("cloud_orchestration_source_changed"));
        }
        let (policy, _) = self.task_policy_tx(tx, &source).await?;
        if serde_json::to_value(policy).ok() != serde_json::to_value(fence.policy).ok() {
            return Err(ApiError::conflict("cloud_orchestration_source_changed"));
        }
        Ok(())
    }

    /// The request as the computer asked for it, before anything is derived
    /// from the coordinator: a retry is the same request even when the
    /// Intern's model or sign-in changed in between.
    fn thread_request_digest(
        &self,
        owner: &str,
        session: &str,
        request: &ThreadRequest<'_>,
    ) -> String {
        self.master.digest_api(
            &format!("agent-thread-request:{owner}"),
            &json!({
                "session": session,
                "prompt": request.prompt,
                "branch": request.branch,
                "model": request.model,
                "reasoning": request.reasoning,
            })
            .to_string(),
        )
    }

    /// The thread this very request already created. Looked up before its
    /// model or sign-in is decided, so a retry never fails on either.
    pub(crate) async fn orchestration_prior_thread(
        &self,
        owner: &str,
        row: &Value,
        session: &str,
        request: &ThreadRequest<'_>,
    ) -> Result<Option<Value>, ApiError> {
        let prior: Option<Value> = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE account_id=$1 AND idempotency_key=$2",
        )
        .bind(owner)
        .bind(thread_idempotency(row, request.request_id)?)
        .fetch_optional(&self.pool)
        .await?;
        let digest = self.thread_request_digest(owner, session, request);
        Ok(prior
            .filter(|prior| prior["request_config"]["rustCreateRequestDigest"] == digest)
            .map(creation::create_response))
    }

    /// What a thread started from `row`'s chat can run on now: a new
    /// computer's offers for this member (`launch`).
    pub(crate) async fn orchestration_thread_models(
        &self,
        row: &Value,
        launch: &crate::managed_bases::LaunchCatalogs,
    ) -> Result<ThreadModels, ApiError> {
        let mut tx = self.pool.begin().await?;
        let (policy, _) = self.task_policy_tx(&mut tx, row).await?;
        tx.commit().await?;
        let provider = required(row, "provider")?;
        let none = Default::default();
        let offers = launch.offers.get(provider).unwrap_or(&none);
        let mut unread = launch.unread.clone();
        if offers.offers.is_empty() {
            // No image to start from (one is being replaced): that says
            // nothing about any agent.
            unread = vec![
                HarnessId::Zuse,
                HarnessId::ClaudeCode,
                HarnessId::Codex,
                HarnessId::Grok,
                HarnessId::Antigravity,
            ];
        }
        Ok(ThreadModels {
            catalog: crate::managed_bases::offers::for_thread(
                offers,
                launch.catalogs.get(provider),
                policy.catalogs.values().chain([&policy.catalog]),
            ),
            unread,
        })
    }

    /// Decide everything a thread launches on, before any computer exists.
    async fn thread_launch_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        policy: &task_commands::Policy,
        source: &ChatConfig,
        session: &str,
        request: &ThreadRequest<'_>,
        usable: Option<&ThreadModels>,
    ) -> Result<CloudWorkspaceCreateRequest, ApiError> {
        if request.prompt.trim().is_empty() || request.prompt.len() > 128 * 1024 {
            return Err(ApiError::bad_request("cloud_orchestration_create_invalid"));
        }
        let launch = launch_config(policy, source, request, usable)?;
        let attributed_prompt = zuse_protocol::presentation::intern_threads::delegated_prompt(
            required(row, "workspace_id")?,
            session,
            request.prompt,
        );
        let mut body = inherited_request(
            row,
            &launch,
            request.request_id,
            &attributed_prompt,
            request.branch.clone(),
        )?;
        body.agent_connection_id = self
            .thread_connection_tx(tx, row, &body.agent, &body.model)
            .await?;
        // An Intern's thread runs on its Intern's access ("Approve for me"),
        // also when the Intern's computer was created asking for everything.
        if request.intern_thread.is_some() {
            body.runtime_mode = Some(zuse_protocol::cloud::CloudRuntimeMode::Auto);
        }
        Ok(body)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn orchestration_create_thread(
        &self,
        access: &Access,
        row: &Value,
        source: &ChatConfig,
        session: &str,
        credential: &str,
        request: &ThreadRequest<'_>,
        usable: Option<&ThreadModels>,
        now: i64,
    ) -> Result<(Value, bool), ApiError> {
        self.require_workspace_plan(&access.owner_id, now).await?;
        let fresh_access = self
            .scope_access(
                required(row, "workspace_id")?,
                Some(&access.actor.account_id),
                true,
            )
            .await?;
        let access = fresh_access.as_ref().map_or(access, |(access, _)| access);
        let mut tx = self.pool.begin().await?;
        let (policy, _) = self.task_policy_tx(&mut tx, row).await?;
        let body = self
            .thread_launch_tx(&mut tx, row, &policy, source, session, request, usable)
            .await?;
        tx.commit().await?;
        let fence = SourceFence {
            snapshot: row,
            session,
            config: source,
            credential,
            policy: &policy,
            sharing_policy: fresh_access.as_ref().map(|(_, policy)| policy.clone()),
            intern_thread: request.intern_thread,
            request_digest: self.thread_request_digest(&access.owner_id, session, request),
        };
        self.create_workspace_for_orchestration(access, body, now, fence)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixtures() -> (Value, task_commands::Policy, ChatConfig) {
        let row = json!({"workspace_id":"source","project_id":"repository","provider":"boxd","base_ref":"main","request_config":{"computerSizeId":"small","environmentRevision":7,"workloadSecretBindings":["approved_secret"]}});
        let policy = serde_json::from_value(json!({"agent":"codex","connectionId":"account_connection","connectionOwnerId":"owner","runtimeMode":"full-access","initialModel":"model","reasoning":null,"modelOptions":{},"catalog":{"id":"codex","name":"Agent","defaultModel":"model","models":[{"id":"model","label":"Model","reasoningLevels":[]}]}})).unwrap();
        let source = serde_json::from_value(
            json!({"harness":"codex","model":"model","sandbox":"workspace-write","plan":false}),
        )
        .unwrap();
        (row, policy, source)
    }
    #[test]
    fn child_inherits_restricted_source_instead_of_workspace_full_access() {
        let (row, _, source) = fixtures();
        let request =
            inherited_request(&row, &source, "stable-request", "Inspect code", None).unwrap();
        assert!(matches!(
            request.runtime_mode,
            Some(zuse_protocol::cloud::CloudRuntimeMode::ApprovalRequired)
        ));
        assert_eq!(request.project_id, "repository");
        assert_eq!(request.environment_revision, Some(7));
        assert_eq!(request.size_id.as_deref(), Some("small"));
        assert_eq!(
            request.secret_bindings,
            Some(vec!["approved_secret".into()])
        );
        assert!(
            request
                .branch
                .as_deref()
                .unwrap()
                .starts_with("zuse/agent-")
        );
        assert!(request.fork_source.is_none());
        assert!(request.purpose.is_none());
        let retry =
            inherited_request(&row, &source, "stable-request", "Inspect code", None).unwrap();
        assert_eq!(request.idempotency_key, retry.idempotency_key);
        let other =
            inherited_request(&row, &source, "another-request", "Inspect code", None).unwrap();
        assert_ne!(request.idempotency_key, other.idempotency_key);
        let mut other_row = row.clone();
        other_row["workspace_id"] = json!("another-workspace");
        assert_ne!(
            request.idempotency_key,
            inherited_request(&other_row, &source, "stable-request", "Inspect code", None)
                .unwrap()
                .idempotency_key
        );
    }
    fn usable() -> ThreadModels {
        serde_json::from_value(json!({"providers":[
            {"id":"claude-code","name":"Claude","defaultModel":"claude-opus-5-5","models":[
                {"id":"claude-opus-5-5","label":"Opus","reasoningLevels":["low","high"],"options":[
                    {"id":"contextWindow","label":"Context","defaultChoice":"200k","choices":[{"id":"200k","label":"200k"},{"id":"1m","label":"1M"}]}]},
                {"id":"claude-haiku-4-5","label":"Haiku"}]},
            {"id":"zuse","name":"Zuse","defaultModel":"","models":[
                {"id":"managed/claude-opus-5.5","label":"Opus","reasoningLevels":["low","high"]}]},
            {"id":"antigravity","name":"Antigravity","defaultModel":"gemini-4-neon","models":[
                {"id":"gemini-4-neon","label":"Neon"}]}]}))
        .unwrap()
    }
    fn model(harness: &str, model: &str) -> zuse_protocol::interns::InternModel {
        serde_json::from_value(json!({"harness":harness,"model":model})).unwrap()
    }
    fn asks(asked: Option<&zuse_protocol::interns::InternModel>) -> ThreadRequest<'_> {
        ThreadRequest {
            request_id: "request",
            prompt: "Inspect code",
            branch: None,
            intern_thread: None,
            model: asked,
            reasoning: None,
        }
    }
    /// 2026-12-23: every thread of an Intern failed at start, because it was
    /// launched on the Intern computer's launch choice.
    fn launched(
        policy: Value,
        source: Value,
        request: ThreadRequest<'_>,
    ) -> Result<CloudWorkspaceCreateRequest, ApiError> {
        let (row, base, _) = fixtures();
        let mut sealed = serde_json::to_value(base).unwrap();
        for (key, value) in policy.as_object().unwrap() {
            sealed[key] = value.clone();
        }
        let launch = launch_config(
            &serde_json::from_value(sealed).unwrap(),
            &serde_json::from_value(source).unwrap(),
            &request,
            request.chooses().then(usable).as_ref(),
        )?;
        inherited_request(&row, &launch, "request", "Inspect code", None)
    }
    fn antigravity_computer() -> Value {
        json!({"agent":"antigravity","initialModel":"gemini-3.7-flash","reasoning":"high","catalog":{"id":"antigravity","name":"Agent","defaultModel":"gemini-3.7-flash","models":[{"id":"gemini-3.7-flash","label":"Model"}]}})
    }
    fn on_claude() -> Value {
        json!({"harness":"claude-code","model":"claude-opus-5-5","reasoning":"low","modelOptions":{"contextWindow":"1m"},"sandbox":"auto","plan":false})
    }
    #[test]
    fn a_thread_launches_on_what_its_coordinator_runs_on_not_the_computers_launch_choice() {
        let request = launched(antigravity_computer(), on_claude(), asks(None)).unwrap();
        assert_eq!(request.agent, "claude");
        assert_eq!(request.model, "claude-opus-5-5");
        assert_eq!(request.reasoning, Some(zuse_protocol::ReasoningLevel::Low));
        assert_eq!(request.model_options["contextWindow"], "1m");
    }
    #[test]
    fn a_thread_of_a_coordinator_on_credits_keeps_its_credit_model() {
        let request = launched(
            json!({"agent":"zuse","connectionId":null,"connectionOwnerId":null,"initialModel":"managed/first","catalog":{"id":"zuse","name":"Zuse","defaultModel":"","models":[{"id":"managed/first","label":"First"},{"id":"managed/claude-opus-5.5","label":"Picked"}]}}),
            json!({"harness":"zuse","model":"managed/claude-opus-5.5","sandbox":"auto","plan":false}),
            asks(None),
        )
        .unwrap();
        assert_eq!(request.agent, "zuse");
        assert_eq!(request.model, "managed/claude-opus-5.5");
    }
    #[test]
    fn a_coordinator_without_a_model_on_another_harness_starts_no_thread() {
        let error = launched(
            antigravity_computer(),
            json!({"harness":"claude-code","sandbox":"auto","plan":false}),
            asks(None),
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "cloud_orchestration_source_config_missing");
    }
    /// Owner, 2026-12-24: the Intern decides which model a thread uses, not
    /// its own chat and not the model its computer was created with.
    #[test]
    fn a_thread_launches_on_the_model_its_intern_named() {
        for (harness, name, agent) in [
            ("zuse", "managed/claude-opus-5.5", "zuse"),
            ("antigravity", "gemini-4-neon", "antigravity"),
            ("claude-code", "claude-haiku-4-5", "claude"),
        ] {
            let choice = model(harness, name);
            let request = launched(antigravity_computer(), on_claude(), asks(Some(&choice)));
            let request = request.unwrap();
            assert_eq!(
                (request.agent.as_str(), request.model.as_str()),
                (agent, name)
            );
            // The coordinator's level and options are not this model's.
            if harness != "zuse" {
                assert_eq!(request.reasoning, None);
            }
            assert!(request.model_options.is_empty());
        }
    }
    #[test]
    fn a_choice_that_cannot_run_is_refused_instead_of_replaced() {
        for (harness, name, code) in [
            ("claude-code", "claude-opus-9", "launch_model_unavailable"),
            ("zuse", "managed/retired", "launch_model_unavailable"),
            ("codex", "gpt-6", "launch_agent_not_connected"),
            ("from-the-future", "model", "launch_model_unavailable"),
        ] {
            let choice = model(harness, name);
            let error = launched(antigravity_computer(), on_claude(), asks(Some(&choice)));
            assert_eq!(error.err().unwrap().code, code, "{harness} {name}");
        }
    }
    /// Computers on released software name nothing. Their threads start on
    /// what the coordinator runs on, as before the Intern could choose: no
    /// list decides about them, whatever it holds or whether it could be read.
    #[test]
    fn a_thread_of_released_software_is_not_checked_against_a_list() {
        assert!(!asks(None).chooses());
        let mut unlisted = on_claude();
        unlisted["model"] = json!("claude-opus-4");
        let request = launched(antigravity_computer(), unlisted, asks(None)).unwrap();
        assert_eq!(request.model, "claude-opus-4");
        assert_eq!(request.reasoning, Some(zuse_protocol::ReasoningLevel::Low));
        assert_eq!(request.model_options["contextWindow"], "1m");
    }
    /// A provider that is down must not cost the Intern its thread: the
    /// answer is one the computer tries again.
    #[test]
    fn a_choice_missing_from_a_list_that_could_not_be_read_is_tried_again() {
        let (_, base, source) = fixtures();
        let choice = model("antigravity", "gemini-5");
        let mut lists = usable();
        let decide = |lists: &ThreadModels| {
            launch_config(&base, &source, &asks(Some(&choice)), Some(lists)).err()
        };
        assert_eq!(decide(&lists).unwrap().code, "launch_model_unavailable");
        lists.unread = vec![HarnessId::Antigravity];
        let error = decide(&lists).unwrap();
        assert_eq!(
            (error.status, error.code),
            (axum::http::StatusCode::SERVICE_UNAVAILABLE, UNREAD)
        );
    }
    struct Fixture {
        admin: PgPool,
        schema: String,
        pool: PgPool,
        control: RuntimeControl,
        /// An Intern computer created on Antigravity, with Claude and Codex
        /// installed; the account is also signed in to Claude and Grok.
        row: Value,
    }
    impl Fixture {
        async fn drop(self) {
            self.pool.close().await;
            sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
                .execute(&self.admin)
                .await
                .unwrap();
            self.admin.close().await;
        }
    }
    async fn intern_computer() -> Fixture {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("thread_connection_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let search = schema.clone();
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .after_connect(move |c, _| {
                let search = search.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={search}"))
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,account_id text,idempotency_key text,request_config jsonb);CREATE TABLE cloud_agent_connections(connection_id text PRIMARY KEY,owner_id text,agent text,state text,credential_ciphertext text,method text,member_id text,authority_epoch bigint,advertised_models jsonb,advertised_models_epoch bigint);CREATE TABLE zuse_rust_task_command_policies(workspace_id text,owner_id text,policy_revision bigint,ciphertext text)").execute(&pool).await.unwrap();
        let signing = ed25519_dalek::SigningKey::from_bytes(&[84; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([84;32]),"x":B64.encode(signing.verifying_key().as_bytes())});
        let control = RuntimeControl::from_pool(
            pool.clone(),
            MasterKey::parse(&B64.encode([83; 32])).unwrap(),
            TicketSigner::from_jwk(&jwk.to_string(), "https://fixture.invalid").unwrap(),
        );
        let catalog = |id: &str, model: &str| json!({"id":id,"name":"Agent","defaultModel":model,"models":[{"id":model,"label":"Model"}]});
        let gemini = catalog("antigravity", "gemini-3.7-flash");
        let policy = json!({"agent":"antigravity","connectionId":"agy","connectionOwnerId":"owner","runtimeMode":"auto","initialModel":"gemini-3.7-flash","reasoning":null,"modelOptions":{},"catalog":gemini,"catalogs":{"antigravity":gemini,"claude":catalog("claude-code","claude-opus-5-5"),"codex":catalog("codex","model")}});
        let ciphertext = control
            .master
            .seal_api(
                "task-command-v2:owner:source::policy:1",
                &policy.to_string(),
            )
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_task_command_policies VALUES('source','owner',1,$1)")
            .bind(ciphertext)
            .execute(&pool)
            .await
            .unwrap();
        // The sign-in no longer lists the model the computer was created on.
        sqlx::query("INSERT INTO cloud_agent_connections VALUES('agy','owner','antigravity','connected','synthetic','subscription','owner',1,$1,1),('claude','owner','claude','connected','synthetic','subscription','owner',1,NULL,NULL),('grok','owner','grok','connected','synthetic','subscription','owner',1,NULL,NULL)")
            .bind(json!([{"id":"gemini-4-neon","label":"Gemini 4 Neon"}]))
            .execute(&pool)
            .await
            .unwrap();
        let row: Value = sqlx::query_scalar("INSERT INTO api_cloud_workspaces VALUES('source','owner','source-key',$1) RETURNING to_jsonb(api_cloud_workspaces)")
            .bind(json!({"agent":"antigravity","agentConnectionId":"agy","agentConnectionOwnerId":"owner","rustActorId":"owner"}))
            .fetch_one(&pool)
            .await
            .unwrap();
        let mut row = row;
        for (key, value) in fixtures().0.as_object().unwrap() {
            if key != "request_config" {
                row[key] = value.clone();
            }
        }
        Fixture {
            admin,
            schema,
            pool,
            control,
            row,
        }
    }
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn a_thread_launches_with_its_coordinators_connection_or_is_refused() {
        let fixture = intern_computer().await;
        let (pool, control, row) = (&fixture.pool, &fixture.control, &fixture.row);
        let mut results = Vec::new();
        for (agent, model) in [
            ("claude", "claude-opus-5-5"),
            ("zuse", "managed/claude-opus-5.5"),
            ("antigravity", "gemini-4-neon"),
            ("antigravity", "gemini-3.7-flash"),
            ("codex", "model"),
            // Not installed on the Intern's computer: its thread's has it.
            ("grok", "grok-5"),
        ] {
            let mut tx = pool.begin().await.unwrap();
            results.push(
                control
                    .thread_connection_tx(&mut tx, row, agent, model)
                    .await
                    .map_err(|error| error.code.to_string()),
            );
        }
        let bound: Value = sqlx::query_scalar(
            "SELECT request_config->'agentConnectionBindings' FROM api_cloud_workspaces",
        )
        .fetch_optional(pool)
        .await
        .unwrap()
        .flatten()
        .unwrap_or_default();
        fixture.drop().await;
        // A thread never decides what the Intern's own computer is bound to.
        assert_eq!(bound, Value::Null);
        assert_eq!(
            results,
            [
                Ok(Some("claude".into())),
                Ok(None),
                Ok(Some("agy".into())),
                Err("launch_model_unavailable".into()),
                Err("agent_connection_required".into()),
                Ok(Some("grok".into())),
            ]
        );
    }
    /// The owner's case, 2026-12-24: one Intern, four threads at once, each
    /// on the model the Intern named, with that agent's own sign-in.
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn four_threads_at_once_each_launch_on_their_own_model() {
        let fixture = intern_computer().await;
        let (pool, control, row) = (&fixture.pool, &fixture.control, &fixture.row);
        let source: ChatConfig = serde_json::from_value(
            json!({"harness":"antigravity","model":"gemini-4-neon","sandbox":"auto","plan":false}),
        )
        .unwrap();
        let usable = usable();
        let choices = [
            model("claude-code", "claude-opus-5-5"),
            model("claude-code", "claude-opus-5-5"),
            model("zuse", "managed/claude-opus-5.5"),
            model("antigravity", "gemini-4-neon"),
        ];
        let start = |index: usize| {
            let (source, usable, choice) = (&source, &usable, &choices[index]);
            async move {
                let id = format!("request-{index}");
                let request = ThreadRequest {
                    request_id: &id,
                    ..asks(Some(choice))
                };
                let mut tx = pool.begin().await.unwrap();
                let (policy, _) = control.task_policy_tx(&mut tx, row).await.unwrap();
                let body = control
                    .thread_launch_tx(
                        &mut tx,
                        row,
                        &policy,
                        source,
                        "chat",
                        &request,
                        Some(usable),
                    )
                    .await
                    .map_err(|error| error.code)
                    .unwrap();
                tx.commit().await.unwrap();
                body
            }
        };
        let (a, b, c, d) = tokio::join!(start(0), start(1), start(2), start(3));
        fixture.drop().await;
        let launched = [a, b, c, d];
        let keys: std::collections::HashSet<_> =
            launched.iter().map(|t| t.idempotency_key.clone()).collect();
        assert_eq!(keys.len(), 4);
        let launched = launched.map(|t| (t.agent, t.model, t.agent_connection_id));
        let on = |agent: &str, model: &str, connection: Option<&str>| {
            (
                agent.to_owned(),
                model.to_owned(),
                connection.map(str::to_owned),
            )
        };
        assert_eq!(
            launched,
            [
                on("claude", "claude-opus-5-5", Some("claude")),
                on("claude", "claude-opus-5-5", Some("claude")),
                on("zuse", "managed/claude-opus-5.5", None),
                on("antigravity", "gemini-4-neon", Some("agy")),
            ]
        );
    }
    /// A retry is the request as it was asked. The Intern's own model may
    /// have changed and the sign-in may be gone: it is still that thread.
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn a_retried_thread_is_the_same_thread_whatever_changed_since() {
        let fixture = intern_computer().await;
        let (pool, control, row) = (&fixture.pool, &fixture.control, &fixture.row);
        let opus = model("claude-code", "claude-opus-5-5");
        let haiku = model("claude-code", "claude-haiku-4-5");
        let found = |request: ThreadRequest<'static>| async move {
            control
                .orchestration_prior_thread("owner", row, "chat", &request)
                .await
                .unwrap()
                .map(|thread| thread["workspace"]["workspaceId"].clone())
        };
        let (opus, haiku): (&'static _, &'static _) =
            (Box::leak(Box::new(opus)), Box::leak(Box::new(haiku)));
        let before = found(asks(Some(opus))).await;
        let digest = control.thread_request_digest("owner", "chat", &asks(Some(opus)));
        sqlx::query("INSERT INTO api_cloud_workspaces VALUES('thread','owner',$1,$2)")
            .bind(thread_idempotency(row, "request").unwrap())
            .bind(json!({"rustCreateRequestDigest":digest,"rustActorId":"owner"}))
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM cloud_agent_connections")
            .execute(pool)
            .await
            .unwrap();
        let retried = found(asks(Some(opus))).await;
        let changed = found(asks(Some(haiku))).await;
        let another = found(ThreadRequest {
            request_id: "another",
            ..asks(Some(opus))
        })
        .await;
        fixture.drop().await;
        assert_eq!(before, None);
        assert_eq!(retried, Some(json!("thread")));
        // The same id asking for something else is not that request; the
        // admission refuses it as a conflict.
        assert_eq!(changed, None);
        assert_eq!(another, None);
    }
    #[test]
    fn planning_cannot_spawn_an_executing_child_and_bad_prompts_fail_before_creation() {
        let (row, _, mut source) = fixtures();
        source.plan = true;
        assert!(inherited_request(&row, &source, "request", "Inspect", None).is_err());
        source.plan = false;
        for (request, prompt) in [("", "Inspect"), ("request", "  ")] {
            assert!(inherited_request(&row, &source, request, prompt, None).is_err());
        }
    }
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn creation_fence_rechecks_saved_source_and_credential_before_admission() {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("creation_fence_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let search = schema.clone();
        let pool = PgPoolOptions::new()
            .max_connections(3)
            .after_connect(move |c, _| {
                let search = search.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={search}"))
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,account_id text,chat_id text,state text,desired_state text,runtime_credential_hash text,request_config jsonb);CREATE TABLE zuse_rust_control_owners(resource_kind text,resource_id text,backend text,generation bigint);CREATE TABLE zuse_rust_task_command_sessions(workspace_id text,session_id text,thread_id text,state text,metadata_ciphertext text);CREATE TABLE zuse_rust_task_command_policies(workspace_id text,owner_id text,policy_revision bigint,ciphertext text)").execute(&pool).await.unwrap();
        let master = MasterKey::parse(&B64.encode([81; 32])).unwrap();
        let signing = ed25519_dalek::SigningKey::from_bytes(&[82; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([82;32]),"x":B64.encode(signing.verifying_key().as_bytes())});
        let control = RuntimeControl::from_pool(
            pool.clone(),
            master,
            TicketSigner::from_jwk(&jwk.to_string(), "https://fixture.invalid").unwrap(),
        );
        let (_, policy, source_config) = fixtures();
        let config = json!({"agent":"codex","agentConnectionId":policy.connection_id,"agentConnectionOwnerId":policy.connection_owner_id,"commandDeliveryMode":zuse_protocol::cloud_task_commands::MODE,"rustCommandAdmissionVersion":zuse_protocol::cloud_task_commands::VERSION,"rustCommandMailboxEnabled":true,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"runtimeCredentialExpiresAtMs":chrono::Utc::now().timestamp_millis()+60000,"runtimeGeneration":1,"gatewayEpoch":1,"runtimeBootstrapReceipt":{"workspaceId":"source","generation":1,"gatewayEpoch":1}});
        sqlx::query("INSERT INTO api_cloud_workspaces VALUES('source','owner','thread','ready','ready',$1,$2)").bind(hash("credential")).bind(config).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('workspace','source','rust',1)")
            .execute(&pool)
            .await
            .unwrap();
        let metadata = control
            .master
            .seal_api(
                "task-command-v2:owner:source:origin:session:metadata",
                &json!({"config":source_config}).to_string(),
            )
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_task_command_sessions VALUES('source','origin','thread','active',$1)").bind(metadata).execute(&pool).await.unwrap();
        let ciphertext = control
            .master
            .seal_api(
                "task-command-v2:owner:source::policy:1",
                &serde_json::to_string(&policy).unwrap(),
            )
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_task_command_policies VALUES('source','owner',1,$1)")
            .bind(ciphertext)
            .execute(&pool)
            .await
            .unwrap();
        let snapshot: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='source'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let access = Access {
            actor: crate::auth::Principal {
                account_id: "owner".into(),
            },
            scope: crate::access::Scope::Personal,
            owner_id: "owner".into(),
            membership: None,
        };
        let fence = |credential: &'static str| SourceFence {
            snapshot: &snapshot,
            session: "origin",
            config: &source_config,
            credential,
            policy: &policy,
            sharing_policy: None,
            intern_thread: None,
            request_digest: String::new(),
        };
        let mut tx = pool.begin().await.unwrap();
        control
            .orchestration_creation_fence_tx(&mut tx, &access, fence("credential"))
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        let mut planned = source_config.clone();
        planned.plan = true;
        let metadata = control
            .master
            .seal_api(
                "task-command-v2:owner:source:origin:session:metadata",
                &json!({"config":planned}).to_string(),
            )
            .unwrap();
        sqlx::query("UPDATE zuse_rust_task_command_sessions SET metadata_ciphertext=$1")
            .bind(metadata)
            .execute(&pool)
            .await
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let error = control
            .orchestration_creation_fence_tx(&mut tx, &access, fence("credential"))
            .await
            .unwrap_err();
        assert_eq!(error.code, "cloud_orchestration_source_changed");
        tx.rollback().await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        assert!(
            control
                .orchestration_creation_fence_tx(&mut tx, &access, fence("revoked"))
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
}
