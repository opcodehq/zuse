use super::*;
use crate::managed_bases::bootstrap::ImagePins;
use base64::engine::general_purpose::STANDARD;

fn request() -> Request {
    Request {
        version: 1,
        provider: zuse_protocol::cloud_computers::ProviderId::Boat,
        purpose: Purpose::InitialAllocation,
        operation_id: "op-one".into(),
        workspace_id: "workspace-one".into(),
        generation: 1,
        storage_incarnation_id: "disk-one".into(),
        source_machine_id: "machine-one".into(),
        image_pins: ImagePins {
            runtime_sha256: "a".repeat(64),
            supervisor_sha256: "b".repeat(64),
            service_sha256: "c".repeat(64),
            manifest_sha256: "d".repeat(64),
            helper_sha256: "e".repeat(64),
            runtime_update_helper_sha256: None,
        },
    }
}

#[test]
fn one_command_carries_the_unchanged_loader_and_request_but_never_the_credential() {
    let request = request();
    let command = command(&request, "launch-lines", "/tmp/zuse-rust-boot-op-one").unwrap();
    assert!(command.starts_with("sudo -n /usr/bin/python3 -I -B -c '"));
    assert!(!command.contains("private-boot-credential"));
    let encoded = command.rsplit(' ').next().unwrap().trim_matches('\'');
    let args: Value = serde_json::from_slice(&STANDARD.decode(encoded).unwrap()).unwrap();
    assert_eq!(args["loader"], LOADER);
    assert_eq!(args["starter"], STARTER);
    assert_eq!(args["request"], request.encoded().unwrap());
    assert_eq!(args["helperSha256"], "e".repeat(64));
    assert_eq!(args["staged"], "/tmp/zuse-rust-boot-op-one");
    assert_eq!(args["launch"], "launch-lines");
    assert_eq!(args["deadlineSeconds"], GUEST_DEADLINE_SECONDS);
    assert_eq!(args["launchSeconds"], GUEST_LAUNCH_SECONDS);
    assert_eq!(
        credential_path("op-one"),
        "/run/zuse-fresh-start/op-one/boot"
    );
}

mod server_path;
