//! How the engine holds everything it does to the computer's policy
//! (`zuse-policy`). Three hooks cover every client, the command line, MCP and
//! Interns alike:
//!
//! - [`refusal`]: every call is judged before it does anything.
//! - [`HarnessRegistry::govern`]: every turn, whatever started it, right
//!   before its agent does. A turn that asks for more access than allowed
//!   gets what is allowed; one for another agent or model is refused.
//! - `follow_*`: what runs already when the policy changes. A turn the new
//!   rules allow goes on; one they don't is stopped with the reason in its
//!   chat. See `internal-docs/managed-policy.md`.
use crate::registry::HarnessRegistry;
use crate::{EngineError, EngineRuntime, sessions::SessionsEngine};
use serde_json::Value;
use std::sync::Weak;
use zuse_policy::Policy;
use zuse_protocol::managed_policy::{Capability, ManagedPolicy, OWN_MCP_SERVERS_OPTION};
use zuse_protocol::methods::{self, Admission};
use zuse_protocol::{HarnessId, RunRequest, SandboxLevel};

/// Why the policy doesn't let `method` run here, if it doesn't.
pub fn refusal(policy: &ManagedPolicy, method: &str, params: &Value) -> Option<String> {
    if policy.rules.is_empty() {
        return None;
    }
    needs(method, params)
        .into_iter()
        .try_for_each(|capability| policy.require(capability))
        .and_then(|()| require_cloud_run(policy, method, params))
        .err()
}

/// What `method` uses. Looking, and turning something off, need nothing: a
/// policy that arrives late must not lock in what it forbids.
fn needs(method: &str, params: &Value) -> Vec<Capability> {
    use Capability::*;
    let action = params["action"].as_str().unwrap_or_default();
    let mut needs = Vec::new();
    match method {
        methods::PLUGINS
            if !matches!(
                action,
                "list" | "removeServer" | "poll" | "cancel" | "disconnect" | "unshare"
            ) && !(action == "setEnabled" && params["enabled"] == false) =>
        {
            needs.push(PluginsAndMcp);
            if action == "share" {
                needs.push(Sharing);
            }
        }
        methods::PLUGIN_TOOLS if params["request"]["action"] != "list" => needs.push(PluginsAndMcp),
        methods::DELEGATED_MCP_REQUEST
        | crate::rpc::mcp_access::REQUEST
        | "ExternalMcpOperation"
        | "ExternalMcpOAuth" => needs.push(PluginsAndMcp),
        crate::rpc::mcp_access::MANAGE if !matches!(action, "list" | "revoke") => {
            needs.push(PluginsAndMcp);
        }
        methods::START_DIRECT_ACCESS
        | methods::START_TAILSCALE
        | methods::START_RELAY_ACCESS
        | methods::RESUME_RELAY_ACCESS
        | methods::LINK_MANAGED_HOST
        | methods::CREATE_PAIRING
        | "StartComputerBridge" => needs.push(RemoteAccess),
        methods::SET_RELAY_AUTO_START if params["enabled"] == true => needs.push(RemoteAccess),
        // Only this computer reaches a loopback address.
        methods::START_BROWSER_ACCESS
            if params["publicOrigin"].is_string()
                || params["listen"]
                    .as_str()
                    .and_then(|listen| listen.parse::<std::net::SocketAddr>().ok())
                    .is_some_and(|listen| !listen.ip().is_loopback()) =>
        {
            needs.push(RemoteAccess);
        }
        methods::CLOUD_CHAT_SHARING_UPDATE if shares(params) => needs.push(Sharing),
        methods::CLOUD_SET_PUBLICATION_VISIBILITY | methods::SET_OUTPUT_VISIBILITY
            if params["visibility"] != "private" =>
        {
            needs.push(Sharing);
        }
        // Without `sync` it links the chat.
        methods::SLACK_CHAT_LINK_UPDATE if params["sync"] != false => needs.push(Sharing),
        methods::CLOUD_SET_PREVIEW_ACCESS
        | methods::CLOUD_ACTIVATE_PUBLICATION_VERSION
        | methods::PUBLISH_OUTPUT
        | methods::SLACK_CHAT_LINK_CREATE => needs.push(Sharing),
        _ => {}
    }
    if starts_cloud_work(method, params) {
        needs.push(CloudComputers);
    }
    needs
}

