use super::{
    NativeHarness,
    events::Mapper,
    failure,
    host::{self, Application, Notices},
    image_snapshots::FILE_TYPE,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::{FutureExt, StreamExt, stream::BoxStream};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use tokio::{io::AsyncReadExt, sync::mpsc, task::JoinHandle};
use zuse_harness::{
    Checkpoint, Engine, Error, Event, Host, Image, RecoveryDecision, SendOutcome, ToolOutput,
    native::RootStore,
    native_tools::{NativeOptions, NativeTools},
    processes::{ProcessOptions, ProcessStatus},
};
use zuse_protocol::{AgentEvent, DoneStatus, HarnessId, RunRequest, UserInputAnswer};
use zuse_providers::{HarnessError, RunControls, RunIdentity};

fn session_id(
    request: &RunRequest,
    device: &str,
    identity: Option<&RunIdentity>,
) -> Result<String, HarnessError> {
    match &request.resume {
        Some(id)
            if id
                .strip_prefix("zuse:")
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok()) =>
        {
            Ok(id.clone())
        }
        Some(_) => Err(failure(
            "This resume cursor belongs to another provider. Start a Zuse conversation with its transcript context.",
        )),
        None => {
            let id = match identity {
                None => uuid::Uuid::new_v4(),
                Some(identity) => {
                    let key = serde_json::to_vec(&(
                        "zuse.initial-session.v1",
                        device,
                        &identity.chat_id,
                        &identity.message_id,
                    ))
                    .map_err(failure)?;
                    let hash = Sha256::digest(key);
                    let mut bytes = [0u8; 16];
                    bytes.copy_from_slice(&hash[..16]);
                    bytes[6] = (bytes[6] & 0x0f) | 0x80;
                    bytes[8] = (bytes[8] & 0x3f) | 0x80;
                    uuid::Uuid::from_bytes(bytes)
                }
            };
            Ok(format!("zuse:{id}"))
        }
    }
}
/// Gives the answers to the calls that asked, in the saved conversation, so it
/// goes on as if its process had never ended. A question's id names its call.
/// `false` changes nothing: one of them is not a call left open here.
fn answer_open_calls(state: &mut Checkpoint, answers: &[UserInputAnswer]) -> bool {
    let mut open = vec![];
    for answer in answers {
        let given = answer.labels.join("\n");
        // The same answer again, as when the start is tried a second time.
        let taken = state.tools.get(&answer.question_id);
        if taken
            .and_then(|call| call.output.as_ref())
            .is_some_and(|output| matches!(&**output, ToolOutput::Text(text) if *text == given))
        {
            continue;
        }
        let asked = state.agents.iter().find_map(|agent| {
            let id = answer
                .question_id
                .strip_prefix(&agent.id)?
                .strip_prefix(':')?;
            let call = agent.pending_calls.iter().find(|call| call.id == id)?;
            (call.name == "request_user_input").then(|| (agent.id.clone(), id.to_owned()))
        });
        let Some((agent, call)) = asked else {
            return false;
        };
        open.push((agent, call, ToolOutput::Text(given)));
    }
    open.into_iter().all(|(agent, call, output)| {
        state
            .resolve_unknown(&agent, &call, RecoveryDecision::RecordOutcome { output })
            .is_ok()
    })
}
async fn checkout_manifest(directory: &Path, cwd: &Path, recovered: bool) -> Result<(), Error> {
    let manifest = directory.join("checkout.json");
    match tokio::fs::read(&manifest).await {
        Ok(bytes) => {
            let saved: PathBuf =
                serde_json::from_slice(&bytes).map_err(|_| Error::InvalidCheckpoint)?;
            if saved != cwd {
                return Err(Error::paused(
                    "The saved Zuse conversation belongs to another checkout.",
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && !recovered => {
            tokio::fs::write(
                &manifest,
                serde_json::to_vec(cwd).map_err(|_| Error::Storage)?,
            )
            .await
            .map_err(|_| Error::Storage)?;
        }
        Err(_) => return Err(Error::InvalidCheckpoint),
    }
    Ok(())
}
/// Attachments split by how the model receives them, keyed by exact path.
#[derive(Default)]
pub(super) struct Attachments {
    /// Sent inline with the prompt.
    pub images: Vec<(String, Image)>,
    /// Referenced by path in the prompt and opened through the file tools.
    pub files: Vec<(String, Image)>,
}
impl Attachments {
    fn inline(&self) -> Vec<Image> {
        self.images
            .iter()
            .map(|(path, image)| Image {
                path: Some(path.clone()),
                ..image.clone()
            })
            .collect()
    }
}
pub(super) async fn attachments(paths: &[String]) -> Result<Attachments, HarnessError> {
    const MIB: usize = 1024 * 1024;
    // The largest file any composer accepts. Files are never sent inline.
    const MAX_FILE: usize = 32 * MIB;
    if paths.len() > 20 {
        return Err(failure("Too many attachments"));
    }
    let mut result = Attachments::default();
    let mut inline = 0;
    let mut referenced = 0;
    for path in paths {
        let file = tokio::fs::File::open(path).await?;
        let mut bytes = vec![];
        file.take(MAX_FILE as u64 + 1)
            .read_to_end(&mut bytes)
            .await?;
        let media_type = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some("image/png")
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            Some("image/jpeg")
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some("image/gif")
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            Some("image/webp")
        } else {
            None
        };
        if media_type.is_some() {
            inline += bytes.len();
            if bytes.len() > 20 * MIB || inline > 32 * MIB {
                return Err(failure("Image attachments exceed the inline size limit"));
            }
        } else {
            referenced += bytes.len();
            // The encoded total must fit the retained snapshot registry.
            if bytes.len() > MAX_FILE || referenced > 47 * MIB {
                return Err(failure("File attachments exceed the size limit"));
            }
        }
        let (kept, bytes) = match media_type {
            Some(kind) => {
                tokio::task::spawn_blocking(move || zuse_harness::picture::fit(kind, bytes))
                    .await
                    .map_err(|_| failure("An image attachment could not be read"))?
            }
            None => (FILE_TYPE.into(), bytes),
        };
        let snapshot = Image {
            media_type: kept,
            data: STANDARD.encode(bytes),
            path: None,
        };
        match media_type {
            Some(_) => result.images.push((path.clone(), snapshot)),
            None => result.files.push((path.clone(), snapshot)),
        }
    }
    Ok(result)
}
fn emit(
    tx: &mpsc::UnboundedSender<Result<AgentEvent, HarnessError>>,
    event: Result<AgentEvent, HarnessError>,
    stop: &tokio_util::sync::CancellationToken,
) -> bool {
    !stop.is_cancelled() && tx.send(event).is_ok()
}
fn send(
    engine: Engine,
    prompt: String,
    images: Vec<Image>,
    tx: mpsc::UnboundedSender<Event>,
    admission: tokio_util::sync::CancellationToken,
    delivery_id: Option<String>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let root = engine.root_id().await;
        let result = std::panic::AssertUnwindSafe(async {
            match delivery_id {
                Some(id) => {
                    engine
                        .send_delivery_with_cancel(id, prompt, images, &admission)
                        .await
                }
                None => engine
                    .send_with_cancel(prompt, images, &admission)
                    .await
                    .map(|()| SendOutcome::Started),
            }
        })
        .catch_unwind()
        .await;
        let error = match result {
            Ok(Ok(SendOutcome::Started)) => return,
            Ok(Ok(SendOutcome::AlreadyConsumed)) => {
                "This message was already accepted. Review the conversation before continuing."
                    .into()
            }
            Ok(Err(error)) => error.to_string(),
            Err(_) => "Native session failed. Inspect the durable journal before retrying.".into(),
        };
        let _ = tx.send(Event::Paused {
            agent_id: root,
            reason: error,
        });
    })
}
/// Summarizes a nearly full Intern conversation once its reply is out, so the
/// owner's next message never waits for it. Only Interns: their conversation
/// always goes on, while an ordinary chat may have just ended.
struct SummaryAhead {
    pause: tokio_util::sync::CancellationToken,
    task: JoinHandle<()>,
}
impl SummaryAhead {
    /// A quick reply comes first; well inside the window that keeps an idle
    /// runtime open.
    const PAUSE: std::time::Duration = std::time::Duration::from_secs(3);

    fn start(engine: Engine, stop: &tokio_util::sync::CancellationToken) -> Self {
        let pause = stop.child_token();
        let (waiting, stop) = (pause.clone(), stop.child_token());
        let task = tokio::spawn(async move {
            tokio::select! {biased;_=waiting.cancelled()=>return,_=tokio::time::sleep(Self::PAUSE)=>{}}
            if let Err(error) = engine.compact_ahead(&stop).await {
                tracing::debug!(%error, "summarizing ahead skipped; the next turn can still do it");
            }
        });
        Self { pause, task }
    }
    fn running(&self) -> bool {
        !self.task.is_finished()
    }
    /// A turn started during the pause. A summary already being written
    /// finishes beside it.
    fn yield_to_turn(&self) {
        self.pause.cancel();
    }
}
pub(super) async fn start(
    harness: NativeHarness,
    mut request: RunRequest,
    mut controls: RunControls,
    identity: Option<RunIdentity>,
) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
    let session = session_id(&request, &harness.device_id, identity.as_ref())?;
    let root = session.clone();
    let cwd = tokio::fs::canonicalize(&request.cwd).await?;
    if !tokio::fs::metadata(&cwd).await?.is_dir() {
        return Err(failure("The session checkout is not a directory"));
    }
    request.cwd = cwd.to_string_lossy().into_owned();
    let stop = controls.interrupt.child_token();
    let store = RootStore::acquire(&harness.profile, &root).map_err(failure)?;
    let mut saved = store.load().map_err(failure)?;
    if let Some(state) = &mut saved
        && state.lift_refusals()
    {
        store.save(state).map_err(failure)?;
    }
    if let (Some(state), Some(identity)) = (&mut saved, &identity)
        && state.withdraw_unread(&identity.sent_again)
    {
        store.save(state).map_err(failure)?;
    }
    if request.resume.is_some() && saved.is_none() {
        return Err(failure(
            "The saved Zuse conversation journal is missing. Restore it before resuming.",
        ));
    }
    checkout_manifest(
        store.directory(),
        &cwd,
        saved.is_some() || request.resume.is_some(),
    )
    .await
    .map_err(failure)?;
    let answers = identity
        .as_ref()
        .map(|identity| identity.answers.as_slice());
    let answers = answers.unwrap_or_default();
    let answered = !answers.is_empty()
        && saved
            .as_mut()
            .is_some_and(|state| answer_open_calls(state, answers));
    if answered && let Some(saved) = &saved {
        store.save(saved).map_err(failure)?;
    }
    // A message the agent has read before. While the conversation still waits
    // for its answer (the process died, the model request failed), any attempt
    // goes on from there: nothing is said or done twice. So does a turn whose
    // question is answered now. Answers that no call takes are said by the
    // prompt, as a message of their own. So is a message after a person stopped
    // its turn: the conversation has called the first one off.
    let read = match (&identity, &mut saved) {
        (Some(identity), Some(state)) if answers.is_empty() || answered => (answered
            || state
                .consumed_notifications
                .contains_key(&identity.message_id))
        .then_some((identity, state)),
        _ => None,
    };
    let mut resuming_request = false;
    if let Some((identity, state)) = read {
        let agent = state.agent(&root).map_err(failure)?;
        let finished = agent.status == zuse_harness::Status::Completed;
        resuming_request = !finished
            && (answered
                || agent.history.last().is_some_and(|message| {
                    !message.is_called_off()
                        && (message.role != zuse_harness::Role::Assistant
                            || message.has_tool_calls())
                }));
        if !resuming_request && (identity.resumed || answered) {
            // The same attempt never runs a second time. Its answer is saved.
            let answer = finished.then(|| agent.summary.clone());
            let lease = controls.execution_lease.take();
            let mut events = vec![
                AgentEvent::SessionStarted {
                    harness: HarnessId::Zuse,
                    model: state.model.clone(),
                    tools: vec![],
                    cwd: request.cwd.clone(),
                    session_id: session.clone(),
                    assistant_message_id: uuid::Uuid::new_v4().to_string(),
                },
                AgentEvent::DeliveryAcknowledged {
                    message_id: identity.message_id.clone(),
                },
            ];
            if let Some(text) = answer.clone().filter(|text| !text.is_empty()) {
                events.push(AgentEvent::TextDelta { text });
            }
            events.push(AgentEvent::Done {
                status: if finished {
                    DoneStatus::Completed
                } else {
                    DoneStatus::Interrupted
                },
                error: (!finished).then(|| "This message was already accepted before restart. Review the conversation and send a new message to continue.".into()),
                result: answer,
                session_id: Some(session),
            });
            return Ok(Box::pin(futures::stream::iter(events).map(move |event| {
                let _held = (&store, &lease);
                Ok(event)
            })));
        }
        if !resuming_request {
            // The conversation went on, so a Retry says it again.
            state.forget_delivery(&identity.message_id);
            store.save(state).map_err(failure)?;
        }
    }
    let retried = resuming_request && identity.as_ref().is_some_and(|identity| !identity.resumed);
    let pending = answers.is_empty()
        && identity.as_ref().is_some_and(|identity| {
            saved
                .as_ref()
                .is_some_and(|state| state.notifications.contains(&identity.message_id))
        });
    if pending
        && !retried
        && let Some(saved) = &saved
    {
        request.model = Some(saved.model.clone());
        request.reasoning = saved.reasoning.as_ref().and_then(|value| {
            serde_json::from_value(serde_json::Value::String(value.clone())).ok()
        });
    }
    drop(saved);
    // A new message has not reached the model yet: a refusal here ends its
    // turn as failed (safe to send again), never with an unknown outcome. A
    // message an earlier process already took may have run; it stays as is.
    let options = match harness.options(&request, &stop).await {
        Ok(options) => options,
        Err(error) if retried || !pending => return Err(error.not_started()),
        Err(error) => return Err(error),
    };
    let selected_model = options.model.clone();
    let initial = if pending {
        Attachments::default()
    } else {
        attachments(&request.attachments).await?
    };
    // An Intern's coordinator reads the repositories it works on.
    let linked = harness
        .interns
        .as_ref()
        .map(|interns| interns.linked_folders(&cwd))
        .unwrap_or_default();
    let tools = host::tools(&request, &harness.device_id)?;
    let callbacks = host::callbacks(&mut controls);
    callbacks
        .restore_attachments(store.directory())
        .map_err(failure)?;
    callbacks.authorize(&initial).map_err(failure)?;
    let initial_images = initial.inline();
    drop(initial);
    let attachment_callbacks = callbacks.clone();
    let mode = Arc::new(Mutex::new(host::mode(&request)));
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let notices = Arc::new(Notices(OnceLock::new()));
    let native = Arc::new(OnceLock::<Arc<NativeTools>>::new());
    let app = Arc::new(Application {
        models: harness.models.clone(),
        events: event_tx.clone(),
        stop: stop.clone(),
        callbacks: callbacks.clone(),
        mode: mode.clone(),
        tools,
        cwd: cwd.clone(),
        uploads: harness.uploads.clone(),
    });
    let host_app = app.clone();
    let native_slot = native.clone();
    let notice_host = notices.clone();
    let profile = harness.profile.clone();
    let command_host = harness.command_host.clone();
    let root_id = root.clone();
    let mode_source = mode.clone();
    let extension_mode = mode.clone();
    let extensions = harness.extensions.scope(
        cwd.clone(),
        Arc::new(move || format!("{:?}", *host::lock(&extension_mode))),
    );
    let engine = Engine::open_native_owned(store, options, move |directory| async move {
        let mut processes = ProcessOptions::new(root_id, directory.join("artifacts"), notice_host)?;
        processes.command_host = command_host;
        let mut env_command = tokio::process::Command::new(&processes.command_host);
        let env_command = tokio::task::spawn_blocking(move || {
            zuse_providers::compose_login_shell_path(&mut env_command);
            env_command
        })
        .await
        .map_err(|_| Error::Storage)?;
        let mut environment = std::env::vars().collect::<std::collections::BTreeMap<_, _>>();
        for (key, value) in env_command.as_std().get_envs() {
            if let Some(value) = value {
                environment.insert(
                    key.to_string_lossy().into_owned(),
                    value.to_string_lossy().into_owned(),
                );
            }
        }
        processes.env = Some(environment);
        let native = Arc::new(
            NativeTools::open(NativeOptions {
                extensions,
                cwd: host_app.cwd.clone(),
                linked,
                lock_directory: profile.join("harness/file-locks"),
                processes,
                runtime_mode: Arc::new(move || *host::lock(&mode_source)),
                callbacks: Some(callbacks),
                ripgrep: std::env::var_os("ZUSE_RG_EXECUTABLE")
                    .unwrap_or_else(|| "rg".into())
                    .into(),
            })
            .await?,
        );
        let composed = native.clone().attach(host_app as Arc<dyn Host>)?;
        let _ = native_slot.set(native);
        Ok(composed)
    })
    .await
    .map_err(failure)?;
    let _ = notices.0.set(engine.downgrade());
    engine.set_permission_mode(host::permission_mode(&request));
    let native = native
        .get()
        .cloned()
        .ok_or_else(|| failure("Native tools did not initialize"))?;
    // Never full either, or the end of a turn could not be said.
    let (tx, rx) = mpsc::unbounded_channel();
    let stream_stop = stop.clone();
    tokio::spawn(async move {
        let _lease = controls.execution_lease.take();
        let mut mapper = Mapper::new(root.clone(), request.cwd.clone(), session.clone());
        let started = AgentEvent::SessionStarted {
            harness: HarnessId::Zuse,
            model: selected_model,
            tools: engine.tool_names(),
            cwd: request.cwd.clone(),
            session_id: session.clone(),
            assistant_message_id: uuid::Uuid::new_v4().to_string(),
        };
        let mut task = None;
        let mut working = true;
        let mut admitted = false;
        let mut stopped = false;
        let mut admission = tokio_util::sync::CancellationToken::new();
        let initial_delivery = (!resuming_request)
            .then(|| {
                identity
                    .as_ref()
                    .filter(|identity| identity.answers.is_empty())
                    .map(|identity| identity.message_id.clone())
            })
            .flatten();
        if let Some(id) = &initial_delivery {
            controls.turn.register_steer(id);
        }
        if controls.turn.stop_requested().now_or_never().is_some() {
            stopped = true;
            admission.cancel();
            if let Some(id) = &initial_delivery {
                if let Err(error) = engine.withdraw_deliveries(std::slice::from_ref(id)).await {
                    let _ = emit(&tx, Err(failure(error)), &stop);
                    stop.cancel();
                }
            }
        }
        if tx.send(Ok(started)).is_ok() {
            task = Some(send(
                engine.clone(),
                if resuming_request {
                    String::new()
                } else {
                    request.prompt.clone()
                },
                initial_images,
                event_tx.clone(),
                admission.clone(),
                initial_delivery.clone(),
            ));
        } else {
            stop.cancel();
        }
        let mut ticker = tokio::time::interval(std::time::Duration::from_millis(100));
        let mut steering_open = true;
        let mut ahead: Option<SummaryAhead> = None;
        let mut chosen = (request.model.clone(), request.reasoning);
        // Mail an earlier process left unread, which this one read with its own
        // message (see `RunIdentity::sent_again` for what it does not read).
        // The host does not know that and may hand it over again.
        let mut read_along = std::collections::HashSet::new();
        // A failed turn ends the runtime, which says so as its last word: what
        // it still held is the host's again by then, and its journal free.
        let mut failed = vec![];
        loop {
            controls.turn.set_background(
                engine
                    .background_count()
                    .saturating_sub(usize::from(working))
                    + usize::from(ahead.as_ref().is_some_and(SummaryAhead::running))
                    + native
                        .processes
                        .list(&root)
                        .iter()
                        .filter(|p| p.status == ProcessStatus::Running)
                        .count(),
            );
            tokio::select! {
                biased;
                _=stop.cancelled()=>break,
                _=tx.closed()=>break,
                _=controls.turn.stop_requested()=>{
                    admission.cancel();
                    stopped = true;
                    if engine.stop_turn().await.is_err() { break; }
                    let unread = |id: &&String| controls.turn.steer_cancelled(id);
                    let unread = mapper.steers.iter().chain(&initial_delivery).filter(unread).cloned().collect::<Vec<_>>();
                    // Only a computer going to sleep stops a turn like this:
                    // the turn is over, and a message the agent has not read
                    // is sent again.
                    match engine.withdraw_deliveries(&unread).await {
                        Ok(ids) => for id in ids { mapper.steers.remove(&id); controls.turn.forget_steer(&id); },
                        Err(error) => { let _ = emit(&tx, Err(failure(error)), &stop); break; }
                    }
                },
                event=events.recv()=>{
                    let Some(event) = event else { break; };
                    let is_root = Mapper::agent(&event) == root;
                    if is_root { admitted = true; }
                    let ended = is_root && matches!(event, Event::Completed { .. } | Event::Paused { .. });
                    let answered = is_root && !stopped && matches!(event, Event::Completed { .. });
                    if ended {
                        if let Some(task) = task.take() { let _ = task.await; }
                        working = false;
                    }
                    let route = match engine.route(Mapper::agent(&event)).await {
                        Ok(route) => route,
                        Err(error) => { let _ = emit(&tx, Err(failure(error)), &stop); break; }
                    };
                    if let Event::MailConsumed { delivery_id, .. } = &event {
                        controls.turn.forget_steer(delivery_id);
                        if !mapper.steers.contains(delivery_id) && initial_delivery.as_ref() != Some(delivery_id) {
                            read_along.insert(delivery_id.clone());
                        }
                    }
                    let translated = mapper.translate(event, &route, stopped);
                    if ended { controls.turn.set_background(engine.background_count() + native.processes.list(&root).iter().filter(|p| p.status == ProcessStatus::Running).count()); }
                    if ended && matches!(translated.last(), Some(AgentEvent::Done { status: DoneStatus::Errored, .. })) {
                        failed = translated;
                        break;
                    }
                    for event in translated { if !emit(&tx, Ok(event), &stop) { stop.cancel(); break; } }
                    if ended { stopped = false; }
                    if answered && app.coordinator()
                        && !ahead.as_ref().is_some_and(SummaryAhead::running)
                        && engine.compaction_due().await.unwrap_or(false)
                    {
                        ahead = Some(SummaryAhead::start(engine.clone(), &stop));
                    }
                },
                steer=controls.steering.recv(), if steering_open && (!working || admitted)=>{
                    let Some(steer) = steer else { steering_open = false; continue; };
                    let result = async {
                        let id = steer.message_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                        controls.turn.register_steer(&id);
                        if controls.turn.steer_cancelled(&id) {
                            controls.turn.forget_steer(&id);
                            return Ok(());
                        }
                        // Read, and sent again. The turn at work has it, and so
                        // had the one that read it along with its own message.
                        // Otherwise it is a new attempt.
                        if !working && !read_along.contains(&id) {
                            engine.forget_deliveries(std::slice::from_ref(&id)).await.map_err(failure)?;
                        } else if engine.acknowledge_consumed_delivery(&id).await.map_err(failure)? {
                            mapper.replays.insert(id);
                            return Ok(());
                        }
                        if let Some(config) = steer.config {
                            if tokio::fs::canonicalize(&config.cwd).await? != PathBuf::from(&request.cwd) || (config.mcp.is_some() && config.mcp != request.mcp) { return Err(failure("The next prompt needs a different native runtime")); }
                            // A turn at work has all it needs for the model it
                            // runs on. To ask the server again would hold up
                            // its words, and end it when there is no answer.
                            let choice = (config.model.clone(), config.reasoning);
                            if !working || choice != chosen {
                                engine.reconfigure(harness.options(&config, &stop).await?).await.map_err(failure)?;
                                chosen = choice;
                            }
                            *host::lock(&mode) = host::mode(&config);
                            engine.set_permission_mode(host::permission_mode(&config));
                        }
                        let attachments = attachments(&steer.attachments).await?;
                        attachment_callbacks.authorize(&attachments).map_err(failure)?;
                        mapper.steers.insert(id.clone());
                        engine.enqueue(id, &root, steer.prompt, attachments.inline(), working).await.map_err(failure)?;
                        if let Some(ahead) = &ahead { ahead.yield_to_turn(); }
                        if !working { admission = tokio_util::sync::CancellationToken::new(); admitted = false; stopped = false; working = true; task = Some(send(engine.clone(), String::new(), vec![], event_tx.clone(), admission.clone(), None)); }
                        Ok::<_, HarnessError>(())
                    }.await;
                    if let Err(error) = result { let _ = emit(&tx, Err(error), &stop); break; }
                },
                _=ticker.tick()=>{},
            }
        }
        let ended_itself = !stop.is_cancelled() && !tx.is_closed();
        tracing::info!("STOPWATCH agent loop left");
        stop.cancel();
        admission.cancel();
        if let Some(ahead) = ahead {
            let _ = ahead.task.await;
        }
        // Freeze runners before forgetting only the deliveries a Stop dropped,
        // so that each can be sent again. A dropped stream must retain
        // retryable mail.
        let _ = engine.interrupt(None).await;
        if controls.turn.stopped_by_person()
            && let Err(error) = engine.call_off().await
        {
            tracing::warn!(%error, "the conversation does not say that its turn was stopped");
        }
        let dropped = mapper
            .steers
            .iter()
            .chain(initial_delivery.iter())
            .filter(|id| controls.turn.steer_cancelled(id))
            .cloned()
            .collect::<Vec<_>>();
        if let Err(error) = engine.forget_deliveries(&dropped).await {
            let _ = tx.send(Err(failure(error)));
        }
        // The host sends again what a runtime that ended by itself never read.
        // Kept here, the next turn would read all of it at once.
        if ended_itself {
            let steers = mapper.steers.iter().cloned().collect::<Vec<_>>();
            if let Err(error) = engine.withdraw_deliveries(&steers).await {
                tracing::warn!(%error, "unread messages stay in the journal of a failed turn");
            }
        }
        let _ = engine.close().await;
        if let Some(task) = task {
            let _ = task.await;
        }
        // One that began to read a message just then has it: it is the turn's.
        while ended_itself && let Ok(event) = events.try_recv() {
            if let Event::MailConsumed { agent_id, .. } = &event
                && *agent_id == root
                && let Ok(route) = engine.route(&root).await
            {
                for event in mapper.translate(event, &route, stopped) {
                    let _ = tx.send(Ok(event));
                }
            }
        }
        drop(engine);
        tracing::info!("STOPWATCH agent closed");
        controls.turn.set_background(0);
        harness.models.remove_root(&root);
        for event in failed {
            let _ = tx.send(Ok(event));
        }
        if working {
            let _ = tx.send(Ok(AgentEvent::Done {
                status: DoneStatus::Interrupted,
                result: None,
                error: None,
                session_id: Some(session),
            }));
        }
    });
    let guard = stream_stop.drop_guard();
    Ok(Box::pin(futures::stream::unfold(
        (rx, guard),
        |(mut rx, guard)| async move { rx.recv().await.map(|event| (event, (rx, guard))) },
    )))
}
