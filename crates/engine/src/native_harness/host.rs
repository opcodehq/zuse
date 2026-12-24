use super::{
    Models, failure,
    image_snapshots::{Entries, Kind},
    pr_review,
};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use zuse_harness::{
    native_tools::{
        ApprovalRequest, NativeCallbacks, PlanStep,
        permission::{self, RuntimeMode, Verdict},
        sandboxed,
    },
    processes::{ProcessNotice, ProcessNotifier},
    *,
};
use zuse_protocol::{RunRequest, UserInputAnswer, UserInputQuestion};
use zuse_providers::{HarnessError, RunControls};
pub(super) fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}
pub(super) type Input =
    Arc<dyn Fn(Vec<UserInputQuestion>) -> oneshot::Receiver<Vec<UserInputAnswer>> + Send + Sync>;
pub(super) struct Callbacks {
    pub input: Input,
    attached_images: Snapshots,
    attached_files: Snapshots,
}
/// The very bytes admitted as attachments, not authority to reopen their
/// paths later. Replacing a file or symlink cannot widen this.
struct Snapshots {
    kind: Kind,
    entries: Mutex<Entries>,
    manifest: OnceLock<PathBuf>,
}
impl Snapshots {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            entries: Mutex::default(),
            manifest: OnceLock::new(),
        }
    }
    fn restore(&self, path: PathBuf) -> Result<(), Error> {
        let restored = super::image_snapshots::load(self.kind, &path)?;
        self.manifest.set(path).map_err(|_| Error::Storage)?;
        *lock(&self.entries) = restored;
        Ok(())
    }
    fn get(&self, path: &str) -> Option<Image> {
        lock(&self.entries)
            .iter()
            .find(|(authorized, _)| authorized == path)
            .map(|(_, snapshot)| snapshot.clone())
    }
    fn authorize(&self, admitted: &[(String, Image)]) -> Result<(), Error> {
        if admitted.is_empty() {
            return Ok(());
        }
        let mut entries = lock(&self.entries);
        let mut next = entries.clone();
        for (path, snapshot) in admitted {
            next.retain(|(previous, _)| previous != path);
            next.push_back((path.clone(), snapshot.clone()));
            // Bound retained encoded bytes and entry count across a warm
            // conversation's many turns. Eviction revokes only tool rereads;
            // an image's inline message remains in durable history.
            while next.len() > super::image_snapshots::MAX_ENTRIES
                || next
                    .iter()
                    .map(|(_, snapshot)| snapshot.data.len())
                    .sum::<usize>()
                    > super::image_snapshots::MAX_BYTES
            {
                next.pop_front();
            }
        }
        if let Some(path) = self.manifest.get() {
            super::image_snapshots::save(self.kind, path, &next)?;
        }
        *entries = next;
        Ok(())
    }
}
impl Callbacks {
    fn new(input: Input) -> Self {
        Self {
            input,
            attached_images: Snapshots::new(Kind::Image),
            attached_files: Snapshots::new(Kind::File),
        }
    }
    /// Configure only from RootStore::directory while its lease is held.
    pub fn restore_attachments(&self, directory: &std::path::Path) -> Result<(), Error> {
        self.attached_images
            .restore(directory.join("image-attachments.json"))?;
        self.attached_files
            .restore(directory.join("file-attachments.json"))
    }
    pub fn authorize(&self, attachments: &super::runtime::Attachments) -> Result<(), Error> {
        self.attached_images.authorize(&attachments.images)?;
        self.attached_files.authorize(&attachments.files)
    }
    async fn ask(
        &self,
        question: UserInputQuestion,
        context: &ToolContext,
    ) -> Result<Vec<String>, Error> {
        let id = question.id.clone();
        let reply = (self.input)(vec![question]);
        tokio::select! {biased;_=context.cancel.cancelled()=>Err(Error::Interrupted),reply=reply=>{
            reply.map_err(|_| Error::Interrupted)?.into_iter().find(|answer| answer.question_id == id).map(|answer| answer.labels).ok_or(Error::Interrupted)
        }}
    }
}
#[async_trait]
impl NativeCallbacks for Callbacks {
    fn attached_image(&self, path: &str) -> Option<Image> {
        self.attached_images.get(path)
    }
    fn attached_file(&self, path: &str) -> Option<Image> {
        self.attached_files.get(path)
    }
    fn approvals(&self) -> bool {
        true
    }
    fn questions(&self) -> bool {
        true
    }
    fn plans(&self) -> bool {
        true
    }
    async fn approve(&self, request: ApprovalRequest, context: ToolContext) -> Result<bool, Error> {
        let question = UserInputQuestion {
            approval_prompt: None,
            approval: Some({
                let mut approval = zuse_protocol::permission::ToolApproval::new(
                    format!("zuse:{}", request.tool),
                    request.input.clone(),
                    "Allow once",
                    "Deny",
                );
                approval.force_prompt = request
                    .path
                    .as_ref()
                    .is_some_and(|path| permission::sensitive(path));
                approval
            }),
            id: format!("{}:{}", context.agent_id, context.call_id),
            header: "Permission".into(),
            question: if request.tool == sandboxed::TOOL {
                let (title, reason) =
                    crate::command_sandbox::prompt(&request.input).unwrap_or_default();
                let command = request.input["command"].as_str().unwrap_or_default();
                format!("{title}\n{reason}\n{command}")
            } else {
                format!(
                    "Allow {}?\n{}",
                    request.tool,
                    request
                        .input
                        .to_string()
                        .chars()
                        .take(8000)
                        .collect::<String>()
                )
            },
            options: vec!["Allow once".into(), "Deny".into()],
            multi_select: false,
            prefill: None,
            multiline: false,
        };
        Ok(self.ask(question, &context).await? == ["Allow once"])
    }
    async fn question(
        &self,
        question: String,
        options: Option<Vec<String>>,
        context: ToolContext,
    ) -> Result<String, Error> {
        self.ask(
            UserInputQuestion {
                approval_prompt: None,
                approval: None,
                id: format!("{}:{}", context.agent_id, context.call_id),
                header: "Question".into(),
                question,
                options: options.unwrap_or_default(),
                multi_select: false,
                prefill: None,
                multiline: true,
            },
            &context,
        )
        .await
        .map(|labels| labels.join("\n"))
    }
    async fn secret(&self, input: Value, context: ToolContext) -> Result<String, Error> {
        crate::secret_broker::execute(input, context.clone(), |question| {
            self.ask(question, &context)
        })
        .await
    }
    async fn plan(&self, _: Vec<PlanStep>, _: ToolContext) -> Result<(), Error> {
        Ok(())
    }
}
pub(super) struct Notices(pub OnceLock<WeakEngine>);
#[async_trait]
impl ProcessNotifier for Notices {
    async fn notify(&self, notice: ProcessNotice) -> Result<(), Error> {
        let engine = self
            .0
            .get()
            .and_then(WeakEngine::upgrade)
            .ok_or(Error::Storage)?;
        engine
            .notify_process(
                notice.id,
                &notice.agent_id,
                [
                    format!("{}: {} ({:?})", notice.kind, notice.label, notice.status),
                    notice.blocked.unwrap_or_default(),
                ]
                .join("\n")
                .trim_end()
                .into(),
            )
            .await
    }
}
pub(super) fn mode(request: &RunRequest) -> RuntimeMode {
    if request.auto_approves_tools() {
        RuntimeMode::FullAccess
    } else if request.sandbox.automatic_review() {
        RuntimeMode::Auto
    } else {
        RuntimeMode::ApprovalRequired
    }
}
pub(super) fn permission_mode(request: &RunRequest) -> PermissionMode {
    if request.plan {
        PermissionMode::Plan
    } else {
        PermissionMode::Default
    }
}
fn category(name: &str) -> ToolCategory {
    if name == pr_review::TOOL {
        return ToolCategory::Network;
    }
    if matches!(
        name,
        "whoami"
            | "list_devices"
            | "list_projects"
            | "list_harnesses"
            | "list_models"
            | "list_chats"
            | "get_chat"
            | "read_chat"
            | "wait_for_turn"
            | "device_list"
            | "device_screenshot"
            | "plugins_list"
            | "plugins_search"
            | "plugins_schema"
            | "intern_issue"
            | "intern_digest"
            | "intern_events"
            | "intern_files"
    ) {
        ToolCategory::Read
    } else {
        ToolCategory::Delegate
    }
}
fn application_verdict(
    runtime: RuntimeMode,
    mode: PermissionMode,
    name: &str,
    input: &Value,
) -> Verdict {
    use zuse_protocol::interns::{InternAction, InternCommand};

    // The RPC layer still enforces actor and board ownership. Decode with
    // the same schema as execution, including JSON-encoded actions. What is
    // left to ask still passes the session's policy for Intern chats
    // (`interns/autonomy.rs`) before it reaches anyone.
    if runtime == RuntimeMode::Auto && mode != PermissionMode::Plan {
        let routine = match name {
            "intern_acknowledge" | pr_review::TOOL => true,
            // The owner turns automations on; the cloud bounds Slack posts.
            "intern_automation" | "intern_slack" | "intern_discord" | "team_memory" => true,
            "intern_command" => {
                serde_json::from_value::<InternCommand>(input.clone()).is_ok_and(|command| {
                    match command.action {
                        // Drive writes are versioned and scoped to this Intern.
                        // Keep changes to standing user and worker rules explicit.
                        InternAction::WriteFile { path, .. } => !matches!(
                            path.as_str(),
                            "AGENTS.md" | "WORKERS.md" | "INSTRUCTIONS.md" | "SOUL.md"
                        ),
                        // Delegation is restricted to the board's repositories.
                        // Automatic follow-ups also enforce the board's limit.
                        InternAction::Delegate { .. }
                        | InternAction::MessageWorker {
                            automatic: true, ..
                        }
                        | InternAction::Create { .. }
                        | InternAction::CreateFolder { .. }
                        | InternAction::Consult { .. }
                        | InternAction::TrackWork { .. }
                        | InternAction::RecordDecision { .. }
                        | InternAction::CreateIssue { .. }
                        | InternAction::EditIssue { .. }
                        | InternAction::CommentIssue { .. }
                        | InternAction::LinkIssueThread { .. }
                        | InternAction::UnlinkIssueThread { .. }
                        | InternAction::LinkIssuePullRequest { .. }
                        | InternAction::UnlinkIssuePullRequest { .. }
                        | InternAction::CloseIssue { .. }
                        | InternAction::AskUser { .. } => true,
                        _ => false,
                    }
                })
            }
            _ => false,
        };
        if routine {
            return Verdict::Allow;
        }
    }
    permission::decide(runtime, mode, category(name), false, true)
}