/// Whether anyone but its creator can open the chat afterwards.
fn shares(params: &Value) -> bool {
    params["audience"] != "private"
        || params["grants"]
            .as_array()
            .is_some_and(|grants| !grants.is_empty())
}

fn starts_cloud_work(method: &str, params: &Value) -> bool {
    use zuse_protocol::{control, handoff};
    match method {
        handoff::MOVE_CHAT_TO_CLOUD
        | methods::SUBMIT_MESSAGE
        | methods::OUTBOX_SEND
        | methods::OUTBOX_PREPARE
        | methods::CLOUD_WORKSPACE_AUTOMATION_SAVE
        | methods::CLOUD_WORKSPACE_AUTOMATION_TRIGGER
        | methods::CLOUD_PHONE_KEY_CONNECT
        | zuse_protocol::cloud_orchestration::METHOD => true,
        methods::ACT_ON_MESSAGE => params["act"]["verb"] != "cancel",
        control::INTERN_COMMAND | control::INTERN_ISSUE | control::INTERN_AUTOMATIONS => {
            zuse_protocol::interns::CloudInternTarget::addressed(params)
        }
        // Taking things down.
        methods::CLOUD_DELETE
        | methods::CLOUD_ARCHIVE
        | methods::CLOUD_PAUSE
        | methods::CLOUD_STOP_PREVIEW
        | methods::CLOUD_UNPUBLISH_OUTPUT
        | methods::CLOUD_CLEANUP_MIRROR
        | methods::CLOUD_INTERN_COMPUTER_DELETE
        | methods::CLOUD_CHECKOUT_SYNC_DELETE_FOLDER
        | methods::CLOUD_AGENT_DISCONNECT
        | methods::CLOUD_AGENT_LOGIN_CANCEL
        | methods::CLOUD_PROJECT_REMOVE
        | methods::CLOUD_PROJECT_SECRET_REVOKE
        | methods::CLOUD_IMAGE_DELETE
        | methods::CLOUD_MACHINE_SETUP_DISCARD => false,
        _ => {
            let spec = methods::request(method, params);
            spec.beta && spec.admission != Admission::Read
        }
    }
}

/// A run on a cloud computer never reaches [`HarnessRegistry::govern`] here,
/// so what it asks for is judged as it is sent.
fn require_cloud_run(policy: &ManagedPolicy, method: &str, params: &Value) -> Result<(), String> {
    let run = match method {
        methods::CLOUD_CREATE => params,
        methods::SUBMIT_MESSAGE | methods::OUTBOX_SEND => &params["submit"]["settings"],
        methods::CLOUD_TASK_COMMAND => {
            let action = &params["action"];
            match &action["input"]["runSelection"] {
                Value::Null => &action["payload"]["request"],
                selection => selection,
            }
        }
        _ => return Ok(()),
    };
    if let Some(agent) = ["agent", "harness"]
        .iter()
        .find_map(|key| serde_json::from_value::<HarnessId>(run[key].clone()).ok())
    {
        policy.require_agent(agent)?;
    }
    if let Some(model) = run["model"].as_str() {
        policy.require_model(Some(model))?;
    }
    let access = match run["runtimeMode"].as_str() {
        Some("full-access") => Some(SandboxLevel::DangerFullAccess),
        Some("auto") => Some(SandboxLevel::Auto),
        _ => serde_json::from_value(run["sandbox"].clone()).ok(),
    };
    access.map_or(Ok(()), |level| policy.require_access(level))
}

/// An automation launches its own cloud computer, with no call to judge.
pub(crate) fn require_automation(
    policy: &Policy,
    agent: &zuse_protocol::ChatConfig,
) -> Result<(), String> {
    let policy = policy.current();
    policy.require(Capability::CloudComputers)?;
    policy.require_agent(agent.harness)?;
    policy.require_model(agent.model.as_deref())?;
    policy.require_access(agent.sandbox)
}

