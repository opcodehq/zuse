//! Repository baking: which repositories are planned, the repository set
//! digest, and the resumable step against the in-memory builder.
use super::repositories::*;
use super::*;

pub(super) fn repository(project: &str, name: &str, visibility: &str) -> PlannedRepository {
    PlannedRepository {
        project_id: project.into(),
        repository_identity: format!("github.com/{name}"),
        repository_url: format!("https://github.com/{name}.git"),
        default_branch: "main".into(),
        visibility: visibility.into(),
    }
}

#[test]
fn organization_images_leave_private_repositories_out() {
    let all = [
        repository("p1", "team/app", "private"),
        repository("p2", "team/docs", "public"),
    ];
    let (planned, skipped) = select("organization:team", &all);
    assert_eq!(planned, vec![all[1].clone()]);
    assert_eq!(skipped[0].reason, "organization_private_repository");
}

#[tokio::test]
async fn git_snapshots_hold_full_history_or_the_tip_and_no_config() {
    // A local upstream stands in for GitHub.
    let dir = tempfile::tempdir().unwrap();
    let upstream = dir.path().join("team").join("app.git");
    std::fs::create_dir_all(&upstream).unwrap();
    let work = dir.path().join("work");
    let run = |args: &[&str], cwd: &std::path::Path| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "a")
            .env("GIT_AUTHOR_EMAIL", "a@example.com")
            .env("GIT_COMMITTER_NAME", "a")
            .env("GIT_COMMITTER_EMAIL", "a@example.com")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    run(&["init", "-q", "--bare", "-b", "main"], &upstream);
    run(
        &["init", "-q", "-b", "main", work.to_str().unwrap()],
        dir.path(),
    );
    for n in 0..3 {
        std::fs::write(work.join("file.txt"), format!("{n}\n")).unwrap();
        run(&["add", "."], &work);
        run(&["commit", "-q", "-m", &format!("c{n}")], &work);
    }
    let head = run(&["rev-parse", "HEAD"], &work);
    run(&["push", "-q", upstream.to_str().unwrap(), "main"], &work);
    let list = |file: &std::path::Path| {
        let listing = std::process::Command::new("tar")
            .arg("-tf")
            .arg(file)
            .output()
            .unwrap();
        String::from_utf8(listing.stdout).unwrap()
    };
    let image = format!("uimg_{}", "2".repeat(32));
    // A small history is baked whole: no shallow boundary, so the runtime's
    // local clone of it is a file copy.
    let source = super::repository_source::GitRepositorySource::for_test(
        dir.path().join("cache"),
        format!("file://{}", dir.path().display()),
        64 * 1024 * 1024,
    );
    let made = source
        .snapshot(
            &image,
            "user-alice",
            &repository("p1", "team/app", "public"),
        )
        .await
        .unwrap();
    assert_eq!(made.commit, head);
    let listing = list(&made.file);
    assert!(!listing.lines().any(|l| l == "shallow"), "{listing}");
    assert!(listing.lines().any(|l| l.ends_with(".pack")), "{listing}");
    assert!(
        !listing
            .lines()
            .any(|l| l.starts_with("config") || l.starts_with("hooks"))
    );
    // A second call reuses the same snapshot.
    let again = source
        .snapshot(
            &image,
            "user-alice",
            &repository("p1", "team/app", "public"),
        )
        .await
        .unwrap();
    assert_eq!(again.sha256, made.sha256);
    source.discard(&image);
    assert!(!made.file.exists());
    // Over the full-history limit: only the tip, with its shallow boundary.
    let source = super::repository_source::GitRepositorySource::for_test(
        dir.path().join("cache"),
        format!("file://{}", dir.path().display()),
        1,
    );
    let tip = source
        .snapshot(
            &image,
            "user-alice",
            &repository("p1", "team/app", "public"),
        )
        .await
        .unwrap();
    assert_eq!(tip.commit, head);
    assert!(list(&tip.file).lines().any(|l| l == "shallow"));
}
