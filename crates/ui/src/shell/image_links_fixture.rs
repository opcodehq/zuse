//! Screenshot fixture for image links in a cloud chat: the real shell opens
//! a scripted cloud chat whose computer is asleep, a reply links an image,
//! and the fixture clicks it, fails the wake, and finally wakes the computer
//! with the image. The reply also shows a visual, which waits for the
//! computer and renders once it wakes. No live provider is involved.
use super::*;
use crate::state::CloudTarget;
use serde_json::{Value, json};
use std::sync::Arc;
use zuse_protocol::methods;
use zuse_rpc::{RpcError, RpcReply, RpcService};

const IMAGE: &str = "/home/zuse/workspace/artifacts/reasoning-slider.png";
const VISUAL: &str = "/home/zuse/.zuse/uploads/v_fixture-visual.luau";
const VISUAL_SCRIPT: &str = r#"local s = ui.state { metric = "p95" }
local data = {
  { level = "Low", p95 = 0.8, p99 = 1.1 },
  { level = "Medium", p95 = 1.6, p99 = 2.3 },
  { level = "High", p95 = 3.4, p99 = 4.6 },
  { level = "Max", p95 = 6.2, p99 = 8.9 },
}
return function()
  return ui.column { gap = 16,
    ui.text { "Time to first token by reasoning level", size = "lg", weight = 600 },
    ui.tabs { options = { "p95", "p99" }, value = s.metric, on_change = function(v) s.metric = v end },
    ui.chart { type = "bar", height = 220, unit = "s",
      x = ui.map(data, function(d) return d.level end),
      series = { { name = s.metric, values = ui.map(data, function(d) return d[s.metric] end) } } },
  }
end
"#;

fn chat() -> Value {
    json!({"id":"session","deviceId":"cloud:task","archived":false,"createdAt":"2026-11-23T11:00:00Z",
        "title":"Reasoning slider","cwd":"/home/zuse/workspace","spaceId":"space","checkoutId":"checkout"})
}

fn history() -> Value {
    let reply = format!(
        "The reasoning slider now snaps to each level and shows its name while you drag.\n\n![Updated reasoning slider]({IMAGE})"
    );
    json!({"accountId":"owner","organizationId":null,
        "workspace":{"workspaceId":"task","providerId":"boxd","state":"paused","desiredState":"paused"},
        "head":{"schemaVersion":1,"payloadFormat":"fixture","workspaceId":"task","sessionId":"session",
            "runtimeGeneration":1,"cursor":{"epoch":"fixture","version":1},"chat":chat(),"conversations":[chat()],
            "transcript":{"reset":[
                {"id":"user","role":"user","parts":[{"id":"user-text","kind":"text","text":"Make the reasoning slider snap to each level, then show me."}],"createdAt":1,"deviceId":"cloud:task"},
                {"id":"reply","role":"assistant","status":"complete","parts":[{"id":"reply-text","kind":"text","text":reply},{"id":"v:fixture","kind":"visual","path":VISUAL,"title":"Time to first token"}],"createdAt":2,"deviceId":"cloud:task"}
            ]},
            "queue":[],"queuePaused":false,"olderMessageSequence":null}})
}

/// The account's controller: the owner is signed in, the chat's history is
/// saved, and the computer stays asleep while it is being woken.
struct SleepingComputer;
#[async_trait::async_trait]
impl RpcService for SleepingComputer {
    async fn handle(&self, method: &str, _params: Value) -> Result<RpcReply, RpcError> {
        use futures::StreamExt as _;
        let pending = |initial: Value| {
            RpcReply::Stream(Box::pin(
                futures::stream::once(async move { initial }).chain(futures::stream::pending()),
            ))
        };
        match method {
            methods::CLOUD_ACCOUNT_STATUS => {
                Ok(pending(json!({"user":{"id":"owner"},"orgId":null})))
            }
            methods::CLOUD_HISTORY => RpcReply::value(&history()),
            methods::CLOUD_ENVIRONMENT => Ok(pending(json!({"state":"paused","epoch":1}))),
            _ => Ok(RpcReply::Stream(Box::pin(futures::stream::pending()))),
        }
    }
}