/// What a turn already running loses when `rules` replace the ones it started
/// under, or `None` when it may go on.
fn no_longer_allowed(
    policy: &ManagedPolicy,
    harness: HarnessId,
    request: &RunRequest,
) -> Option<String> {
    policy
        .require_agent(harness)
        .and_then(|()| policy.require_model(request.model.as_deref()))
        .and_then(|()| policy.require_access(request.sandbox))
        .err()
}

impl HarnessRegistry {
    /// Hold a turn to the policy: refuse it, or change `request` to what is
    /// allowed.
    pub(crate) async fn govern(
        &self,
        harness: HarnessId,
        request: &mut RunRequest,
    ) -> Result<(), EngineError> {
        let policy = self.policy().current();
        // Only the host decides this one.
        request.model_options.remove(OWN_MCP_SERVERS_OPTION);
        if policy.rules.is_empty() {
            return Ok(());
        }
        let refused = EngineError::ExecutionRefused;
        policy.require_agent(harness).map_err(refused)?;
        if request.model.is_none() && policy.rules.allowed_models.is_some() {
            let allowed = self.discover_models(harness).await?;
            request.model = allowed.into_iter().next().map(|model| model.id);
        }
        policy
            .require_model(request.model.as_deref())
            .map_err(refused)?;
        request.sandbox = policy.rules.clamp_access(request.sandbox);
        request.auto_approve &= request.sandbox == SandboxLevel::DangerFullAccess;
        if !policy.rules.allows(Capability::PluginsAndMcp) {
            request
                .model_options
                .insert(OWN_MCP_SERVERS_OPTION.into(), false.into());
        }
        Ok(())
    }

    /// The ones of `models` the policy allows.
    pub(crate) fn allowed_models(
        &self,
        mut models: Vec<zuse_protocol::Model>,
    ) -> Vec<zuse_protocol::Model> {
        let policy = self.policy().current();
        models.retain(|model| policy.rules.allows_model(&model.id));
        models
    }
}

impl SessionsEngine {
    /// Apply each change of `policy` to the agents already running.
    pub(crate) fn follow_policy(&self, policy: &Policy) {
        self.on_change(policy.watch(), |engine, policy| async move {
            engine.hold_to(&policy).await;
        });
    }

    /// Stop every run `policy` no longer allows, and say why in its chat.
    async fn hold_to(&self, policy: &ManagedPolicy) {
        for (chat, harness, request) in self.live_runs() {
            let Some(reason) = no_longer_allowed(policy, harness, &request) else {
                continue;
            };
            let working = self.turn_in_flight(&chat);
            if let Err(error) = self.terminate(&chat).await {
                tracing::warn!(%chat, %error, "a run the policy forbids didn't stop cleanly");
            }
            if working {
                self.refuse_turn(&chat, harness, false, EngineError::Other(reason));
            }
        }
    }
}

/// Send no usage data for as long as the policy says so. What the person
/// chose comes back when it no longer does.
pub(crate) fn follow_usage_data(policy: &Policy, analytics: &zuse_analytics::Analytics) {
    let apply = |policy: &ManagedPolicy, analytics: &zuse_analytics::Analytics| {
        analytics.set_blocked(policy.require(Capability::UsageData).err());
    };
    apply(&policy.current(), analytics);
    let mut changes = policy.watch();
    let analytics = analytics.clone();
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn(async move {
            while changes.changed().await.is_ok() {
                apply(&changes.borrow_and_update().clone(), &analytics);
            }
        });
    }
}

