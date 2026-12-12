use super::{Models, failure};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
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
    desktop_consent: Mutex<Arc<tokio::sync::Mutex<Option<bool>>>>,
    attached_images: Mutex<VecDeque<(String, Image)>>,
    image_manifest: OnceLock<PathBuf>,
}
impl Callbacks {
    pub(super) fn end_desktop_turn(&self) {
        // A background request may still hold the old turn's consent lock.
        // Replace its cache without waiting for that request or sharing its grant.
        *lock(&self.desktop_consent) = Arc::new(tokio::sync::Mutex::new(None));
    }
    /// Retain the very bytes admitted as inline attachments, not authority to
    /// reopen their paths later. Replacing a file or symlink cannot widen this.
    /// Configure only from RootStore::directory while its lease is held.
    pub fn restore_images(&self, directory: &std::path::Path) -> Result<(), Error> {
        let path = directory.join("image-attachments.json");
        let restored = super::image_snapshots::load(&path)?;
        self.image_manifest.set(path).map_err(|_| Error::Storage)?;
        *lock(&self.attached_images) = restored;
        Ok(())
    }
    pub fn authorize_images(&self, paths: &[String], images: &[Image]) -> Result<(), Error> {
        if paths.is_empty() || images.is_empty() {
            return Ok(());
        }
        if paths.len() != images.len() {
            return Err(Error::Storage);
        }
        let mut attached = lock(&self.attached_images);
        let mut next = attached.clone();
        for (path, image) in paths.iter().zip(images) {
            next.retain(|(previous, _)| previous != path);
            next.push_back((path.clone(), image.clone()));
            // Bound retained encoded bytes and entry count across a warm
            // conversation's many turns. Eviction revokes only tool rereads;
            // the attachment's inline message remains in durable history.
            while next.len() > super::image_snapshots::MAX_ENTRIES
                || next
                    .iter()
                    .map(|(_, image)| image.data.len())
                    .sum::<usize>()
                    > super::image_snapshots::MAX_BYTES
            {
                next.pop_front();
            }
        }
        if let Some(path) = self.image_manifest.get() {
            super::image_snapshots::save(path, &next)?;
        }
        *attached = next;
        Ok(())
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
        lock(&self.attached_images)
            .iter()
            .find(|(authorized, _)| authorized == path)
            .map(|(_, image)| image.clone())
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
        let desktop = request.tool.starts_with("desktop_");
        let mut grant = if desktop {
            let consent = lock(&self.desktop_consent).clone();
            Some(tokio::select! {
                biased;
                _ = context.cancel.cancelled() => return Err(Error::Interrupted),
                grant = consent.lock_owned() => grant,
            })
        } else {
            None
        };
        if let Some(grant) = grant.as_ref() {
            if let Some(allowed) = **grant {
                return Ok(allowed);
            }
        }
        let allow = if desktop {
            "Allow this task"
        } else {
            "Allow once"
        };
        let question = UserInputQuestion {
            approval_prompt: None,
            approval: Some({
                let mut approval = zuse_protocol::permission::ToolApproval::new(
                    if desktop {
                        "zuse:desktop_task".into()
                    } else {
                        format!("zuse:{}", request.tool)
                    },
                    request.input.clone(),
                    allow,
                    "Deny",
                );
                approval.force_prompt = desktop
                    || request
                        .path
                        .as_ref()
                        .is_some_and(|path| permission::sensitive(path));
                approval
            }),
            id: format!("{}:{}", context.agent_id, context.call_id),
            header: "Permission".into(),
            question: if desktop {
                format!(
                    "Allow computer use for this task? Routine observations, clicks and typing may continue until the turn ends.\nFirst action: {}",
                    request.tool
                )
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
            options: vec![allow.into(), "Deny".into()],
            multi_select: false,
            prefill: None,
            multiline: false,
        };
        let allowed = self.ask(question, &context).await? == [allow];
        if let Some(grant) = grant.as_mut() {
            **grant = Some(allowed);
        }
        Ok(allowed)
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
                format!("{}: {} ({:?})", notice.kind, notice.label, notice.status),
            )
            .await
    }
}
pub(super) fn mode(request: &RunRequest) -> RuntimeMode {
    if request.auto_approves_tools() {
        RuntimeMode::FullAccess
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
    if matches!(
        name,
        "whoami"
            | "list_devices"
            | "list_projects"
            | "list_harnesses"
            | "list_models"
            | "list_chats"
            | "get_chat"
            | "wait_for_turn"
            | "device_list"
            | "device_screenshot"
            | "plugins_list"
            | "plugins_search"
            | "plugins_schema"
    ) {
        ToolCategory::Read
    } else {
        ToolCategory::Delegate
    }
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
    fn tools(&self) -> Tools {
        let mut definitions = self
            .tools
            .as_ref()
            .map(|tools| {
                tools
                    .list()
                    .into_iter()
                    // The kernel already exposes desktop tools with its own
                    // approval and multimodal path; do not advertise aliases.
                    .filter(|tool| !tool.name.starts_with("desktop_"))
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
        definitions.insert("zuse_read_upload".into(), ToolDefinition { description: "Read a file uploaded to this profile. Text is decoded; binary data is a bounded base64 chunk. Continue with nextOffset when done is false.".into(), parameters: json!({"type":"object","properties":{"path":{"type":"string"},"offset":{"type":"integer","minimum":0}},"required":["path"],"additionalProperties":false}), category: ToolCategory::Read });
        definitions
    }
    async fn load(&self) -> Result<Option<Checkpoint>, Error> {
        Err(Error::Storage)
    }
    async fn save(&self, _: &Checkpoint) -> Result<(), Error> {
        Err(Error::Storage)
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
        Ok(result)
    }
    async fn model(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        self.models.request(input).await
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
            .filter(|tools| !name.starts_with("desktop_") && tools.has(name))
            .ok_or_else(|| Error::Tool("Unavailable application tool".into()))?;
        let mode = if context.read_only {
            PermissionMode::Plan
        } else {
            context.permission_mode
        };
        let runtime_mode = *lock(&self.mode);
        match permission::decide(runtime_mode, mode, category(name), false, true) {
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
            result=tools.call(name,input)=>result.map(|value| application_output(name,value)).map_err(Error::Tool)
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
            mcp.env.contains_key("ZUSE_ZAPPER_ID"),
        )
        .with_worker_context(mcp.env.contains_key("ZUSE_ZAPPER_WORKER_ID"))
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
    Arc::new(Callbacks {
        input: Arc::from(input),
        desktop_consent: Mutex::new(Arc::new(tokio::sync::Mutex::new(None))),
        attached_images: Mutex::new(VecDeque::new()),
        image_manifest: OnceLock::new(),
    })
}

#[cfg(test)]
mod simulator_tests {
    use super::*;

    #[test]
    fn persisted_image_callbacks_survive_restart_without_reopening_uploads() {
        let profile = tempfile::tempdir().unwrap();
        let callbacks = || Callbacks {
            input: Arc::new(|_| panic!("image reads must not request input")),
            desktop_consent: Mutex::new(Arc::new(tokio::sync::Mutex::new(None))),
            attached_images: Mutex::new(VecDeque::new()),
            image_manifest: OnceLock::new(),
        };
        let upload = profile.path().join("upload.png");
        let path = upload.to_string_lossy().into_owned();
        std::fs::write(&upload, b"original image").unwrap();
        let image = Image {
            media_type: "image/png".into(),
            data: STANDARD.encode(b"original image"),
        };
        let store = zuse_harness::native::RootStore::acquire(profile.path(), "image-root").unwrap();
        let first = callbacks();
        first.restore_images(store.directory()).unwrap();
        first
            .authorize_images(&[path.clone()], &[image.clone()])
            .unwrap();
        drop(first);
        drop(store);
        // A restored capability reads only the persisted bytes, not the file
        // now occupying the attachment's old pathname.
        std::fs::remove_file(&upload).unwrap();
        std::os::unix::fs::symlink(profile.path().join("unrelated-secret"), &upload).unwrap();
        let store = zuse_harness::native::RootStore::acquire(profile.path(), "image-root").unwrap();
        let restarted = callbacks();
        restarted.restore_images(store.directory()).unwrap();
        assert_eq!(restarted.attached_image(&path).unwrap().data, image.data);
        assert!(restarted.attached_image("/some/other/upload.png").is_none());
        let oversized_path = "x".repeat(4097);
        assert!(
            restarted
                .authorize_images(&[oversized_path.clone()], &[image])
                .is_err()
        );
        assert!(restarted.attached_image(&oversized_path).is_none());
        std::fs::write(
            store.directory().join("image-attachments.json"),
            b"corrupt registry",
        )
        .unwrap();
        let invalid = callbacks();
        assert!(invalid.restore_images(store.directory()).is_err());
        assert!(invalid.attached_image(&path).is_none());
    }

    #[test]
    fn uploaded_image_callbacks_isolate_conversations_and_evict_old_snapshots() {
        let callbacks = || Callbacks {
            input: Arc::new(|_| panic!("image reads must not request input")),
            desktop_consent: Mutex::new(Arc::new(tokio::sync::Mutex::new(None))),
            attached_images: Mutex::new(VecDeque::new()),
            image_manifest: OnceLock::new(),
        };
        let first = callbacks();
        let other = callbacks();
        let image = Image {
            media_type: "image/png".into(),
            data: "aW5pdGlhbA==".into(),
        };
        first
            .authorize_images(&["/uploads/initial.png".into()], &[image.clone()])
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
            .authorize_images(&["/uploads/later.png".into()], &[later.clone()])
            .unwrap();
        assert_eq!(
            first.attached_image("/uploads/later.png").unwrap().data,
            later.data
        );
        assert!(first.attached_image("/uploads/initial.png").is_some());
        // Refreshing an exact path replaces its snapshot without growing the
        // registry, then moves it to the most-recently-admitted position.
        first
            .authorize_images(&["/uploads/initial.png".into()], &[later])
            .unwrap();
        assert_eq!(lock(&first.attached_images).len(), 2);
        assert_eq!(
            first.attached_image("/uploads/initial.png").unwrap().data,
            "bGF0ZXI="
        );
        for index in 0..64 {
            first
                .authorize_images(&[format!("/uploads/{index}.png")], &[image.clone()])
                .unwrap();
        }
        assert_eq!(lock(&first.attached_images).len(), 64);
        assert!(first.attached_image("/uploads/initial.png").is_none());
        assert!(first.attached_image("/uploads/later.png").is_none());
        assert!(first.attached_image("/uploads/63.png").is_some());
        assert!(other.attached_image("/uploads/63.png").is_none());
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

#[cfg(test)]
mod desktop_consent_tests {
    use super::*;
    #[tokio::test]
    async fn a_new_turn_asks_again_without_waiting_for_an_old_background_approval() {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = count.clone();
        let callbacks = Callbacks {
            input: Arc::new(move |questions| {
                let attempt = observed.fetch_add(1, Ordering::SeqCst);
                let (tx, rx) = oneshot::channel();
                let _ = tx.send(vec![UserInputAnswer {
                    question_id: questions[0].id.clone(),
                    labels: vec![
                        if attempt == 0 {
                            "Allow this task"
                        } else {
                            "Deny"
                        }
                        .into(),
                    ],
                }]);
                rx
            }),
            desktop_consent: Mutex::new(Arc::new(tokio::sync::Mutex::new(None))),
            attached_images: Mutex::new(VecDeque::new()),
            image_manifest: OnceLock::new(),
        };
        let request = || ApprovalRequest {
            tool: "desktop_status".into(),
            input: json!({}),
            path: None,
        };
        let context = || ToolContext {
            agent_id: "agent".into(),
            call_id: "call".into(),
            cancel: CancellationToken::new(),
            permission_mode: PermissionMode::Default,
            read_only: false,
        };
        assert!(callbacks.approve(request(), context()).await.unwrap());
        assert!(callbacks.approve(request(), context()).await.unwrap());
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let previous = lock(&callbacks.desktop_consent).clone();
        let _background = previous.lock().await;
        callbacks.end_desktop_turn();
        assert!(
            !tokio::time::timeout(
                std::time::Duration::from_secs(1),
                callbacks.approve(request(), context())
            )
            .await
            .unwrap()
            .unwrap()
        );
        assert!(!callbacks.approve(request(), context()).await.unwrap());
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }
}
