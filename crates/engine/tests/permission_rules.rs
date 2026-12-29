//! Approval callbacks exercise the same engine bridge used by native providers.
use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use std::{sync::Arc, time::Duration};
use zuse_engine::{EngineCore, HarnessRegistry, permission_rules::RunPosture};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode, UserInputAnswer, UserInputQuestion,
    permission::{self, ToolApproval},
};
use zuse_providers::{Harness, HarnessError, RunControls};

struct Approvals(HarnessId);
#[async_trait]
impl Harness for Approvals {
    fn id(&self) -> HarnessId {
        self.0
    }
    fn display_name(&self) -> &str {
        "Approval fixture"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        tokio::spawn(async move {
            for index in 0..2 {
                let content = request.prompt == "content";
                // `cmd:<command>` asks about that command.
                let command = request.prompt.strip_prefix("cmd:").unwrap_or("cargo test");
                // `intern-action:<action>` asks about that change to an
                // Intern. An Intern's chat adds its own text around it.
                let intern = request.prompt.rsplit_once("intern-action:");
                let intern = intern.map(|(_, action)| {
                    let mut values = serde_json::Deserializer::from_str(action).into_iter();
                    let action: serde_json::Value = values.next().unwrap().unwrap();
                    action
                });
                let (tool, input) = match intern {
                    Some(action) => (
                        "zuse:intern_command",
                        serde_json::json!({
                            "commandId": "one", "internId": "seo",
                            "action": action,
                        }),
                    ),
                    None => ("fixture:exec", serde_json::json!({"command":command})),
                };
                let mut approval = ToolApproval::new(tool, input, "Yes", "No");
                approval.force_prompt = request.prompt == "forced";
                if request.prompt == "reserved" {
                    approval.deny_label = permission::ALLOW_PROJECT.into();
                }
                let mut options = vec![approval.allow_label.clone(), approval.deny_label.clone()];
                if request.prompt == "native-options" {
                    options.extend(["Allow for session".into(), "Deny for session".into()]);
                }
                let question = UserInputQuestion {
                    id: format!("q{index}"),
                    approval_prompt: content.then(|| zuse_protocol::permission::ApprovalPrompt {
                        persistent_allowed: true,
                        action: zuse_protocol::permission::PermissionAction::Other {
                            tool: "forged".into(),
                            summary: "Not an approval".into(),
                        },
                        allow_label: "Yes".into(),
                        deny_label: "No".into(),
                        choices: vec![],
                    }),
                    approval: (!content).then_some(approval),
                    header: "Approval".into(),
                    question: "Allow action?".into(),
                    options,
                    multi_select: false,
                    prefill: None,
                    multiline: false,
                    takes_files: false,
                };
                let answers = (controls.request_input)(vec![question])
                    .await
                    .unwrap_or_default();
                let answer = answers
                    .first()
                    .and_then(|a| a.labels.first())
                    .cloned()
                    .unwrap_or_default();
                let _ = tx.send(Ok(AgentEvent::TextDelta { text: answer })).await;
            }
            let _ = tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                }))
                .await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}