/// Close every way in from other devices once the policy forbids them. What
/// the person chose is kept, and is back the next time Zuse starts with a
/// policy that allows it.
pub(crate) fn follow_remote_access(policy: &Policy, runtime: Weak<EngineRuntime>) {
    let mut changes = policy.watch();
    tokio::spawn(async move {
        while changes.changed().await.is_ok() {
            let allowed = changes
                .borrow_and_update()
                .rules
                .allows(Capability::RemoteAccess);
            let Some(runtime) = runtime.upgrade() else {
                return;
            };
            let core = runtime.core();
            core.managed_host.control().policy_changed();
            if allowed {
                continue;
            }
            let browser = core.browser_access.control();
            if browser.status().await.reaches_other_devices() {
                browser.stop().await;
            }
            core.direct_access.control().suspend().await;
            core.tailscale_access.control().suspend().await;
            core.relay_access.control().stop().await;
            core.plugins.shutdown_computer_bridge().await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zuse_protocol::managed_policy::Rules;
    use zuse_protocol::{control, handoff};

    fn policy(rules: Rules) -> ManagedPolicy {
        ManagedPolicy {
            rules,
            ..Default::default()
        }
    }

    fn without(capability: Capability) -> ManagedPolicy {
        policy(Rules {
            blocked: vec![capability],
            ..Rules::default()
        })
    }

    fn refused(policy: &ManagedPolicy, method: &str, params: Value) -> bool {
        refusal(policy, method, &params).is_some()
    }

    #[test]
    fn what_a_rule_turns_off_is_refused_and_can_still_be_taken_back() {
        use Capability::*;
        // The rule, what it refuses, and what stays possible under it.
        let cases = [
            (
                RemoteAccess,
                vec![
                    (methods::START_DIRECT_ACCESS, json!({})),
                    (methods::START_TAILSCALE, json!({})),
                    (methods::START_RELAY_ACCESS, json!({})),
                    (methods::LINK_MANAGED_HOST, json!({"label": "Studio"})),
                    (methods::CREATE_PAIRING, json!({})),
                    ("StartComputerBridge", json!({})),
                    (methods::SET_RELAY_AUTO_START, json!({"enabled": true})),
                    (
                        methods::START_BROWSER_ACCESS,
                        json!({"listen": "0.0.0.0:1"}),
                    ),
                    (
                        methods::START_BROWSER_ACCESS,
                        json!({"listen": "127.0.0.1:1", "publicOrigin": "https://zuse.example.com"}),
                    ),
                ],
                vec![
                    (methods::SET_RELAY_AUTO_START, json!({"enabled": false})),
                    (
                        methods::START_BROWSER_ACCESS,
                        json!({"listen": "127.0.0.1:1"}),
                    ),
                    (methods::STOP_BROWSER_ACCESS, json!({})),
                    (methods::UNLINK_MANAGED_HOST, json!({})),
                ],
            ),
            (
                CloudComputers,
                vec![
                    (methods::CLOUD_CREATE, json!({})),
                    (handoff::MOVE_CHAT_TO_CLOUD, json!({})),
                    (methods::SUBMIT_MESSAGE, json!({})),
                    (control::INTERN_COMMAND, json!({"cloudWorkspaceId": "one"})),
                ],
                vec![
                    (methods::CLOUD_DELETE, json!({})),
                    (methods::CLOUD_ARCHIVE, json!({})),
                    (methods::CLOUD_PAUSE, json!({})),
                    (handoff::MOVE_CLOUD_CHAT, json!({})),
                    (control::INTERN_COMMAND, json!({})),
                ],
            ),
            (
                Sharing,
                vec![
                    (
                        methods::CLOUD_CHAT_SHARING_UPDATE,
                        json!({"audience": "link", "grants": []}),
                    ),
                    (
                        methods::CLOUD_CHAT_SHARING_UPDATE,
                        json!({"audience": "private", "grants": [{}]}),
                    ),
                    (methods::CLOUD_SET_PREVIEW_ACCESS, json!({})),
                    (methods::PUBLISH_OUTPUT, json!({})),
                    (methods::CLOUD_ACTIVATE_PUBLICATION_VERSION, json!({})),
                    (methods::SLACK_CHAT_LINK_CREATE, json!({})),
                    (methods::SLACK_CHAT_LINK_UPDATE, json!({"sync": true})),
                    (
                        methods::SLACK_CHAT_LINK_UPDATE,
                        json!({"cloudWorkspaceId": "one", "internId": "two"}),
                    ),
                    (
                        methods::SET_OUTPUT_VISIBILITY,
                        json!({"visibility": "public"}),
                    ),
                ],
                vec![
                    (
                        methods::CLOUD_CHAT_SHARING_UPDATE,
                        json!({"audience": "private", "grants": []}),
                    ),
                    (
                        methods::SET_OUTPUT_VISIBILITY,
                        json!({"visibility": "private"}),
                    ),
                    (methods::CLOUD_UNPUBLISH_OUTPUT, json!({})),
                    (methods::SLACK_CHAT_LINK_UPDATE, json!({"sync": false})),
                    (methods::SLACK_CHAT_LINK_REMOVE, json!({})),
                ],
            ),
            (
                PluginsAndMcp,
                vec![
                    (methods::PLUGINS, json!({"action": "connect"})),
                    (methods::PLUGINS, json!({"action": "addServer"})),
                    (
                        methods::PLUGINS,
                        json!({"action": "setEnabled", "enabled": true}),
                    ),
                    (
                        methods::PLUGIN_TOOLS,
                        json!({"request": {"action": "call"}}),
                    ),
                    (methods::DELEGATED_MCP_REQUEST, json!({})),
                    (crate::rpc::mcp_access::REQUEST, json!({})),
                ],
                vec![
                    (methods::PLUGINS, json!({"action": "list"})),
                    (methods::PLUGINS, json!({"action": "disconnect"})),
                    (methods::PLUGINS, json!({"action": "removeServer"})),
                    (
                        methods::PLUGINS,
                        json!({"action": "setEnabled", "enabled": false}),
                    ),
                    (crate::rpc::mcp_access::MANAGE, json!({"action": "revoke"})),
                ],
            ),
        ];
        for (capability, off, possible) in cases {
            let policy = without(capability);
            for (method, params) in off {
                assert!(
                    refused(&policy, method, params.clone()),
                    "{capability:?} lets {method} {params} through"
                );
                assert!(!refused(&ManagedPolicy::default(), method, params));
            }
            for (method, params) in possible {
                assert!(
                    !refused(&policy, method, params.clone()),
                    "{capability:?} refuses {method} {params}"
                );
            }
        }
    }

    #[test]
    fn a_cloud_run_is_judged_before_it_leaves_this_computer() {
        let policy = policy(Rules {
            allowed_agents: Some(vec!["codex".into()]),
            allowed_models: Some(vec!["gpt-*".into()]),
            max_access: Some(SandboxLevel::Auto),
            ..Rules::default()
        });
        let allowed = json!({"agent": "codex", "model": "gpt-5", "runtimeMode": "auto"});
        let with = |key: &str, value: &str| {
            let mut run = allowed.clone();
            run[key] = value.into();
            run
        };
        for (run, refuses) in [
            (allowed.clone(), false),
            (with("agent", "claude-code"), true),
            (with("model", "claude-opus"), true),
            (with("runtimeMode", "full-access"), true),
        ] {
            assert_eq!(
                refused(&policy, methods::CLOUD_CREATE, run.clone()),
                refuses,
                "{run}"
            );
            let sent = json!({"submit": {"settings": run}});
            assert_eq!(refused(&policy, methods::SUBMIT_MESSAGE, sent), refuses);
            let command = json!({"action": {"input": {"runSelection": run}}});
            assert_eq!(
                refused(&policy, methods::CLOUD_TASK_COMMAND, command),
                refuses
            );
        }
    }

    #[test]
    fn running_work_ends_only_for_what_it_uses() {
        let request = RunRequest {
            model: Some("gpt-5".into()),
            sandbox: SandboxLevel::Auto,
            ..serde_json::from_value(
                json!({"prompt": "", "cwd": "/", "sandbox": "workspace-write"}),
            )
            .unwrap()
        };
        let ends = |rules| no_longer_allowed(&policy(rules), HarnessId::Codex, &request).is_some();
        assert!(!ends(Rules {
            allowed_agents: Some(vec!["codex".into()]),
            allowed_models: Some(vec!["gpt-*".into()]),
            max_access: Some(SandboxLevel::Auto),
            blocked: Capability::ALL.to_vec(),
        }));
        assert!(ends(Rules {
            allowed_agents: Some(vec!["zuse".into()]),
            ..Rules::default()
        }));
        assert!(ends(Rules {
            allowed_models: Some(vec!["gpt-4*".into()]),
            ..Rules::default()
        }));
        assert!(ends(Rules {
            max_access: Some(SandboxLevel::WorkspaceWrite),
            ..Rules::default()
        }));
    }
}
