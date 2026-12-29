//! Native coding tools share checkout containment, permissions and process ownership.
mod coordination;
mod files;
#[cfg(feature = "structural-search")]
mod outline;
mod patch;
mod pdf;
pub mod permission;
pub(crate) mod schema;
mod skills;
use crate::{
    processes::{ProcessOptions, ProcessStart, Processes},
    *,
};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use files::{CheckoutFiles, check};
use permission::{RuntimeMode, Verdict};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{Mutex as AsyncMutex, OwnedRwLockReadGuard, RwLock};

pub struct ApprovalRequest {
    pub tool: String,
    pub input: Value,
    pub path: Option<PathBuf>,
    /// It reaches keys or passwords, also through a patch, which has no `path`.
    pub sensitive: bool,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PlanStep {
    pub step: String,
    pub status: String,
}
#[async_trait]
pub trait NativeCallbacks: Send + Sync {
    /// Return an immutable image snapshot explicitly attached to this conversation.
    /// Implementations must never open an arbitrary model-supplied path here.
    fn attached_image(&self, _path: &str) -> Option<Image> {
        None
    }
    /// The same immutable capability for an attached document or text file.
    fn attached_file(&self, _path: &str) -> Option<Image> {
        None
    }
    fn approvals(&self) -> bool {
        false
    }
    fn questions(&self) -> bool {
        false
    }
    fn plans(&self) -> bool {
        false
    }
    async fn approve(&self, _: ApprovalRequest, _: ToolContext) -> Result<bool, Error> {
        Ok(false)
    }
    async fn question(
        &self,
        _: String,
        _: Option<Vec<String>>,
        _: ToolContext,
    ) -> Result<String, Error> {
        Err(Error::Tool("Questions are unavailable".into()))
    }
    async fn secret(&self, _: Value, _: ToolContext) -> Result<String, Error> {
        Err(Error::Tool("Private secrets are unavailable".into()))
    }
    async fn plan(&self, _: Vec<PlanStep>, _: ToolContext) -> Result<(), Error> {
        Err(Error::Tool("Plans are unavailable".into()))
    }
}
/// An attachment's admitted snapshot, or a fresh read inside the checkout.
fn file_bytes(
    files: &CheckoutFiles,
    path: &Path,
    attached: Option<Image>,
    text: bool,
) -> Result<Vec<u8>, Error> {
    match attached {
        Some(file) => STANDARD
            .decode(file.data)
            .map_err(|_| error("The attachment is unavailable")),
        None => files.read(path, text),
    }
}
/// External capabilities are optional and lazy; the kernel retains policy and receipts.
#[async_trait]
pub trait Extensions: Send + Sync {
    fn servers(&self) -> Value;
    fn read_only(&self, _server: &str, _tool: &str) -> bool {
        false
    }
    async fn tools(
        &self,
        server: &str,
        cursor: Option<String>,
        context: ToolContext,
    ) -> Result<Value, Error>;
    async fn call(
        &self,
        server: &str,
        tool: &str,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, Error>;
}
pub struct NativeOptions {
    pub cwd: PathBuf,
    /// Folders linked to the checkout that file tools may read and commands
    /// may start in, such as an Intern's repositories. Edits stay in `cwd`.
    pub linked: Vec<PathBuf>,
    pub lock_directory: PathBuf,
    pub processes: ProcessOptions,
    pub runtime_mode: Arc<dyn Fn() -> RuntimeMode + Send + Sync>,
    pub callbacks: Option<Arc<dyn NativeCallbacks>>,
    pub ripgrep: PathBuf,
    pub extensions: Option<Arc<dyn Extensions>>,
}
pub struct NativeTools {
    files: Arc<CheckoutFiles>,
    pub processes: Processes,
    definitions: Tools,
    extensions: Option<Arc<dyn Extensions>>,
    directory: PathBuf,
    runtime_mode: Arc<dyn Fn() -> RuntimeMode + Send + Sync>,
    callbacks: Option<Arc<dyn NativeCallbacks>>,
    ripgrep: PathBuf,
    lifecycle: Arc<RwLock<()>>,
    shutdown: CancellationToken,
    closed: AtomicBool,
    approval_gate: AsyncMutex<()>,
    coordination: coordination::Coordination,
}
struct CancelOnDrop {
    token: CancellationToken,
    armed: bool,
}
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.token.cancel();
        }
    }
}
type Lease = Arc<OwnedRwLockReadGuard<()>>;
fn text<'a>(input: &'a Value, name: &str) -> &'a str {
    input[name].as_str().expect("validated native tool string")
}
fn number(input: &Value, name: &str) -> u64 {
    input[name].as_u64().expect("validated native tool integer")
}
fn error(message: &str) -> Error {
    Error::Tool(message.into())
}
impl NativeTools {
    /// Call inside Engine::open_native_with, while the root lease is held.
    pub async fn open(options: NativeOptions) -> Result<Self, Error> {
        let files = Arc::new(CheckoutFiles::open_linked(
            &options.cwd,
            &options.linked,
            options.lock_directory,
        )?);
        let directory = options.processes.directory.clone();
        let mut definitions = schema::definitions(
            options.callbacks.as_ref().is_some_and(|c| c.questions()),
            options.callbacks.as_ref().is_some_and(|c| c.plans()),
        );
        if options.extensions.is_some() {
            definitions.extend(schema::extension_definitions());
        }
        let processes = Processes::open(options.processes).await?;
        let coordination = coordination::Coordination::new(files.root().to_owned());
        Ok(Self {
            files,
            coordination,
            processes,
            definitions,
            extensions: options.extensions,
            directory,
            runtime_mode: options.runtime_mode,
            callbacks: options.callbacks,
            ripgrep: options.ripgrep,
            lifecycle: Arc::new(RwLock::new(())),
            shutdown: CancellationToken::new(),
            closed: AtomicBool::new(false),
            approval_gate: AsyncMutex::new(()),
        })
    }
    pub fn definitions(&self) -> Tools {
        self.definitions.clone()
    }
    pub fn checkout(&self) -> &Path {
        self.files.root()
    }
    async fn filesystem<T: Send + 'static>(
        &self,
        lease: Lease,
        cancel: CancellationToken,
        operation: impl FnOnce(&CheckoutFiles) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        static FILES: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
        let admission = FILES
            .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(16)))
            .clone();
        let permit = tokio::select! {biased;_=cancel.cancelled()=>return Err(Error::Interrupted),permit=admission.acquire_owned()=>permit.map_err(|_|Error::Interrupted)?};
        let files = self.files.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let _lease = lease;
            check(&cancel)?;
            operation(&files)
        })
        .await
        .map_err(|_| error("Native file operation failed"))?
    }
    pub async fn execute(
        &self,
        name: &str,
        mut input: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, Error> {
        let lease = Arc::new(self.lifecycle.clone().read_owned().await);
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::Interrupted);
        }
        if !self.definitions.contains_key(name) {
            return Err(error("Unknown or unavailable native tool"));
        }
        schema::validate(name, &mut input)?;
        check(&context.cancel)?;
        let operation = context.cancel.child_token();
        let mut guard = CancelOnDrop {
            token: operation.clone(),
            armed: true,
        };
        let parent_cancel = context.cancel.clone();
        let mut context = context;
        context.cancel = operation;
        let result = tokio::select! {biased;_=self.shutdown.cancelled()=>Err(Error::Interrupted),_=parent_cancel.cancelled()=>Err(Error::Interrupted),result=self.execute_validated(name,input,context,lease)=>result};
        // Successful commands have already transferred background ownership to
        // the session. Abandoned tools still cancel their in-flight command.
        if result.is_ok() {
            guard.armed = false;
        }
        result
    }
    async fn execute_validated(
        &self,
        name: &str,
        input: Value,
        context: ToolContext,
        lease: Lease,
    ) -> Result<ToolOutput, Error> {
        // Only these readers can use the host's exact attachment capability. Other
        // file tools retain checkout containment, even for an attached path.
        let attached_image = if name == "read_image" {
            self.callbacks
                .as_ref()
                .and_then(|callbacks| callbacks.attached_image(text(&input, "path")))
        } else {
            None
        };
        let attached_file = if matches!(name, "read_file" | "read_pdf" | "read_image")
            && attached_image.is_none()
            // Checkout files stay fresh: only their current hash permits edits.
            && !self.files.contains(Path::new(text(&input, "path")))
        {
            self.callbacks
                .as_ref()
                .and_then(|callbacks| callbacks.attached_file(text(&input, "path")))
        } else {
            None
        };
        let path = if let Some(path) = input
            .get("path")
            .or_else(|| input.get("cwd"))
            .and_then(Value::as_str)
        {
            let path = path.to_owned();
            Some(if attached_image.is_some() || attached_file.is_some() {
                PathBuf::from(path)
            } else {
                self.filesystem(lease.clone(), context.cancel.clone(), move |files| {
                    files.resolve(&path)
                })
                .await?
            })
        } else {
            None
        };
        let sensitive = path.as_ref().is_some_and(|p| permission::sensitive(p))
            || input
                .get("path")
                .or_else(|| input.get("cwd"))
                .and_then(Value::as_str)
                .is_some_and(|p| permission::sensitive(Path::new(p)))
            || (name == "apply_patch" && patch::touches_sensitive(text(&input, "patch"))?);
        let mode = if context.read_only {
            PermissionMode::Plan
        } else {
            context.permission_mode
        };
        let can_prompt = self.callbacks.as_ref().is_some_and(|c| c.approvals());
        let category = if name == "mcp_call"
            && self
                .extensions
                .as_ref()
                .is_some_and(|e| e.read_only(text(&input, "server"), text(&input, "tool")))
        {
            ToolCategory::Read
        } else {
            self.definitions[name].category
        };
        match permission::decide((self.runtime_mode)(), mode, category, sensitive, can_prompt) {
            Verdict::Deny => return Err(error("Tool permission denied")),
            Verdict::Prompt => {
                let _approval = self.approval_gate.lock().await;
                check(&context.cancel)?;
                let allowed = self
                    .callbacks
                    .as_ref()
                    .ok_or_else(|| error("Tool approval is unavailable"))?
                    .approve(
                        ApprovalRequest {
                            tool: name.into(),
                            input: input.clone(),
                            path: path.clone(),
                            sensitive,
                        },
                        context.clone(),
                    )
                    .await?;
                if !allowed {
                    return Err(error("Tool permission denied"));
                }
            }
            Verdict::Allow => {}
        }
        check(&context.cancel)?;
        match name {
            "mcp_servers" => Ok(self
                .extensions
                .as_ref()
                .ok_or_else(|| error("External tools unavailable"))?
                .servers()
                .to_string()
                .into()),
            "mcp_tools" => {
                let value = self
                    .extensions
                    .as_ref()
                    .ok_or_else(|| error("External tools unavailable"))?
                    .tools(
                        text(&input, "server"),
                        input
                            .get("cursor")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        context.clone(),
                    )
                    .await?;
                self.bounded(value, lease, context.cancel).await
            }
            "mcp_call" => {
                self.extensions
                    .as_ref()
                    .ok_or_else(|| error("External tools unavailable"))?
                    .call(
                        text(&input, "server"),
                        text(&input, "tool"),
                        input["arguments"].clone(),
                        context,
                    )
                    .await
            }
            #[cfg(feature = "structural-search")]
            "code_outline" => {
                let path = path.unwrap();
                let limit = number(&input, "limit") as usize;
                let cancel = context.cancel.clone();
                let value = self
                    .filesystem(lease.clone(), context.cancel.clone(), move |files| {
                        outline::outline(files, &path, limit, &cancel)
                    })
                    .await?;
                self.bounded(value, lease, context.cancel).await
            }
            "list_skills" | "read_skill" => {
                let name = name.to_owned();
                let input = input.clone();
                let value = self
                    .filesystem(lease.clone(), context.cancel.clone(), move |files| {
                        if name == "list_skills" {
                            skills::list(files)
                        } else {
                            skills::read(files, text(&input, "name"))
                        }
                    })
                    .await?;
                self.bounded(value, lease, context.cancel).await
            }
            "read_artifact" => {
                let supplied = Path::new(text(&input, "artifact"));
                let name = supplied
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| error("Invalid artifact"))?;
                let stem = name
                    .strip_suffix(".result.json")
                    .ok_or_else(|| error("Invalid artifact"))?;
                let uuid = uuid::Uuid::parse_str(stem).map_err(|_| error("Invalid artifact"))?;
                if uuid.to_string() != stem {
                    return Err(error("Invalid artifact"));
                }
                let path = self.directory.join(name);
                if supplied.components().count() > 1 && supplied != path {
                    return Err(error("Artifact belongs to another conversation"));
                }
                let offset = number(&input, "offset");
                let limit = number(&input, "max_bytes") as usize;
                self.filesystem(lease,context.cancel.clone(),move |_|{
                    use std::{io::{Read,Seek},os::unix::fs::OpenOptionsExt};
                    let mut file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(path).map_err(|_|error("Artifact is unavailable"))?;
                    let metadata=file.metadata().map_err(|_|Error::Storage)?;
                    if !metadata.is_file()||metadata.len()>16*1024*1024||offset>metadata.len(){return Err(error("Invalid artifact cursor"));}
                    file.seek(std::io::SeekFrom::Start(offset)).map_err(|_|Error::Storage)?;
                    let mut bytes=Vec::new();file.take(limit as u64).read_to_end(&mut bytes).map_err(|_|Error::Storage)?;
                    let valid=match std::str::from_utf8(&bytes){Ok(_)=>bytes.len(),Err(e)if e.error_len().is_none()=>e.valid_up_to(),Err(_)=>return Err(error("Artifact cursor is not a UTF-8 boundary"))};
                    if valid==0&&offset<metadata.len(){return Err(error("Artifact changed or max_bytes is too small for the next UTF-8 character"));}
                    let text=std::str::from_utf8(&bytes[..valid]).unwrap();
                    Ok(json!({"text":text,"next_cursor":offset+valid as u64,"has_more":offset+(valid as u64)<metadata.len(),"total_bytes":metadata.len()}).to_string().into())
                }).await
            }
            "read_file" => {
                let path = path.unwrap();
                let offset = number(&input, "offset");
                let limit = number(&input, "limit") as usize;
                let tail = input["tail"] == true;
                if tail && offset != 0 {
                    return Err(error("tail=true cannot be combined with a nonzero offset"));
                }
                let attached = attached_file.is_some();
                let value = self.filesystem(lease.clone(), context.cancel.clone(), move |files| {
                    let data = file_bytes(files, &path, attached_file, true)?;
                    if pdf::is_pdf(&data) {
                        return Err(error("This is a PDF; use read_pdf"));
                    }
                    let content = std::str::from_utf8(&data).map_err(|_|error("This file is not UTF-8 text; inspect it with exec_command"))?;
                    let total = content.split('\n').count();
                    let start = if tail { total.saturating_sub(limit) } else { offset.min(total as u64) as usize };
                    Ok(json!({"path":path,"hash":files::digest(&data),"total_lines":total,
                        "offset":if tail {start as u64} else {offset},
                        "content":content.split('\n').skip(start).take(limit).collect::<Vec<_>>().join("\n"),
                        "has_more":start.saturating_add(limit)<total,"has_before":start>0}))
                }).await?;
                if let (false, Some(path), Some(hash)) =
                    (attached, value["path"].as_str(), value["hash"].as_str())
                {
                    self.coordination
                        .read(&context.agent_id, path.into(), hash.into());
                }
                self.bounded(value, lease, context.cancel).await
            }
            "read_pdf" => {
                let path = path.unwrap();
                let start = number(&input, "start_page") as usize;
                let count = number(&input, "page_count") as usize;
                let cancel = context.cancel.clone();
                let value = self
                    .filesystem(lease.clone(), context.cancel.clone(), move |files| {
                        let data = file_bytes(files, &path, attached_file, false)?;
                        let mut value = pdf::text(data, start, count, &cancel)?;
                        value["path"] = json!(path);
                        Ok(value)
                    })
                    .await?;
                self.bounded(value, lease, context.cancel).await
            }
            "read_image" => {
                if let Some(image) = attached_image {
                    return Ok(ToolOutput::Content {
                        r#type: "content".into(),
                        value: vec![ImageContent {
                            r#type: "file".into(),
                            media_type: image.media_type,
                            data: ImageData {
                                r#type: "data".into(),
                                data: image.data,
                            },
                        }],
                    });
                }
                let path = path.unwrap();
                let page = input.get("page").and_then(Value::as_u64).unwrap_or(1) as usize;
                self.filesystem(lease, context.cancel, move |files| {
                    let mut data = file_bytes(files, &path, attached_file, false)?;
                    if pdf::is_pdf(&data) {
                        data = pdf::image(data, page)?;
                    }
                    let media_type = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
                        "image/png"
                    } else if data.starts_with(b"\xff\xd8\xff") {
                        "image/jpeg"
                    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
                        "image/gif"
                    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
                        "image/webp"
                    } else {
                        return Err(error("Unsupported image format"));
                    };
                    let (media_type, data) = crate::picture::fit(media_type, data);
                    Ok(ToolOutput::Content {
                        r#type: "content".into(),
                        value: vec![ImageContent {
                            r#type: "file".into(),
                            media_type,
                            data: ImageData {
                                r#type: "data".into(),
                                data: STANDARD.encode(data),
                            },
                        }],
                    })
                })
                .await
            }
            "list_directory" => {
                let path = path.unwrap();
                let value = self
                    .filesystem(lease.clone(), context.cancel.clone(), move |files| {
                        files.list(&path)
                    })
                    .await?;
                self.bounded(value, lease, context.cancel).await
            }
            "write_file" | "edit_file" | "multi_edit" => {
                let path = path.unwrap();
                let name = name.to_owned();
                let cancel = context.cancel.clone();
                let value = self
                    .filesystem(lease, context.cancel, move |files| {
                        files.change(
                            &path,
                            input["expected_hash"].as_str(),
                            |current| match name.as_str() {
                                "write_file" => Ok(text(&input, "content").into()),
                                "edit_file" => files::replace(current, &input),
                                _ => {
                                    let mut next = current.to_owned();
                                    for edit in input["edits"].as_array().unwrap() {
                                        next = files::replace(&next, edit)?;
                                    }
                                    Ok(next)
                                }
                            },
                            &cancel,
                        )
                    })
                    .await?;
                if let (Some(path), Some(hash)) = (value["path"].as_str(), value["hash"].as_str()) {
                    self.coordination
                        .changed(&context.agent_id, path.into(), hash.into());
                }
                Ok(ToolOutput::Text(value.to_string()))
            }
            "apply_patch" => {
                let raw = text(&input, "patch").to_owned();
                let cancel = context.cancel.clone();
                let outcome = self
                    .filesystem(lease, context.cancel, move |files| {
                        patch::apply(files, &raw, &cancel)
                    })
                    .await?;
                for (path, hash) in outcome.changed {
                    self.coordination
                        .changed(&context.agent_id, path.into(), hash);
                }
                Ok(ToolOutput::Text(outcome.summary.to_string()))
            }
            "exec_command" => {
                let process = self
                    .processes
                    .start(
                        ProcessStart {
                            file: "/bin/bash".into(),
                            args: vec!["-lc".into(), text(&input, "command").into()],
                            cwd: path.unwrap(),
                            label: input["label"].as_str().unwrap_or("Bash command").into(),
                            timeout_ms: number(&input, "timeout_ms"),
                            notify_on_output: input["notify_on_output"].as_str().map(str::to_owned),
                            notify: true,
                        },
                        &context,
                    )
                    .await?;
                self.processes
                    .wait(
                        &process.id,
                        &context.agent_id,
                        number(&input, "yield_time_ms"),
                        &context.cancel,
                    )
                    .await?;
                let output = self
                    .process_output(&process.id, &context.agent_id, 0, 16000)
                    .await?;
                self.processes
                    .handoff(&process.id, &context.agent_id, &context.cancel)?;
                Ok(output)
            }
            "grep" | "glob" => {
                let pattern = text(&input, "pattern");
                let args = if name == "glob" {
                    vec!["--files".into(), "--glob".into(), pattern.into()]
                } else {
                    let mut args = vec![
                        "--line-number".into(),
                        "--no-heading".into(),
                        "--color".into(),
                        "never".into(),
                        "--max-columns".into(),
                        "1000".into(),
                    ];
                    if input["literal"] == true {
                        args.push("--fixed-strings".into());
                    }
                    if input["ignore_case"] == true {
                        args.push("--ignore-case".into());
                    }
                    if let Some(glob) = input["glob"].as_str() {
                        args.extend(["--glob".into(), glob.into()]);
                    }
                    args.extend(["--".into(), pattern.into(), ".".into()]);
                    args
                };
                let process = self
                    .processes
                    .start(
                        ProcessStart {
                            file: self.ripgrep.clone(),
                            args,
                            cwd: path.unwrap(),
                            label: name.into(),
                            timeout_ms: 30000,
                            notify_on_output: None,
                            notify: false,
                        },
                        &context,
                    )
                    .await?;
                self.processes
                    .wait(&process.id, &context.agent_id, 30000, &context.cancel)
                    .await?;
                self.process_output(&process.id, &context.agent_id, 0, 16000)
                    .await
            }
            "process_output" => {
                self.process_output(
                    text(&input, "process_id"),
                    &context.agent_id,
                    number(&input, "cursor"),
                    number(&input, "max_bytes") as usize,
                )
                .await
            }
            "wait_process" => {
                let id = text(&input, "process_id");
                self.processes
                    .wait(
                        id,
                        &context.agent_id,
                        number(&input, "timeout_ms"),
                        &context.cancel,
                    )
                    .await?;
                self.process_output(id, &context.agent_id, 0, 16000).await
            }
            "write_stdin" => {
                self.processes
                    .write(
                        text(&input, "process_id"),
                        &context.agent_id,
                        text(&input, "data"),
                        input["eof"] == true,
                        &context.cancel,
                    )
                    .await?;
                Ok(ToolOutput::Text("Input sent".into()))
            }
            "stop_process" => {
                self.processes
                    .stop(text(&input, "process_id"), &context.agent_id)
                    .await?;
                Ok(ToolOutput::Text("Process stopped".into()))
            }
            "list_processes" => {
                self.bounded(
                    serde_json::to_value(self.processes.list(&context.agent_id))
                        .map_err(|_| error("Could not encode process list"))?,
                    lease,
                    context.cancel,
                )
                .await
            }
            "update_plan" => {
                let steps: Vec<PlanStep> = serde_json::from_value(input["steps"].clone())
                    .map_err(|_| error("Invalid plan"))?;
                if steps.iter().filter(|s| s.status == "in_progress").count() > 1 {
                    return Err(error("Only one plan step can be in progress"));
                }
                self.callbacks
                    .as_ref()
                    .ok_or_else(|| error("Plans are unavailable"))?
                    .plan(steps, context)
                    .await?;
                Ok(ToolOutput::Text("Plan updated".into()))
            }
            "request_secret" => {
                let result = self
                    .callbacks
                    .as_ref()
                    .ok_or_else(|| error("Private secrets are unavailable"))?
                    .secret(input, context)
                    .await?;
                Ok(ToolOutput::Text(result))
            }
            "request_user_input" => {
                let options = input["options"].as_array().map(|options| {
                    options
                        .iter()
                        .map(|v| v.as_str().unwrap().to_owned())
                        .collect()
                });
                let answer = self
                    .callbacks
                    .as_ref()
                    .ok_or_else(|| error("Questions are unavailable"))?
                    .question(text(&input, "question").into(), options, context)
                    .await?;
                Ok(ToolOutput::Text(answer))
            }
            _ => Err(error("Unknown native tool")),
        }
    }
    async fn process_output(
        &self,
        id: &str,
        agent: &str,
        cursor: u64,
        max: usize,
    ) -> Result<ToolOutput, Error> {
        let value = self.processes.output(id, agent, cursor, max).await?;
        Ok(ToolOutput::Text(
            serde_json::to_string(&value).map_err(|_| error("Could not encode process output"))?,
        ))
    }
    async fn bounded(
        &self,
        value: Value,
        lease: Lease,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, Error> {
        let full =
            serde_json::to_string(&value).map_err(|_| error("Could not encode tool output"))?;
        if full.len() <= 32000 {
            return Ok(ToolOutput::Text(full));
        }
        let path = self
            .directory
            .join(format!("{}.result.json", uuid::Uuid::new_v4()));
        self.filesystem(lease, cancel, move |_| {
            use std::{io::Write, os::unix::fs::OpenOptionsExt};
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|_| Error::Storage)?;
            file.write_all(full.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|_| Error::Storage)?;
            let mut end = 12000.min(full.len());
            while !full.is_char_boundary(end) {
                end -= 1;
            }
            let mut result = json!({"preview":&full[..end],"truncated":true,"artifact":path});
            for key in [
                "path",
                "hash",
                "total_lines",
                "offset",
                "has_more",
                "total_pages",
                "next_page",
                "pages_without_text",
            ] {
                if let Some(field) = value.get(key) {
                    result[key] = field.clone();
                }
            }
            Ok(ToolOutput::Text(result.to_string()))
        })
        .await
    }
    pub async fn interrupt_agents(&self, ids: &[String]) {
        self.processes.interrupt_agents(ids).await;
    }
    pub async fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.coordination.close();
        self.shutdown.cancel();
        let _closing = self.lifecycle.write().await;
        self.processes.close().await;
    }
}
impl Drop for NativeTools {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

struct ToolHost {
    native: Arc<NativeTools>,
    application: Arc<dyn Host>,
    definitions: Tools,
}
impl NativeTools {
    /// Combine the native tools with application model transport, events and
    /// orchestration tools. Native names cannot be silently replaced by app tools.
    pub fn attach(self: Arc<Self>, application: Arc<dyn Host>) -> Result<Arc<dyn Host>, Error> {
        let mut definitions = self.definitions();
        if application.coordinator() {
            // Checkout mutations belong to isolated workers.
            definitions.retain(|_, tool| !matches!(tool.category, ToolCategory::Edit));
        }
        for (name, definition) in application.tools() {
            if definitions.insert(name, definition).is_some() {
                return Err(error(
                    "An application tool conflicts with a native coding tool",
                ));
            }
        }
        Ok(Arc::new(ToolHost {
            native: self,
            application,
            definitions,
        }))
    }
}
#[async_trait]
impl Host for ToolHost {
    fn tools(&self) -> Tools {
        self.definitions.clone()
    }
    fn replay_safe(&self, name: &str) -> bool {
        !self.native.definitions.contains_key(name) && self.application.replay_safe(name)
    }
    fn parallel_read(&self, name: &str) -> bool {
        matches!(
            name,
            "read_file"
                | "read_image"
                | "read_pdf"
                | "read_artifact"
                | "list_directory"
                | "code_outline"
                | "list_skills"
                | "read_skill"
        ) && self.native.definitions.contains_key(name)
    }
    fn notifications(&self, agent: &str) -> Vec<Mail> {
        self.native.coordination.notifications(agent)
    }
    fn acknowledge_notifications(&self, agent: &str, ids: &[String]) {
        self.native.coordination.acknowledge(agent, ids);
    }
    fn awaits_answer(&self, message: &str) -> bool {
        self.application.awaits_answer(message)
    }
    async fn load(&self) -> Result<Option<Checkpoint>, Error> {
        self.application.load().await
    }
    async fn save(&self, state: &Checkpoint) -> Result<(), Error> {
        self.application.save(state).await
    }
    fn coordinator(&self) -> bool {
        self.application.coordinator()
    }
    async fn instructions(&self) -> Result<String, Error> {
        let application = self.application.instructions().await?;
        if self.coordinator() {
            return Ok(application);
        }
        Ok(format!("{}\n\n{}", schema::INSTRUCTIONS, application))
    }
    async fn model(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        self.application.model(input).await
    }
    async fn execute(
        &self,
        name: &str,
        input: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, Error> {
        if self.native.definitions.contains_key(name) && !self.definitions.contains_key(name) {
            return Err(error("This tool is unavailable in the current role"));
        }
        if self.native.definitions.contains_key(name) {
            self.native.execute(name, input, context).await
        } else {
            self.application.execute(name, input, context).await
        }
    }
    fn notify(&self, event: Event) {
        self.application.notify(event);
    }
    async fn interrupt_agents(&self, ids: &[String]) -> Result<(), Error> {
        self.native.interrupt_agents(ids).await;
        self.application.interrupt_agents(ids).await
    }
    async fn close(&self) -> Result<(), Error> {
        self.native.close().await;
        self.application.close().await
    }
}
