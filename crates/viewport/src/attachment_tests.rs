use super::*;
use std::prelude::v1::test;

fn fixture(
    cx: &mut TestAppContext,
) -> (
    WindowHandle<WorkspaceView>,
    UnboundedReceiver<Value>,
    UnboundedSender<Value>,
) {
    cx.update(initialize);
    let (requests, rx) = futures::channel::mpsc::unbounded();
    let (events, frames) = futures::channel::mpsc::unbounded();
    let window = cx.add_window(|window, cx| {
        WorkspaceView::new(
            Transport {
                requests,
                events: frames,
            },
            window,
            cx,
        )
    });
    window
        .update(cx, |view, _, _| {
            view.connected = true;
            view.connection_epoch = 3;
            view.composer_generation = 7;
        })
        .unwrap();
    (window, rx, events)
}

#[gpui::test]
fn attachment_paste_admission_requires_connected_composer_focus(cx: &mut TestAppContext) {
    let (window, mut requests, _events) = fixture(cx);
    window
        .update(cx, |view, window, cx| {
            window.focus(&view.terminal_input.read(cx).focus_handle(cx), cx);
            assert!(!view.paste_attachments(1, window, cx));
            window.focus(&view.input.read(cx).focus_handle(cx), cx);
            view.settings = true;
            assert!(!view.paste_attachments(2, window, cx));
            view.settings = false;
            assert!(view.paste_attachments(3, window, cx));
            view.connected = false;
            assert!(!view.paste_attachments(4, window, cx));
            assert!(view.error.as_deref().unwrap().contains("Reconnect"));
        })
        .unwrap();
    let mut accepted = vec![];
    while let Ok(frame) = requests.try_recv() {
        if frame["ui"] == "pasteAttachments" {
            accepted.push(frame);
        }
    }
    assert_eq!(
        accepted,
        vec![json!({"ui":"pasteAttachments","ticket":3,"generation":7,"epoch":3})]
    );
}

#[gpui::test]
fn attachment_results_require_current_composer_and_connection(cx: &mut TestAppContext) {
    let (window, _requests, _events) = fixture(cx);
    window.update(cx, |view, _, cx| {
        view.receive(json!({"uploading":2,"generation":7,"epoch":3}),cx);
        for frame in [
            json!({"uploading":10,"generation":6,"epoch":3}),
            json!({"uploading":10,"generation":7,"epoch":2}),
            json!({"uploading":10,"generation":7,"epoch":"3"}),
            json!({"uploading":10,"generation":7}),
            json!({"attachment":{"error":"Old failure"},"generation":7,"epoch":2}),
            json!({"attachment":{"name":"old.txt","path":"/old.txt"},"generation":6,"epoch":3}),
        ] {view.receive(frame,cx);}
        assert_eq!(view.uploading,2); assert!(view.attachments.is_empty()); assert!(view.error.is_none());
        view.receive(json!({"attachment":{"name":"current.txt","mime":"text/plain","path":"/current.txt"},"generation":7,"epoch":3}),cx);
        assert_eq!(view.uploading,1); assert_eq!(view.attachments.len(),1);
        view.receive(json!({"attachment":{"error":"Not admitted"},"generation":7,"epoch":3,"uploadRejected":true}),cx);
        assert_eq!(view.uploading,1); assert_eq!(view.error.as_deref(),Some("Not admitted"));
        view.connected=false;
        view.receive(json!({"attachment":{"error":"Late failure"},"generation":7,"epoch":3}),cx);
        assert_eq!(view.uploading,1); assert_eq!(view.error.as_deref(),Some("Not admitted"));
    }).unwrap();
}