fn application_output(name: &str, value: Value) -> ToolOutput {
    if zuse_mcp::simulators::image_content(name, &value).is_some() {
        ToolOutput::Content {
            r#type: "content".into(),
            value: vec![ImageContent {
                r#type: "file".into(),
                media_type: "image/png".into(),
                data: ImageData {
                    r#type: "data".into(),
                    data: value["data"].as_str().unwrap().into(),
                },
            }],
        }
    } else {
        ToolOutput::Text(value.to_string())
    }
}

// The coordinator may answer and acknowledge the owner request in one
// response. A subsequent empty completion has nothing left to add. Only
// accept the immediately preceding exchange, never a prior turn or a batch.
fn acknowledged_reply(messages: &[Message]) -> Option<String> {
    const ACK: &str = "zuse_intern_acknowledge";
    let [.., answer, receipt] = messages else {
        return None;
    };
    if answer.role != Role::Assistant || receipt.role != Role::Tool {
        return None;
    }
    let [result] = receipt.content.as_array()?.as_slice() else {
        return None;
    };
    let parts = answer.content.as_array()?;
    let mut calls = parts.iter().filter(|part| part["type"] == "tool-call");
    let call = calls.next()?;
    if calls.next().is_some()
        || call["toolName"] != ACK
        || result["type"] != "tool-result"
        || result["toolName"] != ACK
        || result["toolCallId"] != call["toolCallId"].as_str()?
        || result["output"]["type"] != "text"
        || serde_json::from_str::<Value>(result["output"]["value"].as_str()?).ok()?["ok"] != true
    {
        return None;
    }
    let text: String = parts
        .iter()
        .filter(|part| part["type"] == "text")
        .filter_map(|part| part["text"].as_str())
        .collect();
    (!text.trim().is_empty()).then_some(text)
}

