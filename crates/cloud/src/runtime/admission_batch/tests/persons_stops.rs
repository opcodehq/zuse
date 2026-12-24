//! What an Intern reads of its thread to know a person stopped it
//! ([`RuntimeControl::chat_stops`]): the Stops the apps send, each under its
//! own id, and nothing a message did to the running turn. Real PG under the
//! restricted role.
use super::asset_release::{SESSION, WS, access};
use super::message_record::{count, idle};
use super::steer_settings::{runs, settings, submit};
use super::*;
use zuse_protocol::messages::Act;

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_persons_stop_from_any_app_is_listed_and_send_now_is_not() {
    let f = idle().await;
    let now = f.now + 100_000;
    submit(&f, "turn", "run", Some(settings("codex", "fixture")), now).await;
    runs(&f, "send:turn", now + 1).await;
    let send = |request: Value, at: i64| {
        let request = serde_json::from_value(request).unwrap();
        let control = &f.control;
        async move {
            let sent = control
                .task_command_submit(WS, &access(), request, at)
                .await;
            sent.unwrap_or_else(|refused| panic!("refused: {}", refused.code));
        }
    };
    let stops = || async { f.control.chat_stops(WS, SESSION).await.unwrap() };

    // A message for the running turn, by each act and as it is sent.
    submit(&f, "joins", "join-turn", None, now + 2).await;
    for (n, verb) in ["send-now", "join-turn"].into_iter().enumerate() {
        let at = now + 3 + n as i64;
        submit(&f, verb, "queue", None, at).await;
        let act: Act = serde_json::from_value(json!({"verb": verb})).unwrap();
        f.control
            .message_act(WS, &access(), SESSION, verb, &act, at)
            .await
            .unwrap();
    }
    let interrupts = "SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND envelope->>'kind'='zuse.session.interrupt'";
    assert_eq!(
        count(&f, interrupts).await,
        0,
        "none of them stops the turn"
    );
    // "Send now" of a released app stops the turn to run its message.
    submit(&f, "old-app", "queue", None, now + 5).await;
    let old = json!({"commandId": "c-old", "sessionId": SESSION, "wake": "preserve-sleep",
        "action": {"type": "send-now", "queueId": "old-app", "revision": 1}});
    send(old, now + 6).await;
    assert_eq!(count(&f, interrupts).await, 1);
    assert_eq!(stops().await, Vec::<Value>::new(), "no person pressed Stop");

    // The Stop of each app, as it is sent. Only how they name its message
    // differs, and whether they say what they leave out.
    let desktop = json!({"commandId": "desktop", "sessionId": SESSION, "wake": "preserve-sleep",
        "action": {"type": "submit", "messageId": "desktop", "payload": {"kind": "interrupt"},
                   "attachments": [], "basedOn": null}});
    let web = json!({"commandId": "web", "sessionId": SESSION, "wake": "preserve-sleep",
        "action": {"type": "submit", "messageId": "message:web", "payload": {"kind": "interrupt"},
                   "attachments": [], "basedOn": null}});
    let phone = json!({"commandId": "phone", "sessionId": SESSION, "wake": "preserve-sleep",
        "action": {"type": "submit", "messageId": "message:phone", "payload": {"kind": "interrupt"}}});
    send(desktop, now + 10).await;
    send(web, now + 20).await;
    send(phone.clone(), now + 30).await;
    // Sent again after a lost answer, it is the same Stop.
    send(phone, now + 40).await;
    assert_eq!(
        stops().await,
        [
            json!({"id": "phone", "at": now + 30}),
            json!({"id": "web", "at": now + 20}),
            json!({"id": "desktop", "at": now + 10}),
        ]
    );
    let other = f.control.chat_stops(WS, "another-chat").await.unwrap();
    assert_eq!(other, Vec::<Value>::new());
    f.close().await;
}