#[gpui::test]
fn attention_gate_uses_live_urgency_and_retains_wake_cutoff(cx: &mut TestAppContext) {
    use zuse_protocol::{
        AttentionEntry, AttentionPolicy, AttentionTarget, SidebarPreferencesState,
    };
    let (window, _requests, _events) = fixture(cx);
    window
        .update(cx, |view, _, _| {
            let now = chrono::Utc::now();
            let since = now - chrono::TimeDelta::minutes(5);
            let woke = now - chrono::TimeDelta::seconds(10);
            let chats = vec![
                serde_json::from_value(
                    json!({"id":"root","deviceId":"local","archived":false,"createdAt":since}),
                )
                .unwrap(),
            ];
            let mut sessions: Vec<zuse_protocol::Session> = vec![
                serde_json::from_value(
                    json!({"chatId":"root","deviceId":"local","status":"idle","updatedAt":now}),
                )
                .unwrap(),
            ];
            view.sidebar_preferences = Some(SidebarPreferencesState {
                initialized: true,
                attention: vec![AttentionEntry {
                    target: AttentionTarget::thread("root"),
                    policy: AttentionPolicy::Snoozed {
                        change_id: "s".into(),
                        until: now + chrono::TimeDelta::hours(1),
                        since: Some(since),
                    },
                }],
                ..Default::default()
            });
            assert!(!view.attention_gate(&chats, &sessions, "root", now).allowed);
            sessions[0].last_urgent_at = Some(woke);
            sessions[0].status = zuse_protocol::SessionStatus::Errored;
            let gate = view.attention_gate(&chats, &sessions, "root", now);
            assert!(gate.allowed);
            // Inclusive cutoff at the waking event (the protocol's
            // `happened_before` compares with strict `<`, so the waking
            // event itself still cues).
            assert_eq!(gate.since, Some(woke));
            // Completion/reconnect retains the canonical urgent stamp; it cannot re-hide the row.
            sessions[0].status = zuse_protocol::SessionStatus::Idle;
            assert_eq!(view.attention_gate(&chats, &sessions, "root", now), gate);
        })
        .unwrap();
}

/// The sidebar-preferences watch is stamped with the live link epoch (the
/// browser link admits nothing else), on first connect and after every
/// reconnect, and only when the capability first appears on a link.
#[gpui::test]
fn sidebar_preferences_watch_carries_the_live_epoch_on_every_connection(cx: &mut TestAppContext) {
    let (window, mut requests, _events) = fixture(cx);
    let identity = json!({
        "deviceId": "00000000-0000-4000-8000-000000000001",
        "capabilities": [zuse_protocol::capabilities::THREAD_ATTENTION_V1],
    });
    let watches = |requests: &mut UnboundedReceiver<Value>| {
        let mut epochs = vec![];
        while let Ok(frame) = requests.try_recv() {
            if frame["method"] == methods::WATCH_SIDEBAR_PREFERENCES {
                epochs.push(frame["epoch"].clone());
            }
        }
        epochs
    };
    window
        .update(cx, |view, _, cx| {
            view.receive_connection(&json!({"connection":"connected","epoch":5}), cx);
            view.verify_engine(&identity, cx);
            assert!(view.connected && view.attention_supported);
        })
        .unwrap();
    assert_eq!(watches(&mut requests), [json!(5)]);
    // The same link verified again: the capability did not newly appear.
    window
        .update(cx, |view, _, cx| view.verify_engine(&identity, cx))
        .unwrap();
    assert!(watches(&mut requests).is_empty());
    // A reconnect opens a new link (new epoch): the watch goes out again on it.
    window
        .update(cx, |view, _, cx| {
            view.receive_connection(&json!({"connection":"disconnected"}), cx);
            assert!(!view.attention_supported);
            view.receive_connection(&json!({"connection":"connected","epoch":6}), cx);
            view.verify_engine(&identity, cx);
        })
        .unwrap();
    assert_eq!(watches(&mut requests), [json!(6)]);
    // An engine without the capability is not watched.
    window
        .update(cx, |view, _, cx| {
            view.receive_connection(&json!({"connection":"disconnected"}), cx);
            view.receive_connection(&json!({"connection":"connected","epoch":7}), cx);
            view.verify_engine(
                &json!({"deviceId": "00000000-0000-4000-8000-000000000001", "capabilities": []}),
                cx,
            );
            assert!(!view.attention_supported);
        })
        .unwrap();
    assert!(watches(&mut requests).is_empty());
    // The same link (epoch 7) then reports the capability: exactly one watch,
    // stamped with that link's epoch, and none while it stays supported.
    window
        .update(cx, |view, _, cx| {
            view.verify_engine(&identity, cx);
            assert!(view.connected && view.attention_supported);
        })
        .unwrap();
    assert_eq!(watches(&mut requests), [json!(7)]);
    window
        .update(cx, |view, _, cx| view.verify_engine(&identity, cx))
        .unwrap();
    assert!(watches(&mut requests).is_empty());
}
