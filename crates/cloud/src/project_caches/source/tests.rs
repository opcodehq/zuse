use super::*;
#[test]
fn private_git_helper_is_ephemeral_and_refuses_other_hosts_and_token_export() {
    let path = askpass().unwrap();
    let secret = "fixture-repository-scoped-credential";
    for (prompt, expected) in [
        (
            "Username for 'https://github.com': ",
            Some("x-access-token"),
        ),
        (
            "Password for 'https://x-access-token@github.com': ",
            Some(secret),
        ),
        ("Password for 'https://attacker.example': ", None),
        ("Password for 'http://x-access-token@github.com': ", None),
        ("get", None),
    ] {
        let result = std::process::Command::new(&path)
            .arg(prompt)
            .env_clear()
            .env("ZUSE_PROJECT_FETCH_TOKEN", secret)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), expected.is_some());
        assert_eq!(
            String::from_utf8(result.stdout).unwrap(),
            expected.unwrap_or("")
        );
        assert!(result.stderr.is_empty());
    }
    assert!(!std::fs::read_to_string(&path).unwrap().contains(secret));
    let original = path.to_path_buf();
    drop(path);
    assert!(!original.exists());
}
#[tokio::test]
async fn authenticated_fetch_cannot_use_file_transport_or_an_expired_credential() {
    let root = tempfile::tempdir().unwrap();
    let mut credential = SourceCredential {
        token: zeroize::Zeroizing::new("fixture-secret".into()),
        github_user_id: 7,
        expires_at: chrono::Utc::now().timestamp_millis() + 60_000,
        provider_expires_at: chrono::Utc::now().timestamp_millis() + 60_000,
        authorization: "opaque".into(),
    };
    git(root.path(), &["init", "--bare", "."], false)
        .await
        .unwrap();
    let source = root.path().join("valid-source");
    git(root.path(), &["init", source.to_str().unwrap()], false)
        .await
        .unwrap();
    std::fs::write(source.join("README"), "credential-free fixture").unwrap();
    git(&source, &["add", "."], false).await.unwrap();
    git(
        &source,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-m",
            "source",
        ],
        false,
    )
    .await
    .unwrap();
    let url = format!("file://{}", source.display());
    let error = git_authenticated(
        root.path(),
        &["fetch", "--", &url, "HEAD"],
        false,
        Some(&credential),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "project_cache_git_failed");
    credential.expires_at = 0;
    let error = git_authenticated(
        root.path(),
        &[
            "fetch",
            "--",
            "https://github.com/example/repository.git",
            "main",
        ],
        false,
        Some(&credential),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "project_cache_source_credential_expired");
    let config = std::fs::read_to_string(root.path().join("config")).unwrap();
    assert!(!config.contains("fixture-secret"));
    assert!(!config.contains("askpass"));
    assert!(!config.contains("credential"));
}
#[test]
fn only_exact_public_repository_metadata_can_authorize_anonymous_sources() {
    public_metadata(
        "example/repository",
        &json!({"id":1,"private":false,"full_name":"Example/Repository"}),
    )
    .unwrap();
    for value in [
        json!({"id":1,"private":true,"full_name":"example/repository"}),
        json!({"id":1,"private":false,"full_name":"other/repository"}),
        json!({"id":0,"private":false,"full_name":"example/repository"}),
        json!({"id":1,"full_name":"example/repository"}),
    ] {
        assert!(public_metadata("example/repository", &value).is_err());
    }
}
