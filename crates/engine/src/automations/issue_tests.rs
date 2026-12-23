//! Issue triggers against a local plugin service holding fake Jira and Linear
//! accounts. Tool names, arguments and payloads follow the trackers' published
//! servers: Jira search and issue JSON from its REST v3 reference, including an
//! Atlassian document as the description.
use super::*;
use crate::{EngineCore, EngineProfile, HarnessRegistry, issue_tracker::IssueTools};
use axum::{Json, Router, extract::State as Shared, http::StatusCode, routing::post};
use serde_json::{Value, json};
use zuse_plugins::{PluginClient, PluginCredential, PluginCredentials, PluginError};
use zuse_protocol::{AgentEvent, ChatConfig, HarnessId, plugins::PluginToolRequest};
use zuse_providers::mock::MockHarness;

#[derive(Clone)]
struct Issue {
    key: &'static str,
    title: &'static str,
    mine: bool,
    labels: Vec<&'static str>,
    status: &'static str,
    comments: Vec<String>,
}
fn issue(key: &'static str, title: &'static str) -> Issue {
    Issue {
        key,
        title,
        mine: false,
        labels: vec![],
        status: "To Do",
        comments: vec![],
    }
}
#[derive(Default)]
struct Account {
    signed_out: bool,
    /// The next comment is stored but its reply is lost.
    lose_reply: bool,
    jira: Vec<Issue>,
    linear: Vec<Issue>,
    calls: Vec<(String, Value)>,
}
type Fake = Arc<Mutex<Account>>;
fn with<T>(fake: &Fake, change: impl FnOnce(&mut Account) -> T) -> T {
    change(&mut fake.lock().unwrap())
}

