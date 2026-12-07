use zuse_remote::{Invitation, PairedTarget};
#[test]
fn paired_targets_roundtrip_private_links_without_exposing_keys_in_socket_urls_or_debug() {
    for origin in [
        "https://engine.example:8443",
        "http://127.0.0.1:27666",
        "http://[::1]:27666",
    ] {
        let target = PairedTarget::new(origin, Invitation::generate().unwrap()).unwrap();
        let exported = target.export_link().unwrap();
        let restored = PairedTarget::parse_link(&exported).unwrap();
        assert_eq!(restored.socket_url(), target.socket_url());
        assert!(
            target
                .socket_url()
                .ends_with(target.invitation().id.as_str())
        );
        assert!(
            !target
                .socket_url()
                .contains(&target.invitation().secret.expose())
        );
        assert!(!format!("{target:?}").contains(&target.invitation().secret.expose()));
        assert!(
            target
                .socket_url()
                .starts_with(if origin.starts_with("https") {
                    "wss://"
                } else {
                    "ws://"
                })
        );
    }
}
#[test]
fn paired_targets_reject_credentials_queries_paths_and_insecure_remote_app_origins() {
    for origin in [
        "https://user:password@engine.example",
        "https://engine.example/api/rpc",
        "https://engine.example?token=private",
        "https://engine.example#private",
        "http://engine.example",
        "ws://192.168.1.2",
        "file:///tmp/engine",
        "javascript:alert(1)",
    ] {
        assert!(
            PairedTarget::new(origin, Invitation::generate().unwrap()).is_err(),
            "accepted {origin}"
        );
    }
    assert!(PairedTarget::parse_link("https://engine.example/#token=wrong").is_err());
    assert!(PairedTarget::parse_link(&"a".repeat(2049)).is_err());
}
