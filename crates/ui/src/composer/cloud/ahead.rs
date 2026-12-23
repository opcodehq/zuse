//! A cloud chat's files start uploading the moment they are attached, so a
//! send has only the message left:
//!
//! ```text
//! attach ─▶ shrink ─▶ a copy on this device ─▶ this computer's engine uploads it (OutboxPrepare)
//!            (a ring on the chip meanwhile)
//! Send ─▶ the message names the upload ─▶ the engine waits for it, or uploads the file itself
//! chip removed, another computer, or the composer gone ─▶ the engine is let go of: it stops
//! ```
//!
//! Nothing here is needed for a message to arrive: a file with no upload
//! ahead, or one that failed, is uploaded by the engine when its message is
//! sent. The bytes go from the engine straight to the computer or to object
//! storage, never through the API server.
use super::*;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use zuse_protocol::methods::outbox::{LocalFile, Prepare, Prepared};

/// One attached file's upload.
pub(in crate::composer) struct Ahead {
    /// The account, organization and computer it goes to.
    to: (String, Option<String>, String),
    ring: chip::UploadRing,
    done: Rc<Cell<bool>>,
    /// The file as it is uploaded, once it is written.
    file: Rc<RefCell<Option<LocalFile>>>,
    folder: PathBuf,
    /// Dropping it lets the engine go.
    _upload: Task<()>,
}
impl Drop for Ahead {
    fn drop(&mut self) {
        // The engine has its own copy by now, or nobody wants one.
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Uploads of the files in this composer's drafts, by file id.
#[derive(Default)]
pub(in crate::composer) struct State {
    entries: HashMap<String, Ahead>,
}

fn to(target: &crate::state::CloudTarget) -> (String, Option<String>, String) {
    (
        target.subject.clone(),
        target.organization.clone(),
        target.workspace.clone(),
    )
}

/// `file` as a cloud computer gets it, written to `folder`.
pub(super) fn write_shrunk(
    folder: &std::path::Path,
    index: usize,
    file: StagedAttachment,
) -> std::io::Result<LocalFile> {
    let file = crate::attachments::shrink_for_cloud(vec![file])
        .pop()
        .ok_or_else(|| std::io::Error::other("no file"))?;
    std::fs::create_dir_all(folder)?;
    let name = file.name.replace(['/', '\\'], "_");
    let path = folder.join(format!("{index}-{name}"));
    std::fs::write(&path, file.bytes())?;
    Ok(LocalFile {
        name: file.name.clone(),
        mime_type: match file.image() {
            Some(image) => image.format.mime_type().to_owned(),
            None => "application/octet-stream".to_owned(),
        },
        path: path.to_string_lossy().into_owned(),
        upload_id: None,
    })
}

impl Composer {
    /// Start uploads for the draft's new files and let go of those whose
    /// file left every draft or whose chat moved to another computer. Only a
    /// cloud chat uploads ahead: its computer is known.
    pub(in crate::composer) fn upload_ahead(&mut self, cx: &mut Context<Self>) {
        let target = self.cloud.native.as_ref().map(|task| task.target.clone());
        let goes_to = target.as_ref().map(to);
        let live: HashSet<String> = self
            .drafts
            .all_files()
            .map(|file| file.id.clone())
            .collect();
        self.cloud
            .ahead
            .entries
            .retain(|id, entry| live.contains(id) && Some(&entry.to) == goes_to.as_ref());
        // A queued message being edited keeps its own files.
        let editing_queue = self.drafts.editor_borrowed() || self.queue_edit_saving.is_some();
        if let Some(target) = target
            && !self.cloud.registering
            && !editing_queue
        {
            let fresh: Vec<StagedAttachment> = self
                .staged()
                .iter()
                .filter(|file| {
                    file.missing().is_none() && !self.cloud.ahead.entries.contains_key(&file.id)
                })
                .cloned()
                .collect();
            for file in fresh {
                let id = file.id.clone();
                let entry = start(file, target.clone(), cx);
                self.cloud.ahead.entries.insert(id, entry);
            }
        }
        self.paint_upload_rings(cx);
    }

    /// Hand the editor the rings of the draft's files still uploading.
    fn paint_upload_rings(&mut self, cx: &mut Context<Self>) {
        let rings: HashMap<u32, chip::UploadRing> = self
            .staged()
            .iter()
            .filter_map(|file| {
                let entry = self.cloud.ahead.entries.get(&file.id)?;
                if entry.done.get() {
                    return None;
                }
                Some((file.mention?, entry.ring.clone()))
            })
            .collect();
        self.input
            .update(cx, |input, cx| input.set_upload_rings(rings, cx));
    }

    /// The uploads of `files` going to `target`, for the message that takes
    /// the files: each file's id, and the file as it is uploaded. Keep what
    /// this returns until the engine has the message.
    pub(super) fn take_ahead(
        &mut self,
        target: &crate::state::CloudTarget,
        files: &[StagedAttachment],
    ) -> Vec<(String, LocalFile, Ahead)> {
        let goes_to = to(target);
        let taken = files.iter().filter_map(|file| {
            let entry = self.cloud.ahead.entries.remove(&file.id)?;
            let written = entry.file.borrow().clone();
            (entry.to == goes_to).then_some((file.id.clone(), written?, entry))
        });
        taken.collect()
    }
}

/// Upload `file` for `target`'s computer now, ahead of Send.
fn start(
    file: StagedAttachment,
    target: crate::state::CloudTarget,
    cx: &mut Context<Composer>,
) -> Ahead {
    let upload = uuid::Uuid::new_v4().simple().to_string();
    let folder = std::env::temp_dir()
        .join("zuse-outgoing")
        .join(format!("ahead-{upload}"));
    let ring = chip::UploadRing::default();
    let set = |ring: &chip::UploadRing, sent: u64, total: u64| {
        ring.sent.store(sent, std::sync::atomic::Ordering::Relaxed);
        ring.total
            .store(total, std::sync::atomic::Ordering::Relaxed);
    };
    set(&ring, 0, file.bytes().len() as u64);
    let done = Rc::new(Cell::new(false));
    let slot = Rc::new(RefCell::new(None));
    let task = {
        let (ring, done, slot, folder, to) = (
            ring.clone(),
            done.clone(),
            slot.clone(),
            folder.clone(),
            target.clone(),
        );
        cx.spawn(async move |this, cx| {
            let written = cx
                .background_executor()
                .spawn(async move { write_shrunk(&folder, 0, file) })
                .await;
            let mut local = match written {
                Ok(local) => local,
                Err(error) => {
                    tracing::warn!(%error, "an attached file is uploaded when it is sent");
                    done.set(true);
                    return;
                }
            };
            local.upload_id = Some(upload.clone());
            *slot.borrow_mut() = Some(local.clone());
            let prepare = Prepare {
                conversation: zuse_protocol::methods::outbox::Conversation {
                    account_id: to.subject.clone(),
                    organization_id: to.organization.clone(),
                    workspace_id: to.workspace.clone(),
                    session_id: to.initial_session.clone(),
                },
                upload_id: upload,
                file: local,
            };
            let said = to
                .controller
                .client()
                .subscribe_scoped(zuse_protocol::methods::OUTBOX_PREPARE, json!(prepare))
                .await;
            if let Ok(mut said) = said {
                // Held open after it is done: closing it lets the upload go.
                while let Some(now) = said.recv().await {
                    if let Ok(now) = serde_json::from_value::<Prepared>(now) {
                        set(&ring, now.sent, now.total);
                        done.set(now.done);
                    }
                    if this
                        .update(cx, |this, cx| this.paint_upload_rings(cx))
                        .is_err()
                    {
                        return;
                    }
                }
            }
            done.set(true);
            let _ = this.update(cx, |this, cx| this.paint_upload_rings(cx));
        })
    };
    Ahead {
        to: to(&target),
        ring,
        done,
        file: slot,
        folder,
        _upload: task,
    }
}