/// The computer once awake: it serves the linked image and the visual.
struct AwakeComputer {
    png: Vec<u8>,
}
#[async_trait::async_trait]
impl RpcService for AwakeComputer {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        use base64::Engine as _;
        if method == methods::READ_ATTACHMENT_CHUNK {
            // The visual has no assets.
            if params["path"] != VISUAL {
                return Err(RpcError::Failed(zuse_protocol::ATTACHMENT_NOT_FOUND.into()));
            }
            return RpcReply::value(&json!({
                "name": "v_fixture-visual.luau",
                "mimeType": "application/octet-stream",
                "data": base64::engine::general_purpose::STANDARD.encode(VISUAL_SCRIPT),
                "nextOffset": VISUAL_SCRIPT.len(),
                "done": true,
            }));
        }
        if method == methods::READ_WORKSPACE_IMAGE {
            return RpcReply::value(&zuse_protocol::WorkspaceImageChunk {
                checkout_id: "checkout".into(),
                content_hash: "hash".into(),
                mime_type: "image/png".into(),
                data: base64::engine::general_purpose::STANDARD.encode(&self.png),
                next_offset: self.png.len(),
                size: self.png.len(),
                done: true,
            });
        }
        Ok(RpcReply::Stream(Box::pin(futures::stream::pending())))
    }
}

impl Shell {
    /// Open the scripted cloud chat whose computer is asleep.
    pub fn fixture_open_sleeping_cloud_chat(&mut self, cx: &mut Context<Self>) {
        self.reduced_motion = true;
        self.state.update(cx, |state, cx| {
            state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
            let project = json!({"projectId":"project","accountId":"owner",
                "repositoryIdentity":"github.com/owner/repo","displayName":"repo"});
            state.apply_cloud_sidebar_catalog(
                &json!({"accountId":"owner","organizationId":null,"ownerId":"owner","projects":[project]}),
                &json!({"accountId":"owner","organizationId":null,"workspaces":[]}), cx,
            );
        });
        let controller = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
            Arc::new(SleepingComputer),
        ));
        self.open_cloud_conversation(
            CloudTarget {
                controller: controller.into(),
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            },
            json!({"workspaceId":"task","initialSessionId":"session","title":"Reasoning slider",
                "state":"paused","desiredState":"paused"}),
            Value::Null,
            cx,
        );
    }
}

impl ChatSurface {
    /// Click the reply's image link, as the transcript does.
    pub fn fixture_click_image_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.chat.front.cloud().cloned() else {
            return;
        };
        let transcript = view.read(cx).transcript_for_test().clone();
        let Some(link) = transcript.update(cx, |transcript, cx| transcript.link_ui(cx)) else {
            return;
        };
        let activation = crate::markdown::render::LinkActivation {
            target: crate::markdown::render::LinkTarget::new("Updated reasoning slider", IMAGE),
            action: crate::markdown::render::LinkAction::Primary,
            source_session: Some("session".into()),
        };
        window.defer(cx, move |window, cx| {
            let _ = (link.handler)(&activation, window, cx);
        });
    }

    /// The wake did not reach the computer.
    pub fn fixture_fail_wake(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.chat.front.cloud().cloned() {
            view.update(cx, |view, cx| view.fail_wake_for_fixture(cx));
        }
    }
}

impl Shell {
    /// The computer wakes and its tools connect, serving `png`.
    pub fn fixture_wake_with_image(&mut self, png: Vec<u8>, cx: &mut Context<Self>) {
        let engine = crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(
            Arc::new(AwakeComputer { png }),
        ));
        self.conversation_state(cx).update(cx, |state, cx| {
            state.set_test_engine(engine);
            cx.notify();
        });
    }

    /// Show the conversation again (the chat tab), keeping the file tab.
    pub fn fixture_show_conversation(&mut self, cx: &mut Context<Self>) {
        self.activate_main_tab(None, cx);
    }
}
