//! What a send decides before any transport runs: whether the message may
//! go at all (and if not, the one reason shown and where it shows), and
//! whether it starts a turn, steers the running one or waits in the queue.
//! The local engine, a cloud chat and a cloud launch then deliver it their
//! own way. A send that fails after the draft was taken returns it through
//! [`Composer::return_draft`], which decides where its text goes.

use gpui::{App, Context, SharedString};

use super::Composer;
use super::cloud::AttachmentLimit;
use super::draft_store::{self, DraftTake};
use crate::localization::message as tr;
use zuse_i18n::messages as msg;

/// How a message goes out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SendKind {
    /// The agent is idle: the message starts the next turn.
    Run,
    /// Into the running turn, without interrupting it.
    Steer,
    /// Behind the running turn.
    Queue,
}

/// Where the message goes, with what that target knows about itself.
#[derive(Clone, Debug)]
pub(crate) enum Target {
    /// A chat run by an engine; `new` for the new-chat canvas.
    Engine {
        new: bool,
        archived: bool,
        /// The chat's saved access choices haven't been confirmed.
        access_unconfirmed: bool,
        /// The host reads file, command and skill references.
        references: bool,
        connected: bool,
        /// The chat was unarchived here and its computer is still at it.
        restoring: bool,
        /// The engine and host queue messages, and queue them with files.
        queues: bool,
        queues_files: bool,
        /// A cloud computer runs it, so its server says what a message
        /// that cannot join the turn does.
        cloud: bool,
    },
    /// A cloud chat.
    CloudChat {
        /// The files one message may carry.
        limit: AttachmentLimit,
        /// The server saves the chosen agent with a queued message.
        queue_keeps_choice: bool,
    },
    /// The first message of a new cloud chat.
    CloudLaunch { limit: AttachmentLimit },
}

/// The message being sent.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Outgoing<'a> {
    pub text: &'a str,
    /// The agent runs or waits on the user.
    pub busy: bool,
    /// The gesture asked to steer into the running turn.
    pub steer: bool,
    pub files: usize,
    /// The files' bytes together.
    pub file_bytes: usize,
    pub captures: usize,
}

/// Why a send didn't go. The draft stays where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Archived,
    /// The chat was handed off and continues elsewhere (the placeholder
    /// saying where).
    MovedAway(SharedString),
    AccessUnconfirmed,
    ReferencesNeedUpdate,
    EngineOffline,
    /// A cloud computer that can't take the message now: why it refused
    /// this window, when it did.
    CloudComputerAway(Option<String>),
    /// The chat is still being restored from the archive; the message waits.
    Restoring,
    QueueNeedsUpdate,
    /// Captures can't go to a cloud chat, started or not.
    CaptureToCloud,
    /// More files than one cloud message carries, with that limit.
    TooManyCloudFiles(usize),
    /// Files too large together for one cloud message.
    CloudFilesTooLarge,
    /// This file is larger than a cloud chat takes.
    CloudFileTooLarge(String),
    /// A pasted key can't be stored for the agent; the sentence says why.
    PastedKey(String),
    /// An attached file is gone; the sentence says which and why.
    FileMissing(String),
    CloudQueueDropsChoice,
    CloudChoiceLoading,
    CloudChoiceIncomplete,
    NoAgents,
    LocalAgentUnverified,
    LaunchStarting,
    LaunchInOtherProject,
    /// Cloud models aren't ready; the picker's notice when it has one.
    CloudModelsUnavailable(Option<String>),
    CloudModelMissing,
    SignedOut,
    AccountChanged,
    AgentOrModelMissing,
    PlanUnavailable,
    ConnectionMissing,
    /// The cloud destination can't take the launch, for the stated reason.
    LaunchBlocked(String),
}

const PRESERVED: &str = "Your draft is preserved.";

/// `text` ending as a sentence does.
fn sentence(text: &str) -> String {
    let text = text.trim();
    if text.ends_with(['.', '!', '?']) {
        text.to_owned()
    } else {
        format!("{text}.")
    }
}

/// The engine-offline notice; the tray shows it as its own state.
pub(crate) const ENGINE_OFFLINE: &str = "Engine not connected";