fn assemble(dir: &std::path::Path) -> EngineCore {
    let registry = Arc::new(HarnessRegistry::new());
    registry.register(Arc::new(Approvals(HarnessId::Mock)));
    EngineCore::assemble(dir, registry, HarnessId::Mock, None).unwrap()
}
async fn run(
    core: &EngineCore,
    cwd: &str,
    mode: impl Into<RunPosture>,
    prompt: &str,
    pick: Option<&str>,
) -> (usize, Vec<String>, Vec<Vec<String>>) {
    run_on(core, cwd, mode, prompt, pick, HarnessId::Mock).await
}
async fn run_on(
    core: &EngineCore,
    cwd: &str,
    mode: impl Into<RunPosture>,
    prompt: &str,
    pick: Option<&str>,
    harness: HarnessId,
) -> (usize, Vec<String>, Vec<Vec<String>>) {
    let chat = uuid::Uuid::new_v4().to_string();
    run_in(core, cwd, mode, prompt, pick, harness, chat).await
}
async fn run_in(
    core: &EngineCore,
    cwd: &str,
    mode: impl Into<RunPosture>,
    prompt: &str,
    pick: Option<&str>,
    harness: HarnessId,
    chat: String,
) -> (usize, Vec<String>, Vec<Vec<String>>) {
    core.doc_host.open(&chat).unwrap();
    let (_, mut events) = core.sessions.subscribe(&chat, 0).unwrap();
    let mode = mode.into();
    let request: RunRequest = serde_json::from_value(
        serde_json::json!({"cwd":cwd,"sandbox":mode.sandbox,"plan":mode.plan,"prompt":prompt,"autoApprove":true}),
    )
    .unwrap();
    core.sessions
        .dispatch(&chat, harness, request, None)
        .await
        .unwrap();
    let mut prompts = 0;
    let mut replies = vec![];
    let mut options = vec![];
    loop {
        match tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .unwrap()
            .unwrap()
            .event
        {
            AgentEvent::InputRequested {
                request_id,
                questions,
            } => {
                prompts += 1;
                assert!(
                    questions.iter().all(|question| question.approval.is_none()),
                    "raw matching inputs stay on the host"
                );
                assert_eq!(
                    questions[0].approval_prompt.is_some(),
                    prompt != "content",
                    "only host-owned tool callbacks get permission presentation"
                );
                if let Some(display) = &questions[0].approval_prompt {
                    let intern = prompt.starts_with("intern-action:");
                    assert_eq!(
                        display.action.detail(),
                        if intern {
                            "intern command"
                        } else {
                            prompt.strip_prefix("cmd:").unwrap_or("cargo test")
                        }
                    );
                    if intern {
                        assert_eq!(
                            questions[0].question,
                            "Delete this Intern? This can't be undone."
                        );
                    }
                    assert_eq!(
                        display.persistent_allowed,
                        questions[0].options.len() > 2,
                        "a lasting answer is offered with its choices"
                    );
                }
                options.push(questions[0].options.clone());
                let question_id = questions[0].id.clone();
                assert!(
                    core.sessions
                        .respond_input("foreign", &request_id, vec![])
                        .unwrap()
                        == false
                );
                core.sessions
                    .respond_input(
                        &chat,
                        &request_id,
                        vec![UserInputAnswer {
                            question_id,
                            labels: vec![pick.unwrap_or("No").into()],
                            attachments: Vec::new(),
                        }],
                    )
                    .unwrap();
            }
            AgentEvent::TextDelta { text } => replies.push(text),
            AgentEvent::Done { .. } => break,
            _ => {}
        }
    }
    (prompts, replies, options)
}
#[tokio::test]
async fn forged_persistent_answers_cannot_silence_forced_prompts() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    let cwd = dir.path().to_str().unwrap();
    for mode in [SandboxLevel::WorkspaceWrite, SandboxLevel::Auto] {
        let (prompts, replies, options) =
            run(&core, cwd, mode, "forced", Some(permission::ALLOW_PROJECT)).await;
        assert_eq!(prompts, 2);
        assert_eq!(replies, ["No", "No"]);
        assert!(options.iter().all(|o| o == &["Yes", "No"]));
    }
    let (prompts, replies, options) = run(
        &core,
        cwd,
        SandboxLevel::WorkspaceWrite,
        "reserved",
        Some(permission::ALLOW_PROJECT),
    )
    .await;
    assert_eq!(prompts, 2);
    assert_eq!(
        replies,
        [permission::ALLOW_PROJECT, permission::ALLOW_PROJECT]
    );
    assert!(options.iter().all(|options| options.len() == 2));
    let (prompts, _, _) = run(&core, cwd, SandboxLevel::WorkspaceWrite, "tool", Some("No")).await;
    assert_eq!(
        prompts, 2,
        "a provider's reserved label cannot create a grant"
    );
}