fn schema(tool: &str) -> Value {
    let names: &[&str] = match tool {
        "searchJiraIssuesUsingJql" => &["cloudId", "jql", "maxResults", "nextPageToken", "fields"],
        "getJiraIssue" => &["cloudId", "issueIdOrKey", "fields"],
        "addCommentToJiraIssue" => &["cloudId", "issueIdOrKey", "commentBody"],
        "getTransitionsForJiraIssue" => &["cloudId", "issueIdOrKey"],
        "transitionJiraIssue" => &["cloudId", "issueIdOrKey"],
        "list_issues" => &[
            "assignee",
            "label",
            "state",
            "team",
            "updatedAt",
            "limit",
            "cursor",
            "orderBy",
        ],
        "get_issue" => &["id"],
        "list_comments" => &["issueId"],
        "save_comment" => &["issueId", "body"],
        "save_issue" => &["id", "state"],
        _ => &[],
    };
    let mut properties: serde_json::Map<String, Value> = names
        .iter()
        .map(|name| (name.to_string(), json!({"type":"string"})))
        .collect();
    if tool == "transitionJiraIssue" {
        properties.insert("transition".into(), json!({"type":"object"}));
    }
    json!({"name":tool,"inputSchema":{"type":"object","properties":properties}})
}
fn jira_json(issue: &Issue, whole: bool) -> Value {
    let mut fields = json!({
        "summary": issue.title,
        "labels": issue.labels,
        "status": {"name": issue.status, "statusCategory": {"key": "new"}},
    });
    if whole {
        fields["description"] = json!({"type":"doc","version":1,"content":[
            {"type":"paragraph","content":[{"type":"text","text":"Steps to reproduce"}]},
            {"type":"paragraph","content":[{"type":"text","text":"Open the last step"}]}]});
        fields["comment"] = json!({"comments": issue.comments.iter().enumerate().map(|(n, body)| json!({
            "id": n.to_string(), "author": {"displayName":"Ana Silva"}, "created": format!("2026-12-01T10:00:0{n}.000+0000"),
            "body": {"type":"doc","version":1,"content":[{"type":"paragraph","content":[{"type":"text","text":body}]}]}
        })).collect::<Vec<_>>()});
        fields["issuelinks"] = json!([{"type":{"name":"Blocks","inward":"is blocked by","outward":"blocks"},
            "outwardIssue":{"key":"WEB-99","fields":{"summary":"Release"}}}]);
    }
    json!({"id":"10001","key":issue.key,"self":"https://api.atlassian.com/ex/jira/site-1/rest/api/3/issue/10001","fields":fields})
}
fn linear_json(issue: &Issue) -> Value {
    json!({"id":issue.key,"title":issue.title,"description":"It breaks","status":issue.status,"labels":issue.labels,
        "url":format!("https://linear.app/acme/issue/{}", issue.key),"attachments":[{"title":"Trace","url":"https://example.com/trace"}]})
}
fn answer(
    account: &mut Account,
    tool: &str,
    arguments: &Value,
) -> std::result::Result<Value, String> {
    let of = |name: &str| arguments[name].as_str().unwrap_or_default().to_owned();
    fn find<'a>(all: &'a mut [Issue], key: &str) -> std::result::Result<&'a mut Issue, String> {
        all.iter_mut()
            .find(|i| i.key == key)
            .ok_or_else(|| "Issue does not exist or you do not have permission to see it.".into())
    }
    Ok(match tool {
        "getAccessibleAtlassianResources" => {
            json!([{"id":"site-1","url":"https://acme.atlassian.net","name":"acme","scopes":["read:jira-work"]}])
        }
        "searchJiraIssuesUsingJql" => {
            assert_eq!(of("cloudId"), "site-1");
            let jql = of("jql");
            let quoted = |v: &str| jql.contains(&format!("\"{v}\""));
            let issues: Vec<_> = account
                .jira
                .iter()
                .filter(|i| !jql.contains("currentUser()") || i.mine)
                .filter(|i| !jql.contains("labels in") || i.labels.iter().any(|l| quoted(l)))
                .filter(|i| !jql.contains("status in") || quoted(i.status))
                .filter(|i| !jql.contains("project in") || quoted(i.key.split('-').next().unwrap()))
                .map(|i| jira_json(i, false))
                .collect();
            json!({"isLast":true,"issues":issues})
        }
        "getJiraIssue" => jira_json(find(&mut account.jira, &of("issueIdOrKey"))?, true),
        "addCommentToJiraIssue" => {
            find(&mut account.jira, &of("issueIdOrKey"))?
                .comments
                .push(of("commentBody"));
            json!({"id":"1"})
        }
        "getTransitionsForJiraIssue" => {
            json!({"transitions":[{"id":"21","name":"Start work","to":{"name":"In Progress"}},{"id":"31","name":"Ask","to":{"name":"In Review"}}]})
        }
        "transitionJiraIssue" => {
            find(&mut account.jira, &of("issueIdOrKey"))?.status =
                match arguments["transition"]["id"].as_str() {
                    Some("21") => "In Progress",
                    Some("31") => "In Review",
                    _ => return Err("Bad transition".into()),
                };
            json!({"ok":true})
        }
        "list_issues" => {
            let issues: Vec<_> = account
                .linear
                .iter()
                .filter(|i| of("assignee") != "me" || i.mine)
                .filter(|i| of("label").is_empty() || i.labels.contains(&of("label").as_str()))
                .filter(|i| of("state").is_empty() || i.status == of("state"))
                .map(linear_json)
                .collect();
            json!({"issues":issues,"hasNextPage":false})
        }
        "get_issue" => linear_json(find(&mut account.linear, &of("id"))?),
        "list_comments" => {
            let issue = find(&mut account.linear, &of("issueId"))?;
            json!({"comments":issue.comments.iter().map(|body| json!({"id":"c","body":body,"author":{"name":"Ana"},"createdAt":"2026-12-01"})).collect::<Vec<_>>()})
        }
        "save_comment" => {
            find(&mut account.linear, &of("issueId"))?
                .comments
                .push(of("body"));
            json!({"id":"c"})
        }
        "save_issue" => {
            find(&mut account.linear, &of("id"))?.status = match of("state").as_str() {
                "In Progress" => "In Progress",
                _ => return Err("Unknown state".into()),
            };
            json!({"id":of("id")})
        }
        other => return Err(format!("Unknown tool {other}")),
    })
}
async fn serve(
    Shared(fake): Shared<Fake>,
    Json(request): Json<PluginToolRequest>,
) -> (StatusCode, Json<Value>) {
    const JIRA: [&str; 6] = [
        "getAccessibleAtlassianResources",
        "searchJiraIssuesUsingJql",
        "getJiraIssue",
        "addCommentToJiraIssue",
        "getTransitionsForJiraIssue",
        "transitionJiraIssue",
    ];
    const LINEAR: [&str; 5] = [
        "list_issues",
        "get_issue",
        "list_comments",
        "save_comment",
        "save_issue",
    ];
    let mut account = fake.lock().unwrap();
    let ok = |value| (StatusCode::OK, Json(value));
    match request {
        PluginToolRequest::List => ok(json!([
            {"connectionId":"c-jira","pluginId":"atlassian","label":"Atlassian Rovo","owner":"personal"},
            {"connectionId":"c-linear","pluginId":"linear","label":"Linear","owner":"personal"}])),
        PluginToolRequest::Search { query } => {
            let (prefix, tools): (_, &[&str]) = match query.as_str() {
                "Linear" => ("tools.linear.user.c-linear.", &LINEAR),
                _ => ("tools.atlassian.user.c-jira.", &JIRA),
            };
            ok(Value::Array(
                tools
                    .iter()
                    .map(|tool| json!({"address":format!("{prefix}{tool}"),"description":tool}))
                    .collect(),
            ))
        }
        PluginToolRequest::Schema { address } => ok(schema(address.rsplit('.').next().unwrap())),
        PluginToolRequest::Call { address, arguments } => {
            if account.signed_out {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({"error":"plugin_needs_auth"})),
                );
            }
            let tool = address.rsplit('.').next().unwrap();
            let arguments = Value::Object(arguments);
            account.calls.push((tool.into(), arguments.clone()));
            let result = answer(&mut account, tool, &arguments);
            if tool.contains("omment")
                && tool != "list_comments"
                && std::mem::take(&mut account.lose_reply)
            {
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({"error":"plugin_unreachable"})),
                );
            }
            ok(match result {
                Ok(value) => json!({"content":[{"type":"text","text":value.to_string()}]}),
                Err(text) => json!({"isError":true,"content":[{"type":"text","text":text}]}),
            })
        }
        _ => (StatusCode::BAD_REQUEST, Json(json!({}))),
    }
}
struct Me;
#[async_trait::async_trait]
impl PluginCredentials for Me {
    async fn current(&self) -> std::result::Result<PluginCredential, PluginError> {
        Ok(PluginCredential {
            subject: "me".into(),
            access_token: "token".into(),
        })
    }
}
struct Connected(PluginClient);
#[async_trait::async_trait]
impl IssueTools for Connected {
    async fn request(&self, request: &PluginToolRequest) -> anyhow::Result<Value> {
        Ok(self.0.tools(request, true, &Default::default()).await?)
    }
}