impl Refusal {
    pub(crate) fn reason(&self, cx: &App) -> SharedString {
        let text = match self {
            Self::Archived => "Unarchive this thread before sending another message.".into(),
            Self::MovedAway(moved) => moved.to_string(),
            Self::AccessUnconfirmed => "This chat’s saved choices are still being read from its computer. Try again in a moment.".into(),
            Self::ReferencesNeedUpdate => format!("Update the selected device’s Zuse to send file, command, or skill references. {PRESERVED}"),
            Self::EngineOffline => ENGINE_OFFLINE.into(),
            Self::CloudComputerAway(Some(why)) => format!("{} {PRESERVED}", sentence(why)),
            Self::CloudComputerAway(None) => format!("This computer is starting. Send again once it is up. {PRESERVED}"),
            Self::Restoring => super::tray::RESTORING_NOTE.into(),
            Self::QueueNeedsUpdate => format!("Update the chat's engine to queue messages during a response. {PRESERVED}"),
            Self::CaptureToCloud => format!("Attach the capture as a file for this cloud conversation. {PRESERVED}"),
            Self::TooManyCloudFiles(limit) => format!(
                "{} {PRESERVED}",
                zuse_protocol::cloud_assets::too_many_message(*limit)
            ),
            Self::CloudFilesTooLarge => {
                format!("{} {PRESERVED}", zuse_protocol::cloud_assets::TOO_LARGE_MESSAGE)
            }
            Self::CloudFileTooLarge(name) => format!("{name} is too large. Cloud chats take files up to 20 MB. {PRESERVED}"),
            Self::PastedKey(why) => format!("{why} {PRESERVED}"),
            Self::FileMissing(why) => format!("{why} Remove it or attach it again. {PRESERVED}"),
            Self::CloudQueueDropsChoice => format!("This server cannot save the selected agent with queued messages yet. {PRESERVED} Wait for this turn to finish, then Send."),
            Self::CloudChoiceLoading => format!("This task's saved agent settings are not available yet. {PRESERVED}"),
            Self::CloudChoiceIncomplete => format!("Choose an available agent and model for this task. {PRESERVED}"),
            Self::NoAgents => "No coding agent is available. Install or enable one in Settings → This computer → Local agents.".into(),
            Self::LocalAgentUnverified => format!("Local agents could not be confirmed. Open the model picker to refresh them. {PRESERVED}"),
            Self::LaunchStarting => format!("This tab is still starting a cloud thread. Check or retry that request before sending another. {PRESERVED}"),
            Self::LaunchInOtherProject => format!("A previous cloud request belongs to another project. Check that computer or retry from its original project before starting different work. {PRESERVED}"),
            Self::CloudModelsUnavailable(Some(notice)) => notice.clone(),
            Self::CloudModelsUnavailable(None) => format!("Cloud models are still loading for this repository. Try again in a moment. {PRESERVED}"),
            Self::CloudModelMissing => format!("Choose an available Cloud model before starting. {PRESERVED}"),
            Self::SignedOut => format!("Sign in to your Zuse account to start a cloud thread. {PRESERVED}"),
            Self::AccountChanged => "The account or organization changed. Select the cloud destination again.".into(),
            Self::AgentOrModelMissing => format!("Choose a coding agent and model before starting. {PRESERVED}"),
            Self::PlanUnavailable => return tr(cx, msg::native::composer_cloud_plan_unavailable).into(),
            Self::ConnectionMissing => format!("This agent needs one usable connection. Check its connection in Settings → This computer → Local agents. {PRESERVED}"),
            Self::LaunchBlocked(reason) => format!("Draft saved · not queued. {reason}"),
        };
        text.into()
    }

    /// Shown on every chat rather than only the draft it refused.
    fn everywhere(&self) -> bool {
        matches!(self, Self::EngineOffline)
    }
}

impl SendKind {
    /// A plain send while the agent is busy asks to join its turn; the queue
    /// gesture waits behind it. `files_wait`: on this computer's engine a
    /// message with files cannot join a turn, so it waits too. Nothing sent
    /// stops the turn.
    fn of(busy: bool, steer: bool, files_wait: bool) -> Self {
        if !busy {
            Self::Run
        } else if steer && !files_wait {
            Self::Steer
        } else {
            Self::Queue
        }
    }
}

