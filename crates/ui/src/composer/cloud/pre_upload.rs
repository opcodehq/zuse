//! A cloud chat's files upload the moment they are attached, so Send only
//! has the message left:
//!
//! ```text
//! attach ─▶ shrink ─▶ sealed parts straight to object storage ─▶ commit
//!            (a ring on the chip meanwhile)
//! Send ─▶ every file committed ─▶ the message goes with them
//!      ├─ some still uploading ─▶ waits for them, then the message
//!      └─ one failed ─▶ that file goes the usual way at Send (send_upload)
//! chip removed, or the composer gone ─▶ stop: requests in flight finish,
//!      the rest never go, and the server deletes what landed
//! ```
//!
//! A commit binds a file to its chat's computer, not to a message, so it is
//! safe ahead of Send. Each upload has its own id, so a file removed and
//! brought back (Undo) uploads afresh instead of reusing a deleted one. The
//! bytes only ever go straight to object storage (`directOnly`): a server
//! that can't hand out links never receives them, and those files go at Send
//! as before.
use super::launch_upload;
use super::*;
use futures::FutureExt as _;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// What an upload ended with: what the server recorded for the file, or why
/// it didn't.
type Outcome = Result<Value, String>;
type Pending = futures::future::Shared<futures::future::LocalBoxFuture<'static, Outcome>>;

/// The discard of a stopped upload.
const DISCARD_TIMEOUT: Duration = Duration::from_secs(30);

/// The computer a file was uploaded for, under this account.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Destination {
    workspace: String,
    account: String,
    organization: Option<String>,
}
impl Destination {
    fn of(target: &crate::state::CloudTarget) -> Self {
        Self {
            workspace: target.workspace.clone(),
            account: target.subject.clone(),
            organization: target.organization.clone(),
        }
    }
}

/// One attached file's upload.
struct Entry {
    destination: Destination,
    target: crate::state::CloudTarget,
    /// The upload's own id (not the file's): what a discard names.
    upload: String,
    ring: chip::UploadRing,
    stopped: Arc<AtomicBool>,
    /// Set once the upload ended.
    settled: Rc<RefCell<Option<Outcome>>>,
    pending: Pending,
    /// A message took it: it is no longer the draft's to stop.
    claimed: bool,
}

/// Uploads of the files in this composer's drafts, by file id.
#[derive(Default)]
pub(in crate::composer) struct State {
    entries: HashMap<String, Entry>,
}

/// A file a message took, still uploading or done.
pub(super) struct Claimed {
    pub file: String,
    ring: chip::UploadRing,
    pending: Pending,
}

impl State {
    /// Stop `entry`'s upload: what is in flight finishes, nothing more goes,
    /// and what reached storage is deleted (by the upload itself once it
    /// ends, or here if it already has).
    fn stop(entry: Entry, cx: &mut Context<Composer>) {
        entry
            .stopped
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if entry.settled.borrow().is_some() {
            discard(entry.target, entry.upload, cx);
        }
    }
}

/// Ask the server to delete an upload no message took.
fn discard(target: crate::state::CloudTarget, upload: String, cx: &mut Context<Composer>) {
    cx.spawn(async move |_, _| {
        let call = launch_upload::asset_call(
            &target.controller,
            &target.workspace,
            &target.subject,
            target.organization.as_deref(),
        );
        if let Err(error) = call(
            zuse_protocol::cloud_assets::DISCARD,
            json!({"uploadId": upload}),
            DISCARD_TIMEOUT,
        )
        .await
        {
            // It expires on the server instead.
            tracing::warn!(%error, "a removed attachment's upload wasn't discarded");
        }
    })
    .detach();
}