/// Full access asks nothing, also when the agent asks anyway.
#[tokio::test]
async fn full_access_never_reaches_the_user() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    let cwd = dir.path().to_str().unwrap();
    let full = SandboxLevel::DangerFullAccess;
    for command in ["cmd:cargo test", "cmd:cat /etc/hosts > a", "cmd:cat .env"] {
        let (prompts, replies, _) = run(&core, cwd, full, command, None).await;
        assert_eq!((prompts, replies), (0, vec!["Yes".into(); 2]), "{command}");
    }
    // A plan changes nothing, whatever the access.
    let plan = RunPosture {
        sandbox: full,
        plan: true,
    };
    let (prompts, replies, _) = run(&core, cwd, plan, "tool", None).await;
    assert_eq!((prompts, replies), (0, vec!["No".into(); 2]));
}

/// One answer for a category settles the next command of that kind, on
/// "Ask for approval" and "Approve for me" alike.
#[tokio::test]
async fn one_answer_covers_a_category() {
    for mode in [SandboxLevel::WorkspaceWrite, SandboxLevel::Auto] {
        let dir = tempfile::tempdir().unwrap();
        let core = assemble(dir.path());
        core.registry
            .register(Arc::new(Approvals(HarnessId::ClaudeCode)));
        let cwd = dir.path().to_str().unwrap();
        let ask = |prompt: &'static str, pick: &'static str| {
            let core = &core;
            async move { run_on(core, cwd, mode, prompt, Some(pick), HarnessId::ClaudeCode).await }
        };
        let family = "Always allow in project: cargo test commands";
        let (prompts, replies, options) = ask("cmd:cargo test -p a", family).await;
        assert_eq!((prompts, replies), (1, vec!["Yes".into(); 2]), "{mode:?}");
        assert_eq!(
            options[0],
            [
                "Yes",
                "No",
                "Always allow in this chat: cargo test commands",
                family,
                "Always allow in this chat: All commands",
                "Always allow in project: All commands",
                permission::ALLOW_CHAT,
                permission::ALLOW_PROJECT,
            ]
        );
        let (prompts, _, _) = ask("cmd:cargo test -p b", "No").await;
        assert_eq!(prompts, 0, "{mode:?}");
        let (prompts, _, _) = ask("cmd:cargo publish", "No").await;
        assert_eq!(prompts, 2, "{mode:?}");
        // The answer of one chat stays there.
        let (prompts, _, _) = ask("cmd:make", "Always allow in this chat: All commands").await;
        assert_eq!(prompts, 1);
        let (prompts, _, _) = ask("cmd:make", "No").await;
        assert_eq!(prompts, 2);
    }
}

#[tokio::test]
async fn a_intern_does_routine_work_without_asking() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    core.registry.register(Arc::new(Approvals(HarnessId::Zuse)));
    let cwd = dir.path().to_str().unwrap();
    let create = zuse_protocol::interns::parse_command(serde_json::json!({
        "commandId": "create", "internId": "seo", "action": {"type": "create", "config": {
            "name": "seo agent", "purpose": "", "homeDeviceId": core.device_id,
            "repositories": [], "coordinatorModel": {"harness": "zuse"},
            "workerDeviceId": core.device_id, "maxConcurrentWorkers": 1, "maxFollowups": 1
        }}
    }))
    .unwrap();
    let chat = core
        .interns
        .command(create)
        .unwrap()
        .unwrap()
        .coordinator_chat_id;
    let in_intern = |mode: RunPosture| {
        let (core, chat) = (&core, chat.clone());
        async move { run_in(core, cwd, mode, "tool", Some("No"), HarnessId::Zuse, chat).await }
    };
    let (prompts, replies, _) = in_intern(SandboxLevel::Auto.into()).await;
    assert_eq!(prompts, 0);
    assert_eq!(replies, ["Yes", "Yes"]);
    // An Intern chat always runs on its own access policy: a message asking
    // to ask first does not bring back routine prompts. Other chats keep
    // their behaviour.
    let (prompts, _, _) = in_intern(SandboxLevel::WorkspaceWrite.into()).await;
    assert_eq!(prompts, 0);
    let (prompts, _, _) = run_on(
        &core,
        cwd,
        SandboxLevel::Auto,
        "tool",
        Some("No"),
        HarnessId::Zuse,
    )
    .await;
    assert_eq!(prompts, 2);
}

