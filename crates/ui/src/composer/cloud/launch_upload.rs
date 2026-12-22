//! A new chat's first-message files upload while its computer starts:
//!
//! ```text
//! Send ─▶ create (files declared, bytes not sent yet) ─▶ accepted, computer starting
//!           └─▶ files upload to the new computer's storage ─▶ all committed ─▶ chat opens
//!                 ├─ a slow or dropped request times out and is sent again, with backoff
//!                 └─ out of attempts ─▶ Retry (same files, same computer) / Remove
//! ```
//!
//! The server holds the first turn until every declared file is committed,
//! so the turn starts with its files. That hold ends after
//! `PENDING_ASSET_WAIT_MS` (15 minutes): past it the computer takes the turn
//! and reports the missing file. The whole upload therefore gets
//! [`crate::uploads::UPLOAD_BUDGET`], well inside that hold, and stops with Retry and Remove
//! when it runs out, before the turn could start without its file.
use super::*;
use crate::uploads::digest;
pub(super) use crate::uploads::{
    Failure, PAINT_INTERVAL, Progress, STORAGE_ROUTE, asset_call, direct_call, upload_files,
};
use zuse_protocol::cloud_assets::{committed_name, mime_for_name};

/// The create request's `pendingAttachments`: what each file's commit will
/// record.
pub(super) fn pending_attachments(files: &[StagedAttachment]) -> Vec<Value> {
    files
        .iter()
        .map(|file| {
            let name = committed_name(&file.name);
            let mime = mime_for_name(name);
            json!({
                "uploadId": file.id,
                "mimeType": mime,
                "originalName": name,
                "sizeBytes": file.bytes().len(),
                "sha256": digest(file.bytes()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uploads::{ATTEMPTS, CHUNK_TIMEOUT, backoff};
    use futures::FutureExt as _;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use zuse_protocol::cloud_assets::CHUNK_BYTES;

    fn file(name: &str, len: usize) -> StagedAttachment {
        StagedAttachment::from_file(name, vec![7u8; len])
    }

    /// Replies to chunk and commit calls like the server would.
    fn reply(method: &str, params: &Value, files: &[StagedAttachment]) -> Value {
        if method == methods::UPLOAD_COMMIT {
            let file = files
                .iter()
                .find(|file| file.id == params["uploadId"])
                .unwrap();
            return json!({"asset":{"sizeBytes":file.bytes().len(),"sha256":digest(file.bytes())}});
        }
        json!({})
    }

    /// A request that never answers times out, says so, and is sent again.
    #[gpui::test]
    async fn a_stalled_upload_times_out_and_retries(cx: &mut gpui::TestAppContext) {
        let files = vec![file("notes.txt", 100)];
        let progress = Progress::new(&files);
        let calls = Rc::new(RefCell::new(Vec::<(&'static str, u64)>::new()));
        let seen = files.clone();
        let log = calls.clone();
        let call = move |method: &'static str, params: Value| {
            let first = !log.borrow().iter().any(|(m, _)| *m == method);
            log.borrow_mut()
                .push((method, params["seq"].as_u64().unwrap_or(0)));
            let value = reply(method, &params, &seen);
            async move {
                if first && method == methods::UPLOAD_CHUNK {
                    futures::future::pending::<()>().await;
                }
                Ok(value)
            }
            .boxed_local()
        };
        let executor = cx.background_executor.clone();
        let upload = upload_files(&call, &executor, &STORAGE_ROUTE, &files, &progress);
        futures::pin_mut!(upload);
        assert!(futures::poll!(upload.as_mut()).is_pending());
        cx.background_executor.advance_clock(CHUNK_TIMEOUT);
        cx.run_until_parked();
        assert!(futures::poll!(upload.as_mut()).is_pending());
        assert_eq!(progress.label(), "Retrying upload · 0%");
        cx.background_executor.advance_clock(backoff(1));
        cx.run_until_parked();
        let result = futures::poll!(upload.as_mut());
        assert!(
            matches!(result, std::task::Poll::Ready(Ok(()))),
            "{result:?}"
        );
        let calls = calls.borrow();
        let chunks = calls
            .iter()
            .filter(|(method, _)| *method == methods::UPLOAD_CHUNK)
            .count();
        assert_eq!(chunks, 2, "the stalled chunk is sent once more");
        assert_eq!(progress.label(), "Uploading notes.txt · 100%");
    }

    /// The engine lost the chunks before the commit (it restarted): the file
    /// is still here, so it is uploaded again instead of failing forever.
    #[gpui::test]
    async fn a_file_whose_staging_expired_is_uploaded_again(cx: &mut gpui::TestAppContext) {
        let files = vec![file("shot.png", CHUNK_BYTES + 10)];
        let progress = Progress::new(&files);
        let calls = Rc::new(RefCell::new(Vec::<&'static str>::new()));
        let (seen, log) = (files.clone(), calls.clone());
        let call = move |method: &'static str, params: Value| {
            log.borrow_mut().push(method);
            let commits = log
                .borrow()
                .iter()
                .filter(|m| **m == methods::UPLOAD_COMMIT)
                .count();
            let expired = method == methods::UPLOAD_COMMIT && commits == 1;
            let value = reply(method, &params, &seen);
            async move {
                if expired {
                    Err(zuse_protocol::cloud_assets::STAGING_EXPIRED.into())
                } else {
                    Ok(value)
                }
            }
            .boxed_local()
        };
        let executor = cx.background_executor.clone();
        let upload = upload_files(&call, &executor, &STORAGE_ROUTE, &files, &progress);
        futures::pin_mut!(upload);
        assert!(matches!(
            futures::poll!(upload.as_mut()),
            std::task::Poll::Ready(Ok(()))
        ));
        let (chunk, commit) = (methods::UPLOAD_CHUNK, methods::UPLOAD_COMMIT);
        assert_eq!(
            *calls.borrow(),
            [chunk, chunk, commit, chunk, chunk, commit]
        );
        assert_eq!(progress.assets(&files).len(), 1);
        assert_eq!(progress.percent(), 100);
    }

    /// A Retry after one file committed and the next failed starts at the
    /// file that failed, with the committed one counted as sent.
    #[gpui::test]
    async fn a_retry_skips_files_already_committed(cx: &mut gpui::TestAppContext) {
        let files = vec![file("first.png", 100), file("second.png", 300)];
        let failing = Rc::new(std::cell::Cell::new(true));
        let calls = Rc::new(RefCell::new(Vec::<String>::new()));
        let (seen, log, fail) = (files.clone(), calls.clone(), failing.clone());
        let call = move |method: &'static str, params: Value| {
            let upload = params["uploadId"].as_str().unwrap().to_owned();
            log.borrow_mut().push(upload.clone());
            let refuse = fail.get() && upload == seen[1].id;
            let value = reply(method, &params, &seen);
            async move {
                if refuse {
                    Err("Cloud service is unavailable.".into())
                } else {
                    Ok(value)
                }
            }
            .boxed_local()
        };
        let executor = cx.background_executor.clone();
        let first = Progress::new(&files);
        let upload = upload_files(&call, &executor, &STORAGE_ROUTE, &files, &first);
        futures::pin_mut!(upload);
        for attempt in 1..ATTEMPTS {
            assert!(futures::poll!(upload.as_mut()).is_pending());
            cx.background_executor.advance_clock(backoff(attempt));
        }
        assert!(matches!(
            futures::poll!(upload.as_mut()),
            std::task::Poll::Ready(Err(_))
        ));
        failing.set(false);
        calls.borrow_mut().clear();
        let retry = Progress::resume(&files, Some(&first));
        assert_eq!(retry.sent(), 100, "the committed file counts as sent");
        let upload = upload_files(&call, &executor, &STORAGE_ROUTE, &files, &retry);
        futures::pin_mut!(upload);
        assert!(matches!(
            futures::poll!(upload.as_mut()),
            std::task::Poll::Ready(Ok(()))
        ));
        assert!(
            calls.borrow().iter().all(|id| *id == files[1].id),
            "only the failed file is sent again"
        );
        assert_eq!(retry.percent(), 100);
    }

    /// A controller that admits the create at once. Chunk uploads wait for
    /// `open` (or fail when `failing`).
    #[derive(Default)]
    struct Controller {
        calls: std::sync::Mutex<Vec<(String, Value)>>,
        open: tokio::sync::Notify,
        opened: std::sync::atomic::AtomicBool,
        failing: bool,
        /// The server refuses the create.
        refuse_create: bool,
    }
    impl Controller {
        fn methods(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(method, params)| match params["method"].as_str() {
                    Some(inner) => format!("{method}/{inner}"),
                    None => method.clone(),
                })
                .collect()
        }
    }
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Controller {
        async fn handle(
            &self,
            method: &str,
            params: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            self.calls
                .lock()
                .unwrap()
                .push((method.into(), params.clone()));
            match method {
                methods::CLOUD_CREATE if self.refuse_create => Err(zuse_rpc::RpcError::Failed(
                    "Cloud service is unavailable.".into(),
                )),
                methods::CLOUD_CREATE => zuse_rpc::RpcReply::value(&json!({"workspace":{
                    "workspaceId":"ws","initialSessionId":"session",
                    "commandDeliveryMode":"server-admitted-v2","commandAdmissionVersion":2}})),
                methods::CLOUD_TASK_ASSET if self.failing => Err(zuse_rpc::RpcError::Failed(
                    "Cloud service is unavailable.".into(),
                )),
                methods::CLOUD_TASK_ASSET if params["method"] == methods::UPLOAD_CHUNK => {
                    while !self.opened.load(Ordering::SeqCst) {
                        let wait = self.open.notified();
                        if self.opened.load(Ordering::SeqCst) {
                            break;
                        }
                        wait.await;
                    }
                    zuse_rpc::RpcReply::value(&json!({"data":{}}))
                }
                methods::CLOUD_TASK_ASSET => {
                    let bytes = vec![7u8; 1000];
                    zuse_rpc::RpcReply::value(&json!({"data":{"asset":{
                        "sizeBytes":bytes.len(),"sha256":digest(&bytes)}}}))
                }
                _ => zuse_rpc::RpcReply::value(&json!({})),
            }
        }
    }

    /// A composer about to start a new cloud chat with `shot.png` attached,
    /// on a server that holds the first turn for files still uploading.
    fn launching(
        cx: &mut gpui::TestAppContext,
        runtime: &tokio::runtime::Runtime,
        controller: Arc<Controller>,
    ) -> gpui::Entity<Composer> {
        cx.update(|cx| gpui_tokio::init_from_handle(cx, runtime.handle().clone()));
        let engine =
            crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(controller));
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.apply_cloud_account(json!({"user":{"id":"fixture-user"},"orgId":null}));
            state.set_test_engine(engine);
            state
        });
        cx.update(|cx| crate::computers::claim_this_computer(&state, cx));
        let composer = cx.new(|cx| Composer::new(state, cx));
        composer.update(cx, |c, cx| {
            let context = json!({"accountId":"fixture-user","ownerId":"fixture-user","organizationId":null,
                "commandAdmissionVersion":2,"launchAttachmentHoldVersion":1,
                "computerCapabilities":{"providers":[{"id":"boxd","configured":true,"managedBaseReady":true,
                    "commandAdmissionVersion":2,"preservesDisk":true,"preservesMemory":true,
                    "supportsSnapshots":true,"supportsDocker":false,
                    "sizes":[{"id":"default","label":"Standard","vcpus":2,"memoryMib":2048,"diskGib":8}],
                    "unavailableReason":null}]},
                "providerAgentCatalogs":{"boxd":{"providers":[{"id":"codex","name":"Codex",
                    "defaultModel":"fixture-model","models":[{"id":"fixture-model","label":"Fixture"}]}]}},
                "agentConnections":[{"agent":"codex","state":"connected","connectionId":"codex-connection"}]});
            c.pickers.update(cx, |p, cx| {
                p.seed_cloud_creation_for_test(
                    context,
                    json!({"projectId":"repository","accountId":"fixture-user","providerId":"boxd",
                        "defaultBranch":"main","canCreate":true}),
                    cx,
                )
            });
            let key = c.current_key.clone();
            c.drafts.insert_files(&key, vec![file("shot.png", 1000)]);
            c.input
                .update(cx, |input, cx| input.set_text("Look at this", cx));
        });
        composer
    }

    /// Run the app and the controller until `done` holds (or give up).
    fn drive(
        cx: &mut gpui::TestAppContext,
        runtime: &tokio::runtime::Runtime,
        mut done: impl FnMut(&mut gpui::TestAppContext) -> bool,
    ) {
        for _ in 0..400 {
            cx.run_until_parked();
            if done(cx) {
                return;
            }
            runtime.block_on(tokio::time::sleep(Duration::from_millis(2)));
            cx.executor().advance_clock(Duration::from_secs(1));
        }
        panic!("the launch did not get there");
    }

    /// A new chat's first message carries its annotation; a launch that
    /// doesn't go ahead puts it back on the draft once.
    #[gpui::test]
    fn a_launch_sends_its_annotation_and_returns_it(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        for rejected in [true, false] {
            let composer = launching(cx, &runtime, Arc::new(Controller::default()));
            composer.update(cx, |c, cx| {
                let note = crate::context_items::chat_annotation("", "Quoted", "Fix this part");
                let prompt = crate::context_items::with_contexts("Look at this", &[note.clone()]);
                c.stage_context(note.clone(), cx);
                assert!(c.send_cloud("Look at this".into(), cx));
                assert_eq!(c.cloud.request.as_ref().unwrap()["firstMessage"], prompt);
                assert!(c.staged_contexts(cx).is_empty());
                if rejected {
                    c.cloud_create_failure("This staging account has reached its computer limit. Your new message has not been queued.".into(), cx);
                } else {
                    c.discard_cloud_launch(cx);
                }
                assert!(c.cloud.request.is_none());
                assert_eq!(c.input.read(cx).text(), "Look at this");
                assert_eq!(c.staged().len(), 1);
                assert_eq!(c.staged_contexts(cx), [note]);
            });
        }
    }

    /// An upload that keeps failing stops with Retry and Remove. Remove
    /// archives the started computer and keeps the message, without the
    /// file, as the draft.
    #[gpui::test]
    fn a_failed_upload_offers_retry_and_remove(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let controller = Arc::new(Controller {
            failing: true,
            ..Default::default()
        });
        let composer = launching(cx, &runtime, controller.clone());
        composer.update(cx, |c, cx| assert!(c.send_cloud("Look at this".into(), cx)));
        drive(cx, &runtime, |cx| {
            composer.read_with(cx, |c, _| c.launch_upload_failed())
        });
        let chunks = controller
            .methods()
            .iter()
            .filter(|m| m.ends_with(methods::UPLOAD_CHUNK))
            .count();
        assert_eq!(chunks, ATTEMPTS as usize, "sent again before giving up");
        composer.update(cx, |c, cx| {
            assert_eq!(
                c.cloud_creation_activity(cx),
                Some((
                    "Couldn't upload shot.png: Zuse cloud couldn't be reached. Your message is saved here.".into(),
                    false
                ))
            );
            c.remove_failed_cloud_upload(cx);
            assert!(c.cloud.request.is_none());
            assert_eq!(c.input.read(cx).text(), "Look at this");
            assert!(c.staged().iter().all(|file| file.name != "shot.png"));
        });
        drive(cx, &runtime, |_| {
            controller
                .methods()
                .iter()
                .any(|m| m == methods::CLOUD_ARCHIVE)
        });
        let archive = controller
            .calls
            .lock()
            .unwrap()
            .iter()
            .find(|(method, _)| method == methods::CLOUD_ARCHIVE)
            .map(|(_, params)| params.clone())
            .unwrap();
        assert_eq!(archive["workspaceId"], "ws");
    }
}