struct Setup {
    fake: Fake,
    core: EngineCore,
    service: Automations,
    root: tempfile::TempDir,
}
async fn setup() -> Setup {
    let fake = Fake::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/v1/plugins/tools", post(serve))
        .with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let root = tempfile::tempdir().unwrap();
    let registry = Arc::new(HarnessRegistry::new());
    registry.register(Arc::new(MockHarness {
        script: vec![
            AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock".into(),
                tools: vec![],
                cwd: "/tmp".into(),
                session_id: "session".into(),
                assistant_message_id: "assistant".into(),
            },
            AgentEvent::ToolCall {
                id: "pr".into(),
                call: zuse_protocol::ToolCall::Exec {
                    command: "gh pr create --fill".into(),
                },
            },
            AgentEvent::ToolResult {
                id: "pr".into(),
                output: Some("https://github.com/acme/web/pull/12".into()),
                is_error: false,
                diff: None,
            },
            AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("session".into()),
            },
        ],
    }));
    let core = EngineCore::assemble_with_profile(
        EngineProfile::local(&root.path().join("engine")).unwrap(),
        registry,
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let project = root.path().join("project");
    std::fs::create_dir(&project).unwrap();
    core.workspace
        .create_space(
            "project",
            &core.device_id,
            project.to_str().unwrap(),
            None,
            false,
        )
        .unwrap();
    let client = PluginClient::new(&origin, Arc::new(Me)).await.unwrap();
    let service = open(&core, &root, Arc::new(Connected(client)));
    Setup {
        fake,
        core,
        service,
        root,
    }
}
fn open(core: &EngineCore, root: &tempfile::TempDir, tools: Arc<dyn IssueTools>) -> Automations {
    let service = Automations::open(
        &root.path().join("rules"),
        core.workspace.clone(),
        core.doc_host.clone(),
        core.sessions.clone(),
    )
    .unwrap();
    service.set_issue_services(IssueServices {
        tools,
        uploads: core.uploads.clone(),
        links: None,
        scope: zuse_protocol::WorkspaceScope::Local,
    });
    service
}
impl Setup {
    async fn save(&self, tag: &str, rules: Value) -> Automation {
        let mut trigger = rules;
        trigger["_tag"] = json!(tag);
        self.service
            .save(AutomationSave {
                id: None,
                expected_revision: None,
                config: AutomationConfig {
                    project_id: "project".into(),
                    name: "My issues".into(),
                    description: String::new(),
                    enabled: true,
                    triggers: vec![serde_json::from_value(trigger).unwrap()],
                    action: AutomationAction::NewSession,
                    session_id: None,
                    intern_id: None,
                    worktree: false,
                    reuse_session: false,
                    prompt: "Work on the attached issue.".into(),
                    agent: ChatConfig {
                        plan: false,
                        harness: HarnessId::Mock,
                        model: None,
                        reasoning: None,
                        model_options: Default::default(),
                        sandbox: SandboxLevel::WorkspaceWrite,
                    },
                    queue: Default::default(),
                    rate_limit: Default::default(),
                    notifications: vec![],
                    cloud_machine: None,
                    only_when_new: false,
                },
            })
            .await
            .unwrap()
    }
    /// The next look, without waiting for its turn.
    async fn look(&self) {
        self.service.inner.issues.make_due();
        self.service.issue_tick().await;
    }
    /// Run queued work until `id`'s newest run ends, then answer its issue.
    async fn settle(&self, id: &str) -> AutomationRun {
        let run = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                self.service.tick().await.unwrap();
                let run = self.service.runs(id, 1).pop().unwrap();
                if run.status.terminal() {
                    return run;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the run should end");
        self.look().await;
        run
    }
    /// Look again until the tracker holds what a run owes it.
    async fn until(&self, done: impl Fn(&Account) -> bool) {
        for _ in 0..200 {
            if with(&self.fake, |a| done(a)) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            self.look().await;
        }
        with(&self.fake, |a| {
            let comments = |all: &[Issue]| -> Vec<Vec<String>> {
                all.iter().map(|i| i.comments.clone()).collect()
            };
            panic!("still {:?} {:?}", comments(&a.jira), comments(&a.linear))
        });
    }
    fn problem(&self, id: &str) -> Option<String> {
        self.service.get(id).unwrap().problem
    }
}

#[tokio::test]
async fn an_assigned_jira_issue_starts_one_chat_with_the_issue_attached_and_answers_it() {
    let s = setup().await;
    with(&s.fake, |a| {
        let mut old = issue("WEB-1", "Already mine");
        old.mine = true;
        let mut other = issue("OPS-1", "Another project");
        other.mine = true;
        a.jira = vec![old, issue("WEB-7", "Checkout fails"), other];
    });
    let a = s
        .save(
            "jira",
            json!({"events":["assigned"],"projects":["WEB"],"startStatus":"In Progress","reviewStatus":"In Review"}),
        )
        .await;
    s.look().await;
    assert!(
        s.service.runs(&a.id, 10).is_empty(),
        "issues that already matched start nothing"
    );
    with(&s.fake, |a| {
        a.jira[1].mine = true;
        a.jira[1].comments.push("Happens on Safari".into());
    });
    s.look().await;
    s.look().await;
    assert_eq!(s.service.runs(&a.id, 10).len(), 1, "one chat per issue");
    let run = s.settle(&a.id).await;
    assert_eq!(run.source, "jira");
    let chat = s.core.workspace.chat(&run.chat_id).unwrap().unwrap();
    assert_eq!(chat.title.as_deref(), Some("WEB-7 Checkout fails"));

    let request = s.core.sessions.last_request(&run.chat_id).unwrap();
    assert!(request.prompt.starts_with("Work on the attached issue."));
    let sent = zuse_protocol::message_attachments::parse(&request.prompt);
    assert_eq!(sent.attachments[0].name, "WEB-7.md");
    let file = std::fs::read_to_string(&sent.attachments[0].path).unwrap();
    for part in [
        "# WEB-7 Checkout fails",
        "https://acme.atlassian.net/browse/WEB-7",
        "Steps to reproduce\n\nOpen the last step",
        "Ana Silva",
        "Happens on Safari",
        "blocks WEB-99 Release",
    ] {
        assert!(file.contains(part), "{part} missing from\n{file}");
    }

    s.until(|a| a.jira[1].status == "In Review").await;
    s.look().await;
    with(&s.fake, |a| {
        let web = &a.jira[1];
        assert_eq!(web.comments.len(), 3, "{:?}", web.comments);
        assert!(web.comments[1].contains(&format!("zuse://open/chat/{}", run.chat_id)));
        assert!(web.comments[2].contains("https://github.com/acme/web/pull/12"));
        assert_eq!(web.status, "In Review");
    });
    assert_eq!(s.problem(&a.id), None);
}

#[tokio::test]
async fn linear_labels_and_statuses_start_chats_and_write_back_can_be_turned_off() {
    let s = setup().await;
    with(&s.fake, |a| {
        a.linear = vec![issue("ENG-1", "Slow page"), issue("ENG-2", "Broken link")]
    });
    let loud = s
        .save(
            "linear",
            json!({"events":["labeled"],"labels":["agent"],"startStatus":"In Progress"}),
        )
        .await;
    let quiet = s
        .save(
            "linear",
            json!({"events":["status"],"statuses":["Ready"],"comment":false}),
        )
        .await;
    s.look().await;
    with(&s.fake, |a| {
        a.linear[0].labels.push("agent");
        a.linear[1].status = "Ready";
    });
    s.look().await;
    assert_eq!(s.settle(&loud.id).await.source, "linear");
    s.settle(&quiet.id).await;
    s.until(|a| a.linear[0].comments.len() == 2).await;
    with(&s.fake, |a| {
        assert_eq!(a.linear[0].comments.len(), 2);
        assert_eq!(a.linear[0].status, "In Progress");
        assert!(a.linear[1].comments.is_empty());
        assert_eq!(a.linear[1].status, "Ready");
    });
    assert_eq!(s.service.runs(&loud.id, 10).len(), 1);
    assert_eq!(s.service.runs(&quiet.id, 10).len(), 1);
}

#[tokio::test]
async fn a_signed_out_account_is_reported_and_missed_issues_arrive_after_reconnecting() {
    let s = setup().await;
    with(&s.fake, |a| a.jira = vec![issue("WEB-7", "Checkout fails")]);
    let a = s.save("jira", json!({"events":["assigned"]})).await;
    s.look().await;
    with(&s.fake, |a| {
        a.signed_out = true;
        a.jira[0].mine = true;
    });
    s.look().await;
    assert!(s.problem(&a.id).unwrap().contains("sign in again"));
    assert!(s.service.runs(&a.id, 10).is_empty());
    with(&s.fake, |a| a.signed_out = false);
    s.look().await;
    assert_eq!(s.problem(&a.id), None);
    assert_eq!(s.service.runs(&a.id, 10).len(), 1);
    // Signing out before the answer keeps it owed rather than losing it.
    with(&s.fake, |a| a.signed_out = true);
    s.settle(&a.id).await;
    assert!(s.problem(&a.id).unwrap().contains("sign in again"));
    with(&s.fake, |a| a.signed_out = false);
    s.until(|a| a.jira[0].comments.len() == 2).await;
    with(&s.fake, |a| assert_eq!(a.jira[0].comments.len(), 2));
    assert_eq!(s.problem(&a.id), None);
}

#[tokio::test]
async fn a_restart_or_a_lost_reply_repeats_neither_the_chat_nor_the_comment() {
    let s = setup().await;
    with(&s.fake, |a| a.jira = vec![issue("WEB-7", "Checkout fails")]);
    let a = s.save("jira", json!({"events":["assigned"]})).await;
    s.look().await;
    with(&s.fake, |a| {
        a.jira[0].mine = true;
        a.lose_reply = true;
    });
    s.look().await;
    s.settle(&a.id).await;
    let tools = s.service.issue_tools_for_test();
    let again = Setup {
        service: open(&s.core, &s.root, tools),
        ..s
    };
    again.until(|a| a.jira[0].comments.len() == 2).await;
    again.look().await;
    assert_eq!(again.service.runs(&a.id, 10).len(), 1);
    with(&again.fake, |a| {
        assert_eq!(a.jira[0].comments.len(), 2, "{:?}", a.jira[0].comments)
    });
}

#[tokio::test]
async fn a_pasted_link_or_key_reads_the_issue_from_the_tracker_that_has_it() {
    let s = setup().await;
    with(&s.fake, |a| {
        a.jira = vec![issue("WEB-7", "Checkout fails")];
        a.linear = vec![issue("ENG-1", "Slow page")];
    });
    let found = s
        .service
        .issue("https://acme.atlassian.net/browse/WEB-7")
        .await
        .unwrap();
    assert_eq!(
        (found.key.as_str(), found.file_name.as_str()),
        ("WEB-7", "WEB-7.md")
    );
    assert!(found.text.contains("Steps to reproduce"));
    assert_eq!(s.service.issue("ENG-1").await.unwrap().title, "Slow page");
    assert!(s.service.issue("WEB-8").await.is_err());
    assert!(s.service.issue("please look at WEB-7").await.is_err());
}

#[tokio::test]
async fn cloud_registration_leaves_out_triggers_the_engine_watches_itself() {
    let s = setup().await;
    s.save("jira", json!({"events":["assigned"]})).await;
    assert_eq!(
        s.service.snapshot().definitions[0].triggers,
        vec![AutomationTrigger::Manual {}]
    );
}