pub(super) struct Application {
    pub models: Arc<dyn Models>,
    pub events: mpsc::Sender<Event>,
    pub stop: CancellationToken,
    pub overflow: AtomicBool,
    pub callbacks: Arc<Callbacks>,
    pub mode: Arc<Mutex<RuntimeMode>>,
    pub tools: Option<Arc<zuse_mcp::Tools>>,
    pub cwd: PathBuf,
    pub uploads: crate::Uploads,
}
#[async_trait]
impl Host for Application {
    fn replay_safe(&self, name: &str) -> bool {
        // The harness verifies the saved call signature before recovery.
        // Acknowledgements set a flag. Intern commands require a stable
        // commandId and atomically store their input and result with the
        // mutation. RPC returns that receipt or rejects a changed payload.
        let Some(tool @ ("intern_acknowledge" | "intern_command")) = name
            .strip_prefix("zuse_")
            .map(|name| zuse_protocol::interns::legacy::current_tool(name).unwrap_or(name))
        else {
            return false;
        };
        self.tools.as_ref().is_some_and(|tools| tools.has(tool))
    }
    fn tools(&self) -> Tools {
        let mut definitions = self
            .tools
            .as_ref()
            .map(|tools| {
                tools
                    .list()
                    .into_iter()
                    .map(|tool| {
                        (
                            format!("zuse_{}", tool.name),
                            ToolDefinition {
                                description: tool.description.into(),
                                parameters: tool.input_schema,
                                category: category(tool.name),
                            },
                        )
                    })
                    .collect()
            })
            .unwrap_or_else(BTreeMap::new);
        if definitions.contains_key("zuse_intern_issue") {
            definitions.insert(format!("zuse_{}", pr_review::TOOL), pr_review::definition());
        }
        definitions.insert("zuse_read_upload".into(), ToolDefinition { description: "Read a file uploaded to this profile. Text is decoded; binary data is a bounded base64 chunk. Continue with nextOffset when done is false.".into(), parameters: json!({"type":"object","properties":{"path":{"type":"string"},"offset":{"type":"integer","minimum":0}},"required":["path"],"additionalProperties":false}), category: ToolCategory::Read });
        definitions
    }
    async fn load(&self) -> Result<Option<Checkpoint>, Error> {
        Err(Error::Storage)
    }
    async fn save(&self, _: &Checkpoint) -> Result<(), Error> {
        Err(Error::Storage)
    }
    fn coordinator(&self) -> bool {
        self.tools
            .as_ref()
            .is_some_and(|tools| tools.has("intern_issue"))
    }
    async fn instructions(&self) -> Result<String, Error> {
        let mut result = String::new();
        for name in ["AGENTS.md", "CLAUDE.md"] {
            let path = self.cwd.join(name);
            let mut options = tokio::fs::OpenOptions::new();
            options.read(true);
            #[cfg(unix)]
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            let Ok(file) = options.open(path).await else {
                continue;
            };
            if !file.metadata().await.map_err(|_| Error::Storage)?.is_file() {
                continue;
            }
            use tokio::io::AsyncReadExt;
            let mut text = String::new();
            file.take(128 * 1024)
                .read_to_string(&mut text)
                .await
                .map_err(|_| Error::Storage)?;
            result.push_str(&format!("\nRepository instructions ({name}):\n{text}\n"));
        }
        if self.coordinator() {
            result.push_str("\nFor public GitHub PR checks use zuse_intern_review_pr. Never use shell as a fallback.\n");
        }
        Ok(result)
    }
    async fn model(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        let history = (input.purpose == RequestPurpose::Agent && input.agent_id == input.root_id)
            .then(|| input.messages.clone());
        let response = self.models.request(input).await;
        if let Err(Error::Model { code, status: None }) = &response
            && code == "empty_model_response"
            && let Some(history) = history
            && let Some(text) = acknowledged_reply(&history)
        {
            // The answer is already streamed and persisted. Supply only
            // the turn summary without replaying text or the tool.
            return Ok(ModelOutput {
                text,
                messages: vec![],
                calls: vec![],
                usage: Usage::default(),
            });
        }
        response
    }
    async fn execute(
        &self,
        name: &str,
        input: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, Error> {
        let name = name
            .strip_prefix("zuse_")
            .ok_or_else(|| Error::Tool("Unknown application tool".into()))?;
        // Calls journaled before Zappers were renamed Interns use `zapper_*`.
        let name = zuse_protocol::interns::legacy::current_tool(name).unwrap_or(name);
        if name == "read_upload" {
            let path = input["path"]
                .as_str()
                .filter(|path| !path.is_empty())
                .ok_or_else(|| Error::Tool("Missing upload path".into()))?
                .to_owned();
            let offset = input
                .get("offset")
                .map(Value::as_u64)
                .unwrap_or(Some(0))
                .ok_or_else(|| Error::Tool("Invalid upload offset".into()))?;
            if context.cancel.is_cancelled() {
                return Err(Error::Interrupted);
            }
            let uploads = self.uploads.clone();
            let chunk = tokio::task::spawn_blocking(move || uploads.read_chunk(&path, offset, &[]))
                .await
                .map_err(|_| Error::Storage)?
                .map_err(|error| Error::Tool(error.to_string()))?;
            if context.cancel.is_cancelled() {
                return Err(Error::Interrupted);
            }
            let bytes = STANDARD.decode(&chunk.data).map_err(|_| Error::Storage)?;
            let text = std::str::from_utf8(&bytes)
                .ok()
                .filter(|_| !bytes.contains(&0));
            let value = match text {
                Some(text) => {
                    json!({"name":chunk.name,"mimeType":chunk.mime_type,"encoding":"utf8","text":text,"nextOffset":chunk.next_offset,"done":chunk.done})
                }
                None => {
                    json!({"name":chunk.name,"mimeType":chunk.mime_type,"encoding":"base64","data":chunk.data,"nextOffset":chunk.next_offset,"done":chunk.done})
                }
            };
            return Ok(ToolOutput::Text(value.to_string()));
        }
        let tools = self
            .tools
            .as_ref()
            .filter(|tools| {
                tools.has(if name == pr_review::TOOL {
                    "intern_issue"
                } else {
                    name
                })
            })
            .ok_or_else(|| Error::Tool("Unavailable application tool".into()))?;
        let mode = if context.read_only {
            PermissionMode::Plan
        } else {
            context.permission_mode
        };
        let runtime_mode = *lock(&self.mode);
        match application_verdict(runtime_mode, mode, name, &input) {
            Verdict::Deny => {
                return Err(Error::Tool(
                    "Application tool is not allowed in read-only mode".into(),
                ));
            }
            Verdict::Prompt => {
                if !self
                    .callbacks
                    .approve(
                        ApprovalRequest {
                            tool: name.into(),
                            input: input.clone(),
                            path: None,
                        },
                        context.clone(),
                    )
                    .await?
                {
                    return Err(Error::Tool("Application tool permission denied".into()));
                }
            }
            Verdict::Allow => {}
        }
        tokio::select! {
            biased;
            _=context.cancel.cancelled()=>Err(Error::Interrupted),
            _=self.stop.cancelled()=>Err(Error::Interrupted),
            result=async {
                if name == pr_review::TOOL {
                    pr_review::execute(tools,input).await
                } else {
                    tools.call(name,input).await.map(|value| application_output(name,value)).map_err(Error::Tool)
                }
            }=>result
        }
    }
    fn notify(&self, event: Event) {
        if let Err(error) = self.events.try_send(event) {
            if matches!(error, mpsc::error::TrySendError::Full(_)) {
                self.overflow.store(true, Ordering::Release);
            }
            self.stop.cancel();
        }
    }
}
pub(super) fn tools(
    request: &RunRequest,
    device_id: &str,
) -> Result<Option<Arc<zuse_mcp::Tools>>, HarnessError> {
    let Some(mcp) = &request.mcp else {
        return Ok(None);
    };
    let port = mcp
        .env
        .get("ZUSE_IPC_PORT")
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port > 0)
        .ok_or_else(|| failure("Missing engine tool endpoint"))?;
    if mcp.name != "zuse"
        || mcp
            .env
            .get("ZUSE_DEVICE_ID")
            .is_none_or(|id| id != device_id)
    {
        return Err(failure("Invalid engine tool identity"));
    }
    let chat_id = mcp
        .env
        .get("ZUSE_CHAT_ID")
        .filter(|id| !id.is_empty())
        .cloned()
        .ok_or_else(|| failure("Missing originating chat"))?;
    let zuse = Arc::new(
        zuse_mcp::Zuse::new(
            format!("ws://127.0.0.1:{port}"),
            zuse_mcp::Origin {
                chat_id: Some(chat_id),
                device_id: Some(device_id.into()),
            },
        )
        .with_control_context(
            mcp.env.get("ZUSE_CONTROL_TOKEN").cloned(),
            mcp.env.contains_key("ZUSE_INTERN_ID"),
        )
        .with_worker_context(mcp.env.contains_key("ZUSE_INTERN_WORKER_ID"))
        .with_external_context(mcp.env.get("ZUSE_EXTERNAL_MCP_TOKEN").cloned()),
    );
    let tools = zuse_mcp::Tools::new(zuse)
        .with_cloud_computers(
            mcp.env
                .get("ZUSE_CLOUD_COMPUTERS")
                .is_some_and(|value| value == "1"),
        )
        .with_machine_setup(
            mcp.env
                .get(zuse_protocol::machine_setup::MCP_ENV)
                .is_some_and(|value| value == "1"),
        );
    Ok(Some(Arc::new(tools)))
}
pub(super) fn callbacks(controls: &mut RunControls) -> Arc<Callbacks> {
    let input = std::mem::replace(
        &mut controls.request_input,
        Box::new(|_| {
            let (_, rx) = oneshot::channel();
            rx
        }),
    );
    Arc::new(Callbacks::new(Arc::from(input)))
}

