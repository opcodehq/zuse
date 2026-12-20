//! Zappers were renamed Interns in code only. Desktops, engines, servers,
//! computers and phones from before the rename read and store the old names,
//! so every name that crosses a process boundary or is stored is still
//! written under its pre-rename value and read under either.
use serde_json::json;
use zuse_protocol::{
    SidebarPreferencesState,
    chat_bridges::MessageSource,
    interns::{
        self, COORDINATOR_CHAT_PREFIX, InternIssueOwner, WORKER_CHAT_PREFIX, legacy,
        worker_chat_id_for,
    },
    methods,
    presentation::intern_panel::{intern_chat_id, intern_thread_chat_id},
};

#[test]
fn renamed_tags_are_written_under_their_pre_rename_names() {
    let owner = serde_json::to_value(InternIssueOwner::Intern).unwrap();
    assert_eq!(owner, json!({"type": "zapper"}));
    for tag in ["zapper", "intern"] {
        assert_eq!(
            serde_json::from_value::<InternIssueOwner>(json!({"type": tag})).unwrap(),
            InternIssueOwner::Intern
        );
    }

    let sender = json!({"zapperId": "z", "chatId": "c", "name": "Ada", "avatar": null});
    let source: MessageSource =
        serde_json::from_value(json!({"_tag": "intern", "text": "hi", "sender": sender})).unwrap();
    let written = serde_json::to_value(&source).unwrap();
    assert_eq!(written["_tag"], "zapper");
    assert_eq!(written["sender"]["zapperId"], "z");
    assert_eq!(
        serde_json::from_value::<MessageSource>(written).unwrap(),
        source
    );
}

#[test]
fn sidebar_bindings_go_out_under_their_pre_rename_name() {
    let state: SidebarPreferencesState = serde_json::from_value(json!({
        "revision": 1, "synced": true, "initialized": true,
        "internBindings": [{"chatId": "zapper-z-0", "homeDeviceId": "d", "internId": "z", "role": "captain"}],
    }))
    .unwrap();
    let wire = serde_json::to_value(&state).unwrap();
    assert!(wire.get("internBindings").is_none());
    assert_eq!(wire["zapperBindings"][0]["zapperId"], "z");
}

#[test]
fn new_chat_ids_use_the_prefixes_older_readers_know() {
    assert_eq!(COORDINATOR_CHAT_PREFIX, "zapper-");
    assert_eq!(WORKER_CHAT_PREFIX, "zapper-worker-");
    assert_eq!(interns::first_coordinator_chat("z"), "zapper-z-0");
    for id in ["zapper-z-0", "intern-z-0", "zot-z-0"] {
        assert!(intern_chat_id(id), "{id}");
    }
    for id in ["zapper-worker-c", "intern-worker-c", "zot-worker-c"] {
        assert!(intern_thread_chat_id(id), "{id}");
        assert!(worker_chat_id_for(id, "c"), "{id}");
    }
    // A delegate from a pre-release build goes to older engines renamed.
    let forwarded = legacy::to_legacy_params(json!({
        "internId": "z",
        "action": {"type": "delegate", "worker": {"chatId": "intern-worker-c"}},
    }));
    assert_eq!(forwarded["zapperId"], "z");
    assert_eq!(forwarded["action"]["worker"]["chatId"], "zapper-worker-c");
}

#[test]
fn every_pre_rename_method_name_still_resolves() {
    for (old, current) in [
        ("ZapperCommand", "InternCommand"),
        ("ZotCommand", "InternCommand"),
        ("WatchZots", "WatchInterns"),
        ("BindZotWorker", "BindInternWorker"),
        ("CloudZappers", methods::CLOUD_INTERNS),
        ("CloudZapperComputers", methods::CLOUD_INTERN_COMPUTERS),
        ("DiscordZapperChange", methods::DISCORD_INTERN_CHANGE),
    ] {
        assert_eq!(methods::current_name(old), Some(current), "{old}");
    }
}

#[test]
fn replies_to_pre_rename_names_use_pre_rename_fields() {
    let computers = legacy::reply_to_legacy(
        methods::CLOUD_INTERN_COMPUTERS,
        json!({"accountId": "a", "internComputers": [
            {"internId": "z", "launch": {"internId": "z", "commandId": "c"}}
        ]}),
    );
    assert_eq!(
        computers,
        json!({"accountId": "a", "zapperComputers": [
            {"zapperId": "z", "launch": {"zapperId": "z", "commandId": "c"}}
        ]})
    );
    let snapshots = legacy::reply_to_legacy(
        methods::CLOUD_INTERNS,
        json!({"accountId": "a", "interns": [{"intern": {"id": "z"}, "files": []}]}),
    );
    assert_eq!(
        snapshots,
        json!({"accountId": "a", "zappers": [{"zapper": {"id": "z"}, "files": []}]})
    );
    assert_eq!(
        legacy::reply_to_legacy(
            zuse_protocol::control::INTERN_EVENTS,
            json!([{"id": "e", "internId": "z"}])
        ),
        json!([{"id": "e", "zapperId": "z"}])
    );
}