/// Decide how `message` goes to `target`, or why it can't.
pub(crate) fn plan(target: &Target, message: &Outgoing) -> Result<SendKind, Refusal> {
    let has_files = message.files + message.captures > 0;
    match *target {
        Target::Engine {
            new,
            archived,
            access_unconfirmed,
            references,
            connected,
            restoring,
            queues,
            queues_files,
            cloud,
        } => {
            if archived {
                return Err(Refusal::Archived);
            }
            if access_unconfirmed {
                return Err(Refusal::AccessUnconfirmed);
            }
            if super::references_require_update(message.text, references) {
                return Err(Refusal::ReferencesNeedUpdate);
            }
            if !connected {
                return Err(Refusal::EngineOffline);
            }
            if restoring {
                return Err(Refusal::Restoring);
            }
            // A new chat has no turn to queue behind.
            let kind = SendKind::of(message.busy && !new, message.steer, has_files && !cloud);
            // A steer joins the turn: only a queued message needs the queue.
            let queue_ok = if has_files { queues_files } else { queues };
            if kind == SendKind::Queue && !queue_ok {
                return Err(Refusal::QueueNeedsUpdate);
            }
            Ok(kind)
        }
        Target::CloudChat {
            limit,
            queue_keeps_choice,
        } => {
            cloud_files(limit, message)?;
            let kind = SendKind::of(message.busy, message.steer, false);
            if kind == SendKind::Queue && !queue_keeps_choice {
                return Err(Refusal::CloudQueueDropsChoice);
            }
            Ok(kind)
        }
        Target::CloudLaunch { limit } => {
            cloud_files(limit, message)?;
            Ok(SendKind::Run)
        }
    }
}

/// What a cloud message may carry. Adding files already stops at the limit;
/// a draft written before its chat's limit was known can still hold more.
fn cloud_files(limit: AttachmentLimit, message: &Outgoing) -> Result<(), Refusal> {
    if message.captures > 0 {
        Err(Refusal::CaptureToCloud)
    } else if message.files > limit.files {
        Err(Refusal::TooManyCloudFiles(limit.files))
    } else if message.file_bytes > limit.bytes {
        Err(Refusal::CloudFilesTooLarge)
    } else {
        Ok(())
    }
}

impl Composer {
    /// Show (and log) why a send didn't go, under the draft it refused.
    pub(crate) fn refuse(&mut self, refusal: Refusal, cx: &mut Context<Self>) {
        // The computer is still restoring this thread and refuses messages
        // until it is done: hold this one until then.
        if refusal == Refusal::Restoring {
            self.held_send = Some(super::HeldSend {
                key: self.current_key.clone(),
                text: self.input.read(cx).text().to_owned(),
            });
            cx.notify();
            return;
        }
        let state = self.state.read(cx);
        // A cloud computer never holds a message as a draft. Asleep or
        // coming up it takes it like any message ([`Self::send_while_away`],
        // before this); here it is one that refused this window, or one with
        // no chat to send to yet: Send says why and the draft stays.
        let refusal = match refusal {
            Refusal::EngineOffline if state.cloud_target(cx).is_some() => {
                let why = state.computer_refusal().map(str::to_owned);
                if why.is_none() {
                    crate::state::AppState::wake_computer(self.state.clone(), cx);
                }
                Refusal::CloudComputerAway(why)
            }
            refusal => refusal,
        };
        // A person's own computer that is offline: its tray row already says
        // so, and the draft stays put without a second notice, held to send
        // once the computer is back.
        if refusal == Refusal::EngineOffline && self.state.read(cx).computer_offline() {
            if self.hold_in_source(cx) {
                cx.notify();
                return;
            }
            self.held_send = Some(super::HeldSend {
                key: self.current_key.clone(),
                text: self.input.read(cx).text().to_owned(),
            });
            cx.notify();
            return;
        }
        let reason = refusal.reason(cx);
        tracing::warn!(refusal = ?refusal, %reason, "composer send refused");
        self.failure = Some(reason);
        self.failure_key = (!refusal.everywhere()).then(|| self.current_key.clone());
        cx.notify();
    }