#[cfg(test)]
mod simulator_tests {
    use super::*;

    #[test]
    fn intern_empty_completion_requires_an_answer_and_its_successful_ack() {
        let call = Call {
            id: "ack".into(),
            name: "zuse_intern_acknowledge".into(),
            input: json!({}),
        };
        let answer = |text: &str| Message {
            role: Role::Assistant,
            content: json!([{"type":"text","text":text},
                {"type":"tool-call","toolName":call.name,"toolCallId":call.id}])
            .into(),
            metadata: Default::default(),
        };
        let receipt = Message::tool(&call, &ToolOutput::Text(r#"{"ok":true}"#.into()));
        assert_eq!(
            acknowledged_reply(&[answer("Ready"), receipt.clone()]).as_deref(),
            Some("Ready")
        );
        assert!(acknowledged_reply(&[answer(" "), receipt.clone()]).is_none());
        assert!(
            acknowledged_reply(&[
                answer("Ready"),
                Message::tool(&call, &ToolOutput::Text("Tool failed".into()))
            ])
            .is_none()
        );
        assert!(
            acknowledged_reply(&[answer("Ready"), receipt, Message::text(Role::User, "Next")])
                .is_none()
        );
    }

    #[test]
    fn persisted_image_callbacks_survive_restart_without_reopening_uploads() {
        let profile = tempfile::tempdir().unwrap();
        let callbacks =
            || Callbacks::new(Arc::new(|_| panic!("image reads must not request input")));
        let upload = profile.path().join("upload.png");
        let path = upload.to_string_lossy().into_owned();
        std::fs::write(&upload, b"original image").unwrap();
        let image = Image {
            media_type: "image/png".into(),
            data: STANDARD.encode(b"original image"),
            path: None,
        };
        let store = zuse_harness::native::RootStore::acquire(profile.path(), "image-root").unwrap();
        let first = callbacks();
        first.restore_attachments(store.directory()).unwrap();
        first
            .attached_images
            .authorize(&[(path.clone(), image.clone())])
            .unwrap();
        drop(first);
        drop(store);
        // A restored capability reads only the persisted bytes, not the file
        // now occupying the attachment's old pathname.
        std::fs::remove_file(&upload).unwrap();
        std::os::unix::fs::symlink(profile.path().join("unrelated-secret"), &upload).unwrap();
        let store = zuse_harness::native::RootStore::acquire(profile.path(), "image-root").unwrap();
        let restarted = callbacks();
        restarted.restore_attachments(store.directory()).unwrap();
        assert_eq!(restarted.attached_image(&path).unwrap().data, image.data);
        assert!(restarted.attached_image("/some/other/upload.png").is_none());
        let oversized_path = "x".repeat(4097);
        assert!(
            restarted
                .attached_images
                .authorize(&[(oversized_path.clone(), image)])
                .is_err()
        );
        assert!(restarted.attached_image(&oversized_path).is_none());
        std::fs::write(
            store.directory().join("image-attachments.json"),
            b"corrupt registry",
        )
        .unwrap();
        let invalid = callbacks();
        assert!(invalid.restore_attachments(store.directory()).is_err());
        assert!(invalid.attached_image(&path).is_none());
    }

    #[test]
    fn uploaded_image_callbacks_isolate_conversations_and_evict_old_snapshots() {
        let callbacks =
            || Callbacks::new(Arc::new(|_| panic!("image reads must not request input")));
        let first = callbacks();
        let other = callbacks();
        let image = Image {
            media_type: "image/png".into(),
            data: "aW5pdGlhbA==".into(),
            path: None,
        };
        first
            .attached_images
            .authorize(&[("/uploads/initial.png".into(), image.clone())])
            .unwrap();
        assert_eq!(
            first.attached_image("/uploads/initial.png").unwrap().data,
            image.data
        );
        assert!(other.attached_image("/uploads/initial.png").is_none());
        assert!(first.attached_image("/uploads/../secrets.png").is_none());

        let later = Image {
            data: "bGF0ZXI=".into(),
            ..image.clone()
        };
        first
            .attached_images
            .authorize(&[("/uploads/later.png".into(), later.clone())])
            .unwrap();
        assert_eq!(
            first.attached_image("/uploads/later.png").unwrap().data,
            later.data
        );
        assert!(first.attached_image("/uploads/initial.png").is_some());
        // Refreshing an exact path replaces its snapshot without growing the
        // registry, then moves it to the most-recently-admitted position.
        first
            .attached_images
            .authorize(&[("/uploads/initial.png".into(), later)])
            .unwrap();
        assert_eq!(lock(&first.attached_images.entries).len(), 2);
        assert_eq!(
            first.attached_image("/uploads/initial.png").unwrap().data,
            "bGF0ZXI="
        );
        for index in 0..64 {
            first
                .attached_images
                .authorize(&[(format!("/uploads/{index}.png"), image.clone())])
                .unwrap();
        }
        assert_eq!(lock(&first.attached_images.entries).len(), 64);
        assert!(first.attached_image("/uploads/initial.png").is_none());
        assert!(first.attached_image("/uploads/later.png").is_none());
        assert!(first.attached_image("/uploads/63.png").is_some());
        assert!(other.attached_image("/uploads/63.png").is_none());
    }
    #[test]
    fn intern_auto_limits_command_approvals_to_nonroutine_actions() {
        let decide = |runtime, mode, action: Value| {
            let input = json!({"commandId":"one","internId":"board","action":action});
            application_verdict(runtime, mode, "intern_command", &input)
        };
        for name in [
            "intern_issue",
            "intern_files",
            "intern_events",
            "intern_acknowledge",
            pr_review::TOOL,
        ] {
            assert_eq!(
                application_verdict(
                    RuntimeMode::Auto,
                    PermissionMode::Default,
                    name,
                    &Value::Null
                ),
                Verdict::Allow
            );
        }
        assert_eq!(
            application_verdict(
                RuntimeMode::Auto,
                PermissionMode::Plan,
                pr_review::TOOL,
                &Value::Null
            ),
            Verdict::Deny
        );
        assert_eq!(
            application_verdict(
                RuntimeMode::ApprovalRequired,
                PermissionMode::Default,
                pr_review::TOOL,
                &Value::Null
            ),
            Verdict::Prompt
        );
        let details = json!({"title":"Check release", "description":"Check the release notes."});
        for action in [
            json!({"type":"create","config":crate::interns::tests::config()}),
            json!({"type":"delegate","issueId":"a","worker":{"chatId":"intern-worker-one","deviceId":"local","spaceId":"repo","objective":"Review","followups":0},"model":{"harness":"mock"},"base":"main"}),
            json!({"type":"messageWorker","chatId":"a","text":"Start","automatic":true}),
            json!({"type":"createFolder","path":"reports"}),
            json!({"type":"trackWork","requestId":"request-one","outcomes":["Review"]}),
            json!({"type":"writeFile","path":"DIGEST.md","content":"Ready","expectedVersion":2}),
            json!({"type":"writeFile","path":"task.md","content":"x","expectedVersion":0}),
            json!({"type":"linkIssueThread","issueId":"a","chatId":"thread"}),
            json!({"type":"unlinkIssueThread","issueId":"a","chatId":"thread"}),
            json!({"type":"linkIssuePullRequest","issueId":"a","url":"https://example.com/pr","title":"Review"}),
            json!({"type":"unlinkIssuePullRequest","issueId":"a","url":"https://example.com/pr"}),
            json!({"type":"closeIssue","issueId":"a","outcome":"merged","note":"Done"}),
            json!({"type":"createIssue","issueId":"a","details":details}),
            json!({"type":"editIssue","issueId":"a","details":details}),
            json!({"type":"commentIssue","issueId":"a","text":"Ready"}),
            json!({"type":"askUser","issueId":"a","question":"Which release?"}),
        ] {
            for input in [action.clone(), Value::String(action.to_string())] {
                assert_eq!(
                    decide(RuntimeMode::Auto, PermissionMode::Default, input.clone()),
                    Verdict::Allow
                );
                assert_eq!(
                    decide(RuntimeMode::Auto, PermissionMode::Plan, input.clone()),
                    Verdict::Deny
                );
                assert_eq!(
                    decide(
                        RuntimeMode::ApprovalRequired,
                        PermissionMode::Default,
                        input
                    ),
                    Verdict::Prompt
                );
            }
        }
        for action in [
            json!({"type":"writeFile","path":"INSTRUCTIONS.md","content":"Review","expectedVersion":1}),
            json!({"type":"writeFile","path":"SOUL.md","content":"Review","expectedVersion":1}),
            json!({"type":"delete"}),
            json!({"type":"messageWorker","chatId":"a","text":"Start","automatic":false}),
            json!({"type":"deleteFile","path":"task.md","expectedVersion":1}),
            json!({"type":"writeFile","path":"AGENTS.md","content":"x","expectedVersion":1}),
            json!({"type":"writeFile","path":"WORKERS.md","content":"x","expectedVersion":1}),
            json!({"type":"askUser"}),
            json!({"type":"unknown"}),
        ] {
            assert_eq!(
                decide(RuntimeMode::Auto, PermissionMode::Default, action),
                Verdict::Prompt
            );
        }
        assert_eq!(
            application_verdict(
                RuntimeMode::Auto,
                PermissionMode::Plan,
                "intern_acknowledge",
                &Value::Null
            ),
            Verdict::Deny
        );
        assert_eq!(
            application_verdict(
                RuntimeMode::ApprovalRequired,
                PermissionMode::Default,
                "intern_acknowledge",
                &Value::Null
            ),
            Verdict::Prompt
        );
    }

    #[test]
    fn simulator_policy_keeps_mutations_out_of_plan_mode_and_screenshots_as_images() {
        for name in [
            "device_open",
            "device_close",
            "device_input",
            "device_install",
        ] {
            assert_eq!(
                permission::decide(
                    RuntimeMode::FullAccess,
                    PermissionMode::Plan,
                    category(name),
                    false,
                    true
                ),
                Verdict::Deny
            );
        }
        assert!(matches!(
            application_output("device_screenshot", json!({"data":"cG5n"})),
            ToolOutput::Content { .. }
        ));
        assert!(matches!(
            application_output("device_list", json!([])),
            ToolOutput::Text(_)
        ));
    }
}