/// Seen 2026-12-24 on staging: the owner told an Intern to resume its thread,
/// and the Intern had to ask them whether it may message it.
#[tokio::test]
async fn an_intern_messages_its_own_threads_without_asking() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    core.registry.register(Arc::new(Approvals(HarnessId::Zuse)));
    let cwd = dir.path().to_str().unwrap();
    let create = zuse_protocol::interns::parse_command(serde_json::json!({
        "commandId": "create", "internId": "seo", "action": {"type": "create", "config": {
            "name": "seo agent", "purpose": "", "homeDeviceId": core.device_id,
            "repositories": [], "coordinatorModel": {"harness": "zuse"},
            "workerDeviceId": core.device_id, "maxConcurrentWorkers": 1, "maxFollowups": 1
        }}
    }))
    .unwrap();
    let intern = core.interns.command(create).unwrap().unwrap();
    let chat = intern.coordinator_chat_id;
    let auto = || RunPosture::from(SandboxLevel::Auto);
    let zuse = HarnessId::Zuse;
    for action in [
        r#"{"type":"messageWorker","chatId":"a","text":"Go on","automatic":false}"#,
        r#"{"type":"stopWorker","chatId":"a"}"#,
    ] {
        let prompt = format!("intern-action:{action}");
        let (prompts, replies, _) =
            run_in(&core, cwd, auto(), &prompt, None, zuse, chat.clone()).await;
        assert_eq!((prompts, replies), (0, vec!["Yes".into(); 2]), "{action}");
    }
    // What can't be undone still asks, in plain words (see `run_in`).
    let delete = r#"intern-action:{"type":"delete"}"#;
    let (prompts, replies, _) = run_in(&core, cwd, auto(), delete, None, zuse, chat).await;
    assert_eq!((prompts, replies), (2, vec!["No".into(); 2]));
}

/// The runtime's preparation check, as a cloud computer's note names it.
const WORKSPACE_WAIT: &str = "/usr/local/bin/zuse-cloud-runtime --data-dir '/var/lib/zuse/runtime' --workspace-id 'w1' --generation 3 --storage-incarnation-id 'disk-1' workspace-wait";

/// A computer running a cloud Intern's thread holds no Intern. Its link,
/// sealed into its launch, puts every chat there on the Intern's policy:
/// routine work and the runtime's own preparation never ask, and what is
/// hard to take back still reaches the owner as a question.
#[tokio::test]
async fn a_intern_thread_computer_runs_on_its_interns_policy() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    core.registry.register(Arc::new(Approvals(HarnessId::Zuse)));
    let cwd = dir.path().to_str().unwrap();
    let thread = |prompt: String| {
        let core = &core;
        async move {
            run_on(
                core,
                cwd,
                SandboxLevel::Auto,
                &prompt,
                Some("No"),
                HarnessId::Zuse,
            )
            .await
        }
    };
    // Before the link, the worker's computer is an ordinary chat: it asks.
    let (prompts, _, _) = thread("cmd:cargo build --release".into()).await;
    assert_eq!(prompts, 2);
    assert!(core.interns.thread_computer().is_none());

    core.interns
        .work_for(zuse_protocol::cloud_orchestration::InternThread {
            intern_id: "seo".into(),
            coordinator_chat_id: "intern-seo-0".into(),
            worker_chat_id: "intern-worker-1".into(),
            name: "Audit titles".into(),
        });
    for command in [WORKSPACE_WAIT, "cargo build --release", "cargo test -p api"] {
        let (prompts, replies, _) = thread(format!("cmd:{command}")).await;
        assert_eq!(
            (prompts, replies),
            (0, vec!["Yes".into(), "Yes".into()]),
            "{command}"
        );
    }
    // A message asking to ask first does not bring back routine prompts.
    let (prompts, _, _) = run_on(
        &core,
        cwd,
        SandboxLevel::WorkspaceWrite,
        "cmd:cargo build",
        Some("No"),
        HarnessId::Zuse,
    )
    .await;
    assert_eq!(prompts, 0);
    // Merging a pull request lands it on main: the owner decides (ZUSE-298).
    let (prompts, replies, _) = thread("cmd:gh pr merge 12 --squash".into()).await;
    assert_eq!((prompts, replies), (2, vec!["No".into(), "No".into()]));
    // A push to main goes to the owner, never silently either way.
    for command in ["git push origin main", "git push --force origin fix"] {
        let (prompts, replies, _) = thread(format!("cmd:{command}")).await;
        assert_eq!(
            (prompts, replies),
            (2, vec!["No".into(), "No".into()]),
            "{command}"
        );
        let (prompts, replies, _) = run_on(
            &core,
            cwd,
            SandboxLevel::Auto,
            &format!("cmd:{command}"),
            Some("Yes"),
            HarnessId::Zuse,
        )
        .await;
        assert_eq!(
            (prompts, replies),
            (2, vec!["Yes".into(), "Yes".into()]),
            "{command}"
        );
    }
}