    /// Return a failed send's draft to `to` (files staged on `drain` since
    /// join it), ahead of what was written there meanwhile. `reason` is the
    /// failure shown under `to`.
    pub(crate) fn return_draft(
        &mut self,
        take: DraftTake,
        to: &str,
        drain: &[&str],
        reason: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let text = self.hand_back_draft(take, to, drain, cx);
        // Only the draft's own text is in the editor: a question or a queued
        // message's edit gives it back when it is done.
        if to == self.current_key && self.wizard.is_none() && !self.drafts.editor_borrowed() {
            let input = self.input.clone();
            if let Some(joined) = draft_store::joined(&text, input.read(cx).text()) {
                input.update(cx, |input, cx| input.set_text(joined, cx));
            }
        } else {
            self.drafts.join_text(to, &text);
        }
        if let Some(reason) = reason {
            self.failure = Some(reason);
            self.failure_key = Some(to.to_owned());
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    fn engine() -> Target {
        Target::Engine {
            new: false,
            archived: false,
            access_unconfirmed: false,
            references: true,
            connected: true,
            restoring: false,
            queues: true,
            queues_files: true,
            cloud: false,
        }
    }

    fn cloud_chat() -> Target {
        Target::CloudChat {
            limit: AttachmentLimit::new(20),
            queue_keeps_choice: true,
        }
    }

    fn cloud_launch() -> Target {
        Target::CloudLaunch {
            limit: AttachmentLimit::new(8),
        }
    }

    fn message(text: &str) -> Outgoing<'_> {
        Outgoing {
            text,
            busy: false,
            steer: false,
            files: 0,
            file_bytes: 0,
            captures: 0,
        }
    }

    fn with(target: Target, change: impl FnOnce(&mut Target)) -> Target {
        let mut target = target;
        change(&mut target);
        target
    }

    #[test]
    fn each_target_refuses_what_it_cannot_deliver() {
        let reference = zuse_protocol::invocation::Invocation::Command {
            name: "compact".into(),
        }
        .link();
        let busy = Outgoing {
            busy: true,
            ..message("next")
        };
        let busy_file = Outgoing { files: 1, ..busy };
        let capture = Outgoing {
            captures: 1,
            ..message("look")
        };
        let cases: Vec<(&str, Target, Outgoing, Refusal)> = vec![
            (
                "archived chat",
                with(engine(), |t| {
                    if let Target::Engine { archived, .. } = t {
                        *archived = true
                    }
                }),
                message("hi"),
                Refusal::Archived,
            ),
            (
                "unconfirmed access",
                with(engine(), |t| {
                    if let Target::Engine {
                        access_unconfirmed, ..
                    } = t
                    {
                        *access_unconfirmed = true
                    }
                }),
                message("hi"),
                Refusal::AccessUnconfirmed,
            ),
            (
                "references to an old host",
                with(engine(), |t| {
                    if let Target::Engine { references, .. } = t {
                        *references = false
                    }
                }),
                message(&reference),
                Refusal::ReferencesNeedUpdate,
            ),
            (
                "no engine",
                with(engine(), |t| {
                    if let Target::Engine { connected, .. } = t {
                        *connected = false
                    }
                }),
                message("hi"),
                Refusal::EngineOffline,
            ),
            (
                "busy chat on an engine that can't queue",
                with(engine(), |t| {
                    if let Target::Engine { queues, .. } = t {
                        *queues = false
                    }
                }),
                busy,
                Refusal::QueueNeedsUpdate,
            ),
            (
                "files queued on an engine that queues only text",
                with(engine(), |t| {
                    if let Target::Engine { queues_files, .. } = t {
                        *queues_files = false
                    }
                }),
                busy_file,
                Refusal::QueueNeedsUpdate,
            ),
            (
                "capture to a cloud chat",
                cloud_chat(),
                capture,
                Refusal::CaptureToCloud,
            ),
            (
                "capture to a cloud launch",
                cloud_launch(),
                capture,
                Refusal::CaptureToCloud,
            ),
            (
                "twenty-one files to a chat that takes twenty",
                cloud_chat(),
                Outgoing {
                    files: 21,
                    ..message("files")
                },
                Refusal::TooManyCloudFiles(20),
            ),
            (
                "nine files to a new computer that takes eight",
                cloud_launch(),
                Outgoing {
                    files: 9,
                    ..message("files")
                },
                Refusal::TooManyCloudFiles(8),
            ),
            (
                "files past 200 MB together",
                cloud_chat(),
                Outgoing {
                    files: 2,
                    file_bytes: zuse_protocol::cloud_assets::MAX_MESSAGE_BYTES + 1,
                    ..message("files")
                },
                Refusal::CloudFilesTooLarge,
            ),
            (
                "queued on a server that drops the agent choice",
                with(cloud_chat(), |t| {
                    if let Target::CloudChat {
                        queue_keeps_choice, ..
                    } = t
                    {
                        *queue_keeps_choice = false
                    }
                }),
                busy,
                Refusal::CloudQueueDropsChoice,
            ),
        ];
        for (case, target, outgoing, refusal) in cases {
            assert_eq!(plan(&target, &outgoing), Err(refusal), "{case}");
        }
    }

    #[test]
    fn a_message_runs_steers_or_queues_the_same_way_on_every_target() {
        let idle = message("go");
        let busy = Outgoing { busy: true, ..idle };
        let steer = Outgoing {
            steer: true,
            ..busy
        };
        let steer_file = Outgoing { files: 1, ..steer };
        let steer_capture = Outgoing {
            captures: 1,
            ..steer
        };
        let new_chat = with(engine(), |t| {
            if let Target::Engine { new, .. } = t {
                *new = true
            }
        });
        let no_queue = with(engine(), |t| {
            if let Target::Engine { queues, .. } = t {
                *queues = false
            }
        });
        let cloud_computer = with(engine(), |t| {
            if let Target::Engine { cloud, .. } = t {
                *cloud = true
            }
        });
        let old_server = with(cloud_chat(), |t| {
            if let Target::CloudChat {
                queue_keeps_choice, ..
            } = t
            {
                *queue_keeps_choice = false
            }
        });
        let cases: Vec<(&str, Target, Outgoing, SendKind)> = vec![
            ("idle engine chat", engine(), idle, SendKind::Run),
            (
                "idle steer just sends",
                engine(),
                Outgoing {
                    steer: true,
                    ..idle
                },
                SendKind::Run,
            ),
            ("busy engine chat", engine(), busy, SendKind::Queue),
            (
                "steer into an engine chat",
                engine(),
                steer,
                SendKind::Steer,
            ),
            (
                "files wait in the queue",
                engine(),
                steer_file,
                SendKind::Queue,
            ),
            (
                "a capture is a file",
                engine(),
                steer_capture,
                SendKind::Queue,
            ),
            (
                "the server decides what a cloud computer's files do",
                cloud_computer,
                steer_file,
                SendKind::Steer,
            ),
            ("a new chat never queues", new_chat, steer, SendKind::Run),
            ("idle cloud chat", cloud_chat(), idle, SendKind::Run),
            ("busy cloud chat", cloud_chat(), busy, SendKind::Queue),
            (
                "steer into a cloud chat",
                cloud_chat(),
                steer,
                SendKind::Steer,
            ),
            (
                "the server decides what cloud files do",
                cloud_chat(),
                steer_file,
                SendKind::Steer,
            ),
            (
                "a steer joins the turn, so it needs no queue",
                no_queue,
                steer,
                SendKind::Steer,
            ),
            (
                "a steer needs no queued choice",
                old_server,
                steer,
                SendKind::Steer,
            ),
            (
                "a launch starts the chat",
                cloud_launch(),
                busy,
                SendKind::Run,
            ),
        ];
        for (case, target, outgoing, kind) in cases {
            assert_eq!(plan(&target, &outgoing), Ok(kind), "{case}");
        }
    }

    #[gpui::test]
    fn a_refusal_shows_under_the_draft_it_refused(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| crate::state::AppState::new());
        let composer = cx.new(|cx| Composer::new(state, cx));
        composer.update(cx, |c, cx| {
            // An earlier failure belongs to another chat.
            c.current_key = "chat-a".into();
            c.show_error("Couldn't upload", cx);
            c.current_key = "chat-b".into();
            c.refuse(Refusal::QueueNeedsUpdate, cx);
            assert!(
                c.visible_failure()
                    .is_some_and(|failure| failure.contains("queue messages")),
                "the refusal is not hidden under the earlier chat's key"
            );
            c.refuse(Refusal::EngineOffline, cx);
            c.current_key = "chat-c".into();
            assert_eq!(c.visible_failure().as_deref(), Some(ENGINE_OFFLINE));
        });
    }