impl Composer {
    /// Start uploads for the draft's new files, and stop those of files that
    /// left every draft. Only a cloud chat's composer uploads ahead: its
    /// computer can take files now. A new chat's files go once its computer
    /// exists, beside its start.
    pub(in crate::composer) fn reconcile_pre_uploads(&mut self, cx: &mut Context<Self>) {
        let target = self.cloud.native.as_ref().map(|task| task.target.clone());
        let destination = target.as_ref().map(Destination::of);
        // Every draft's files, including one set aside while a queued
        // message is edited.
        let live: std::collections::HashSet<&str> = self
            .attachments
            .values()
            .flatten()
            .chain(self.queue_edit_draft.iter().flat_map(|(_, files, _)| files))
            .map(|file| file.id.as_str())
            .collect();
        let draft: std::collections::HashSet<&str> =
            self.staged().iter().map(|file| file.id.as_str()).collect();
        // Gone from every draft, or bound for another computer than the one
        // this draft now goes to.
        let gone: Vec<String> = self
            .cloud
            .pre_upload
            .entries
            .iter()
            .filter(|(id, entry)| {
                !entry.claimed
                    && (!live.contains(id.as_str())
                        || (draft.contains(id.as_str())
                            && destination.as_ref() != Some(&entry.destination)))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            if let Some(entry) = self.cloud.pre_upload.entries.remove(&id) {
                State::stop(entry, cx);
            }
        }
        // A queued message being edited keeps its own files.
        let editing_queue = self.queue_edit_draft.is_some() || self.queue_edit_saving.is_some();
        if let Some(target) = target
            && !self.cloud.registering
            && !editing_queue
        {
            let fresh: Vec<StagedAttachment> = self
                .staged()
                .iter()
                .filter(|file| !self.cloud.pre_upload.entries.contains_key(&file.id))
                // A type storage can't take is explained at Send.
                .filter(|file| {
                    zuse_protocol::cloud_assets::mime_for_name(
                        zuse_protocol::cloud_assets::committed_name(&file.name),
                    )
                    .is_some()
                })
                .cloned()
                .collect();
            for file in fresh {
                let entry = start(file.clone(), target.clone(), cx);
                self.cloud.pre_upload.entries.insert(file.id, entry);
            }
        }
        self.paint_upload_rings(cx);
    }

    /// Hand the editor the rings of the draft's files still uploading.
    pub(super) fn paint_upload_rings(&mut self, cx: &mut Context<Self>) {
        let rings: HashMap<u32, chip::UploadRing> = self
            .staged()
            .iter()
            .filter_map(|file| {
                let entry = self.cloud.pre_upload.entries.get(&file.id)?;
                let index = file.mention?;
                (entry.settled.borrow().is_none()).then(|| (index, entry.ring.clone()))
            })
            .collect();
        self.input
            .update(cx, |input, cx| input.set_upload_rings(rings, cx));
    }

    /// The uploads of `files` going to `target`, now a message's: they are
    /// no longer stopped when the draft lets go of them. Uploads for another
    /// computer are stopped.
    pub(super) fn claim_pre_uploads(
        &mut self,
        target: &crate::state::CloudTarget,
        files: &[StagedAttachment],
        cx: &mut Context<Self>,
    ) {
        let destination = Destination::of(target);
        for file in files {
            let Some(entry) = self.cloud.pre_upload.entries.get_mut(&file.id) else {
                continue;
            };
            if entry.destination == destination {
                entry.claimed = true;
            } else if let Some(entry) = self.cloud.pre_upload.entries.remove(&file.id) {
                State::stop(entry, cx);
            }
        }
    }

    /// Take the uploads a message claimed for `files` to `target`.
    pub(super) fn take_pre_uploads(
        &mut self,
        target: &crate::state::CloudTarget,
        files: &[StagedAttachment],
    ) -> Vec<Claimed> {
        let destination = Destination::of(target);
        files
            .iter()
            .filter_map(|file| {
                let entry = self.cloud.pre_upload.entries.get(&file.id)?;
                if !entry.claimed || entry.destination != destination {
                    return None;
                }
                let entry = self.cloud.pre_upload.entries.remove(&file.id)?;
                Some(Claimed {
                    file: file.id.clone(),
                    ring: entry.ring,
                    pending: entry.pending,
                })
            })
            .collect()
    }
}

/// Wait for a message's claimed uploads, adding their bytes to `progress`
/// as they go up, and record each committed file there. The files whose
/// upload failed are left for the usual path.
pub(super) async fn finish(
    this: &gpui::WeakEntity<Composer>,
    cx: &mut gpui::AsyncApp,
    claimed: Vec<Claimed>,
    staged: &[StagedAttachment],
    progress: &launch_upload::Progress,
) -> Result<(), ()> {
    let executor = cx.background_executor().clone();
    let rings: Vec<chip::UploadRing> = claimed.iter().map(|c| c.ring.clone()).collect();
    let base = progress.sent();
    let all = futures::future::join_all(claimed.iter().map(|c| c.pending.clone()));
    futures::pin_mut!(all);
    let outcomes = loop {
        let paint = executor.timer(launch_upload::PAINT_INTERVAL);
        match futures::future::select(all.as_mut(), paint).await {
            futures::future::Either::Left((outcomes, _)) => break outcomes,
            futures::future::Either::Right(_) => {
                let up: u64 = rings
                    .iter()
                    .map(|ring| ring.sent.load(std::sync::atomic::Ordering::Relaxed))
                    .sum();
                progress.set_sent(base + up);
                this.update(cx, |_, cx| cx.notify()).map_err(|_| ())?;
            }
        }
    };
    progress.set_sent(base);
    for (claimed, outcome) in claimed.iter().zip(outcomes) {
        let Some(file) = staged.iter().find(|file| file.id == claimed.file) else {
            continue;
        };
        match outcome {
            Ok(asset) => progress.mark_committed(file, asset),
            Err(error) => {
                tracing::warn!(%error, "a file uploaded on attach goes again at Send");
            }
        }
    }
    Ok(())
}

/// Upload `file` to `target`'s computer now, ahead of Send.
fn start(
    file: StagedAttachment,
    target: crate::state::CloudTarget,
    cx: &mut Context<Composer>,
) -> Entry {
    let (sender, receiver) = futures::channel::oneshot::channel::<Outcome>();
    let pending: Pending = receiver
        .map(|outcome| outcome.unwrap_or_else(|_| Err(launch_upload::STOPPED.into())))
        .boxed_local()
        .shared();
    let ring = chip::UploadRing::default();
    ring.total.store(
        file.bytes().len() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    let stopped = Arc::new(AtomicBool::new(false));
    let settled = Rc::new(RefCell::new(None));
    let upload = uuid::Uuid::new_v4().simple().to_string();
    let entry = Entry {
        destination: Destination::of(&target),
        target: target.clone(),
        upload: upload.clone(),
        ring: ring.clone(),
        stopped: stopped.clone(),
        settled: settled.clone(),
        pending,
        claimed: false,
    };
    // Detached: a composer that goes away stops it, and it still deletes
    // what it uploaded.
    cx.spawn(async move |this, cx| {
        let executor = cx.background_executor().clone();
        let shrunk = executor
            .spawn(async move { crate::attachments::shrink_for_cloud(vec![file]) })
            .await;
        let Some(mut file) = shrunk.into_iter().next() else {
            return;
        };
        file.id = upload.clone();
        ring.total.store(
            file.bytes().len() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        let progress = launch_upload::Progress::counting(
            std::slice::from_ref(&file),
            ring.sent.clone(),
            stopped,
        );
        let call = launch_upload::asset_call(
            &target.controller,
            &target.workspace,
            &target.subject,
            target.organization.as_deref(),
        );
        // Straight to object storage only, never through the server.
        let direct = |method: &'static str, mut params: Value, timeout: Duration| {
            if method == methods::UPLOAD_CHUNK {
                params["directOnly"] = json!(true);
            }
            call(method, params, timeout)
        };
        let result = {
            let upload = launch_upload::upload_files(
                &direct,
                &executor,
                std::slice::from_ref(&file),
                &progress,
            );
            futures::pin_mut!(upload);
            loop {
                if progress.stopped() {
                    break upload.as_mut().await;
                }
                let paint = executor.timer(launch_upload::PAINT_INTERVAL);
                match futures::future::select(upload.as_mut(), paint).await {
                    futures::future::Either::Left((result, _)) => break result,
                    futures::future::Either::Right(_) => {
                        if this
                            .update(cx, |this, cx| this.paint_upload_rings(cx))
                            .is_err()
                        {
                            progress.stop();
                        }
                    }
                }
            }
        };
        let outcome = match result {
            Ok(()) if !progress.stopped() => progress
                .assets(std::slice::from_ref(&file))
                .pop()
                .ok_or_else(|| "the file wasn't recorded".to_owned()),
            Ok(()) => Err(launch_upload::STOPPED.into()),
            Err(failure) => Err(failure.error),
        };
        *settled.borrow_mut() = Some(outcome.clone());
        if progress.stopped() {
            // Nobody needs it: delete what reached storage.
            if let Err(error) = call(
                zuse_protocol::cloud_assets::DISCARD,
                json!({"uploadId": upload}),
                DISCARD_TIMEOUT,
            )
            .await
            {
                tracing::warn!(%error, "a removed attachment's upload wasn't discarded");
            }
            let _ = sender.send(Err(launch_upload::STOPPED.into()));
            return;
        }
        let _ = sender.send(outcome);
        let _ = this.update(cx, |this, cx| this.paint_upload_rings(cx));
    })
    .detach();
    entry
}

#[cfg(test)]
mod tests;