/// A cloud computer's own preparation check is the runtime's step, not the
/// agent's: no chat asks about it, on any access level, while anything
/// added to it is an ordinary command again.
#[tokio::test]
async fn the_runtimes_own_preparation_check_never_asks() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    core.registry.register(Arc::new(Approvals(HarnessId::Zuse)));
    let cwd = dir.path().to_str().unwrap();
    let ask = |mode: SandboxLevel, command: String| {
        let core = &core;
        async move {
            run_on(
                core,
                cwd,
                mode,
                &format!("cmd:{command}"),
                Some("No"),
                HarnessId::Zuse,
            )
            .await
            .0
        }
    };
    // Unregistered, it is a command like any other.
    assert_eq!(
        ask(SandboxLevel::WorkspaceWrite, WORKSPACE_WAIT.into()).await,
        2
    );
    core.sessions
        .set_runtime_commands(vec![WORKSPACE_WAIT.into()])
        .unwrap();
    for mode in [SandboxLevel::WorkspaceWrite, SandboxLevel::Auto] {
        assert_eq!(ask(mode, WORKSPACE_WAIT.into()).await, 0, "{mode:?}");
        assert_eq!(
            ask(mode, format!(" {WORKSPACE_WAIT}\n")).await,
            0,
            "{mode:?}"
        );
        assert_eq!(
            ask(mode, format!("{WORKSPACE_WAIT}; rm -rf ~/code")).await,
            2,
            "{mode:?}"
        );
        assert_eq!(ask(mode, "cargo build".into()).await, 2, "{mode:?}");
    }
}

#[tokio::test]
async fn missing_or_unoffered_approval_answers_never_grant_access() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    let cwd = dir.path().to_str().unwrap();
    for label in ["yes", "Allow for everything", "", "Yes, always"] {
        let (prompts, replies, _) = run(
            &core,
            cwd,
            SandboxLevel::WorkspaceWrite,
            "tool",
            Some(label),
        )
        .await;
        assert_eq!(prompts, 2);
        assert_eq!(replies, ["No", "No"]);
    }
}

#[tokio::test]
async fn grants_bind_to_the_actual_runtime_even_when_request_harness_is_absent() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    core.registry
        .register(Arc::new(Approvals(HarnessId::Codex)));
    let cwd = dir.path().to_str().unwrap();
    let (prompts, replies, _) = run(
        &core,
        cwd,
        SandboxLevel::WorkspaceWrite,
        "tool",
        Some(permission::ALLOW_PROJECT),
    )
    .await;
    assert_eq!(prompts, 1);
    assert_eq!(replies, ["Yes", "Yes"]);
    let (prompts, replies, _) = run_on(
        &core,
        cwd,
        SandboxLevel::WorkspaceWrite,
        "tool",
        Some("No"),
        HarnessId::Codex,
    )
    .await;
    assert_eq!(prompts, 2);
    assert_eq!(replies, ["No", "No"]);
    core.shutdown().await;
}