    /// An offline computer's chat keeps what was written and sends nothing,
    /// even while its engine is still attached and reconnecting; the tray
    /// says the computer is offline instead of a failure notice.
    #[gpui::test]
    fn an_offline_computer_keeps_the_draft_and_does_not_send(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (send, mut requests) = tokio::sync::mpsc::channel(4);
        let (_reply, receive) = tokio::sync::mpsc::channel(1);
        let engine =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, receive));
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.set_test_engine(engine);
            state.remote_reconnecting = true;
            state.local_device_id = Some("desk".into());
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        composer.update(cx, |c, cx| {
            // A new chat on the offline computer.
            c.input.update(cx, |input, cx| {
                input.set_text("finish the release notes", cx)
            });
            assert!(!c.send("finish the release notes".into(), false, false, false, cx));
            assert_eq!(c.input.read(cx).text(), "finish the release notes");
            assert_eq!(c.visible_failure(), None, "the tray already says why");
        });
        assert!(requests.try_recv().is_err(), "nothing reached the engine");
        let name = state.read_with(cx, |state, _| {
            super::super::tray::offline_computer_name(state)
        });
        assert_eq!(
            crate::computers::run_on::offline_note(&name),
            "This computer is offline"
        );
        assert_eq!(
            super::super::tray::held_send_note(&name),
            "Sends when this computer is back"
        );

        // Send was pressed: the message waits for the computer.
        composer.read_with(cx, |c, cx| {
            assert_eq!(
                c.pending_held_send(cx)
                    .as_ref()
                    .map(|held| held.text.as_str()),
                Some("finish the release notes")
            );
        });
        // An edit lets it go back to a plain draft.
        composer.update(cx, |c, cx| {
            c.input
                .update(cx, |input, cx| input.set_text("finish the notes", cx));
            assert!(c.pending_held_send(cx).is_none());
            c.input.update(cx, |input, cx| {
                input.set_text("finish the release notes", cx)
            });
            assert!(c.pending_held_send(cx).is_some());
            // Cancel keeps the draft and sends nothing when it is back.
            c.cancel_held_send(cx);
            assert!(c.pending_held_send(cx).is_none());
        });
        let back = |cx: &mut gpui::TestAppContext| {
            state.update(cx, |state, cx| {
                state.remote_reconnecting = false;
                cx.notify();
            });
            cx.run_until_parked();
        };
        back(cx);
        composer.read_with(cx, |c, cx| {
            assert_eq!(c.input.read(cx).text(), "finish the release notes");
        });

        // Held again, the computer comes back and it sends.
        state.update(cx, |state, cx| {
            state.remote_reconnecting = true;
            cx.notify();
        });
        composer.update(cx, |c, cx| {
            assert!(!c.send("finish the release notes".into(), false, false, false, cx));
            assert!(c.pending_held_send(cx).is_some());
        });
        back(cx);
        composer.read_with(cx, |c, cx| {
            assert!(c.held_send.is_none());
            assert_eq!(c.input.read(cx).text(), "", "it was sent");
        });
    }

    /// The main case: a message to an existing chat on an offline computer
    /// is held, and sent once the computer is back and the chat's
    /// configuration (dropped with the connection) is confirmed again.
    #[gpui::test]
    fn a_held_message_to_an_existing_chat_sends_when_its_computer_is_back(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (send, mut requests) = tokio::sync::mpsc::channel(64);
        let (_reply, receive) = tokio::sync::mpsc::channel(1);
        let engine =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, receive));
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.set_test_engine(engine);
            state.local_device_id = Some("studio".into());
            state.computer_label = Some("Studio".into());
            state.chats = vec![
                serde_json::from_value(serde_json::json!({
                    "id": "chat-1", "title": "Release", "deviceId": "studio",
                    "archived": false, "createdAt": chrono::Utc::now(),
                    "config": {"harness": "claude-code", "model": "claude-haiku-4-5",
                        "reasoning": null, "modelOptions": {}, "sandbox": "read-only"}
                }))
                .unwrap(),
            ];
            state.selected_chat = Some("chat-1".into());
            // The connection dropped, and with it the confirmed configuration.
            state.reset_configuration_transport();
            state.remote_reconnecting = true;
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        cx.run_until_parked();
        let sent = |requests: &mut tokio::sync::mpsc::Receiver<String>| {
            std::iter::from_fn(|| requests.try_recv().ok())
                .any(|request| request.contains("finish the release notes"))
        };
        composer.update(cx, |c, cx| {
            c.input.update(cx, |input, cx| {
                input.set_text("finish the release notes", cx)
            });
            c.submit_with(super::super::SubmitIntent::Enter, cx);
            assert_eq!(c.input.read(cx).text(), "finish the release notes");
            assert_eq!(c.visible_failure(), None, "the tray already says why");
            assert_eq!(
                c.pending_held_send(cx)
                    .as_ref()
                    .map(|held| held.text.as_str()),
                Some("finish the release notes"),
                "Send on an existing chat holds the message"
            );
        });
        assert!(!sent(&mut requests), "nothing reached the engine");

        // Back, but the chat's configuration is not read again yet: it waits.
        state.update(cx, |state, cx| {
            state.remote_reconnecting = false;
            cx.notify();
        });
        cx.run_until_parked();
        composer.read_with(cx, |c, cx| {
            assert!(c.pending_held_send(cx).is_some(), "still held");
        });
        assert!(!sent(&mut requests));

        // Confirmed again: the held message goes as written.
        state.update(cx, |state, cx| {
            state.confirm_configuration_for_test();
            cx.notify();
        });
        cx.run_until_parked();
        composer.read_with(cx, |c, cx| {
            assert!(c.held_send.is_none());
            assert_eq!(c.input.read(cx).text(), "", "it was sent");
        });
        assert!(sent(&mut requests), "the message reached the engine");
    }

    /// Undo on an archive shows the thread at once, while its computer is
    /// still recreating the worktree and refuses messages. One sent then
    /// waits for the restore, and stays a draft if the restore fails.
    #[gpui::test]
    fn a_message_sent_while_its_thread_is_restored_waits_for_it(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        for restored in [true, false] {
            let (send, mut requests) = tokio::sync::mpsc::channel(64);
            let (_reply, receive) = tokio::sync::mpsc::channel(1);
            let engine = crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(
                send, receive,
            ));
            let (state, write) = {
                let mut state = crate::state::AppState::new();
                state.set_test_engine(engine);
                state.local_device_id = Some("studio".into());
                state.chats = vec![
                    serde_json::from_value(serde_json::json!({
                        "id": "chat-1", "title": "Release", "deviceId": "studio",
                        "archived": true, "createdAt": chrono::Utc::now(),
                        "config": {"harness": "claude-code", "model": "claude-haiku-4-5",
                            "reasoning": null, "modelOptions": {}, "sandbox": "read-only"}
                    }))
                    .unwrap(),
                ];
                state.selected_chat = Some("chat-1".into());
                state.confirm_configuration_for_test();
                let write = state.begin_chat_archive("chat-1", false).unwrap();
                (cx.new(|_| state), write)
            };
            let composer = cx.new(|cx| Composer::new(state.clone(), cx));
            cx.run_until_parked();
            let mut sent = || {
                std::iter::from_fn(|| requests.try_recv().ok())
                    .any(|request| request.contains("is there a pr"))
            };
            composer.update(cx, |c, cx| {
                c.input
                    .update(cx, |input, cx| input.set_text("is there a pr", cx));
                c.submit_with(super::super::SubmitIntent::Enter, cx);
                assert_eq!(c.visible_failure(), None);
                assert!(c.pending_held_send(cx).is_some());
            });
            state.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
            assert!(!sent(), "nothing goes before the thread is back");
            state.update(cx, |state, cx| {
                state.finish_chat_archive("chat-1", write, restored);
                cx.notify();
            });
            cx.run_until_parked();
            assert_eq!(sent(), restored);
            composer.read_with(cx, |c, cx| {
                assert!(c.held_send.is_none());
                let draft = if restored { "" } else { "is there a pr" };
                assert_eq!(c.input.read(cx).text(), draft);
            });
        }
    }

    /// A model picked while the chat's computer is away is never refused.
    /// The message sent meanwhile waits for the computer, and when it is back
    /// the pick is saved and the message runs on the picked model.
    #[gpui::test]
    fn a_model_picked_while_the_computer_is_away_runs_the_next_message(
        cx: &mut gpui::TestAppContext,
    ) {
        use futures::StreamExt as _;
        use std::sync::{Arc, Mutex};
        use zuse_protocol::{ChatConfig, ChatConfigPatch, HarnessId, SandboxLevel};
        use zuse_rpc::{RpcError, RpcReply, RpcService, methods};

        struct Computer {
            config: Mutex<ChatConfig>,
            snapshots: tokio::sync::watch::Sender<serde_json::Value>,
            commands: Mutex<Vec<serde_json::Value>>,
        }
        fn snapshot(config: &ChatConfig) -> serde_json::Value {
            serde_json::json!({"chatId": "chat-1", "deviceId": "studio", "config": config})
        }
        #[async_trait::async_trait]
        impl RpcService for Computer {
            async fn handle(
                &self,
                method: &str,
                params: serde_json::Value,
            ) -> Result<RpcReply, RpcError> {
                match method {
                    methods::WATCH_CHAT_CONFIG => {
                        let rx = self.snapshots.subscribe();
                        Ok(RpcReply::Stream(
                            futures::stream::unfold((rx, false), |(mut rx, emitted)| async move {
                                if emitted {
                                    rx.changed().await.ok()?;
                                }
                                let value = rx.borrow_and_update().clone();
                                Some((value, (rx, true)))
                            })
                            .boxed(),
                        ))
                    }
                    methods::MUTATE if params["op"] == "setChatConfig" => {
                        let mut config = self.config.lock().unwrap();
                        *config = serde_json::from_value(params["config"].clone()).unwrap();
                        self.snapshots.send_replace(snapshot(&config));
                        Ok(RpcReply::Value(serde_json::json!({"ok": true})))
                    }
                    methods::QUEUE_COMMAND => {
                        self.commands.lock().unwrap().push(params);
                        Ok(RpcReply::Value(serde_json::json!({"commandId": "run-1"})))
                    }
                    _ => Err(RpcError::UnknownMethod(method.into())),
                }
            }
        }

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let saved = ChatConfig {
            plan: false,
            harness: HarnessId::ClaudeCode,
            model: Some("claude-haiku-4-5".into()),
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
        };
        let computer = Arc::new(Computer {
            config: Mutex::new(saved.clone()),
            snapshots: tokio::sync::watch::channel(snapshot(&saved)).0,
            commands: Mutex::new(Vec::new()),
        });
        let state = cx.new(|_| {
            let mut state = crate::state::AppState::new();
            state.set_test_engine(crate::state::EngineHandle::from_test_client(
                zuse_rpc::memory_client(computer.clone()),
            ));
            state.local_device_id = Some("studio".into());
            state.computer_label = Some("Studio".into());
            state.chats = vec![
                serde_json::from_value(serde_json::json!({
                    "id": "chat-1", "title": "Release", "deviceId": "studio",
                    "archived": false, "createdAt": chrono::Utc::now(), "config": saved
                }))
                .unwrap(),
            ];
            state.selected_chat = Some("chat-1".into());
            // Away: the chat's saved choices are not confirmed.
            state.reset_configuration_transport();
            state.remote_reconnecting = true;
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        cx.run_until_parked();

        let mut picked = saved.clone();
        picked.model = Some("claude-sonnet-5".into());
        state.update(cx, |state, cx| {
            assert!(state.stage_chat_configuration(
                ChatConfigPatch::model(picked.clone()),
                picked.clone(),
                cx
            ));
            assert_eq!(state.configuration_notice(), None);
        });
        composer.update(cx, |c, cx| {
            assert_eq!(
                c.pickers.read(cx).resolved(cx).model.as_deref(),
                Some("claude-sonnet-5"),
                "the picker shows the pick at once"
            );
            c.input
                .update(cx, |input, cx| input.set_text("ship it", cx));
            c.submit_with(super::super::SubmitIntent::Enter, cx);
            assert_eq!(c.visible_failure(), None);
            assert!(c.pending_held_send(cx).is_some(), "held for the computer");
        });

        // Back: the pick is saved, then the held message runs on it.
        state.update(cx, |state, cx| {
            state.remote_reconnecting = false;
            state.reconcile_configuration_watch(cx);
            cx.notify();
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while computer.commands.lock().unwrap().is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "the held message never ran"
            );
            cx.run_until_parked();
            runtime.block_on(tokio::task::yield_now());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            *computer.config.lock().unwrap(),
            picked,
            "the pick was saved"
        );
        let run = serde_json::to_string(&computer.commands.lock().unwrap()[0]).unwrap();
        assert!(run.contains("ship it"));
        assert!(
            run.contains("\"claude-sonnet-5\""),
            "it runs on the picked model: {run}"
        );
        assert!(!run.contains("claude-haiku-4-5"));
    }

    #[gpui::test]
    fn a_returned_draft_never_overwrites_a_newer_one(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| crate::state::AppState::new());
        let composer = cx.new(|cx| Composer::new(state, cx));
        composer.update(cx, |c, cx| {
            c.current_key = "chat-a".into();
            let take = c.take_draft("first".into(), false, cx);
            c.input.update(cx, |input, cx| input.set_text("newer", cx));
            c.return_draft(take, "chat-a", &[], Some("Send failed.".into()), cx);
            assert_eq!(c.input.read(cx).text(), "first\n\nnewer");
            assert_eq!(c.visible_failure().as_deref(), Some("Send failed."));

            // The user moved on: the text waits in its own chat's draft,
            // never in the chat in front.
            let take = c.take_draft("second".into(), false, cx);
            c.current_key = "chat-b".into();
            c.input.update(cx, |input, cx| input.set_text("", cx));
            c.return_draft(take, "chat-a", &[], None, cx);
            assert_eq!(c.input.read(cx).text(), "");
            assert_eq!(c.drafts.text("chat-a"), "second");

            // In front with an empty editor: back in the editor.
            c.current_key = "chat-a".into();
            let take = c.take_draft("third".into(), false, cx);
            c.return_draft(take, "chat-a", &[], None, cx);
            assert_eq!(c.input.read(cx).text(), "third");
        });
    }
}
