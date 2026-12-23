use super::*;

fn project_file(contents: &str) -> ProjectFileContents {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join(PROJECT_FILE), contents).unwrap();
    read_project_file(root.path())
}

#[test]
fn the_project_file_sets_ports_and_files_without_any_action() {
    let file = project_file(r#"{ "worktree": { "ports": 4, "copyFiles": [".env"] } }"#);
    assert_eq!(file.issue, None);
    let environment = file.environment.unwrap();
    assert_eq!(environment.port_count, 4);
    assert_eq!(environment.copy_files, [".env"]);

    let file = project_file(
        r#"{ "actions": [{ "name": "Stop", "command": "make down", "icon": "configure", "runOnWorktreeRemove": true }] }"#,
    );
    assert!(file.actions[0].run_on_worktree_remove);
    assert!(file.environment.is_none());

    let file = project_file(r#"{ "worktree": { "copyFiles": ["../secrets"] } }"#);
    assert!(file.issue.unwrap().contains("inside the project"));
    assert!(file.environment.is_none());
}

#[test]
fn saved_settings_replace_the_project_file_until_they_are_cleared() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(
        project.join(PROJECT_FILE),
        r#"{ "worktree": { "ports": 4 } }"#,
    )
    .unwrap();
    let store = ProjectActionsStore::open(root.path(), root.path()).unwrap();
    let shown = |snapshot: ProjectActionsSnapshot| {
        let settings = snapshot.environment.unwrap();
        (settings.environment.port_count, settings.saved)
    };
    assert_eq!(
        shown(store.snapshot("space", &project).unwrap()),
        (4, false)
    );
    let saved = ProjectEnvironment {
        port_count: 2,
        copy_files: vec![],
    };
    let snapshot = store
        .set_environment("space", &project, Some(saved))
        .unwrap();
    assert_eq!(shown(snapshot), (2, true));
    let reopened = ProjectActionsStore::open(root.path(), root.path()).unwrap();
    assert_eq!(reopened.environment_for(&project).port_count, 2);
    let snapshot = reopened.set_environment("space", &project, None).unwrap();
    assert_eq!(shown(snapshot), (4, false));
}

#[cfg(unix)]
#[tokio::test]
async fn teardown_reports_its_status_and_is_stopped_when_it_hangs() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().canonicalize().unwrap();
    let worktree = project.join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let terminals = Terminals::new();
    let action = |command: &str| ProjectAction {
        id: "stop".into(),
        name: "Stop".into(),
        command: command.into(),
        icon: ProjectActionIcon::Configure,
        run_on_worktree_create: false,
        run_on_worktree_remove: true,
    };
    let run = async |command: &str, timeout| {
        run_teardown_within(
            &terminals,
            &action(command),
            &project,
            &worktree,
            "chat",
            timeout,
        )
        .await
    };
    let limit = Duration::from_secs(60);
    let passed = run("test \"$PWD\" = \"$ZUSE_WORKTREE_PATH\"", limit).await;
    assert_eq!(passed.error, None);
    let failed = run("sh -c 'exit 3'", limit).await;
    assert!(failed.error.unwrap().contains("status 3"));

    // It ignores the hangup a closed terminal sends, and must still end.
    let started = Instant::now();
    let hung = run(
        "sh -c 'trap \"\" HUP TERM INT; echo $$ > pid; while :; do sleep 1; done'",
        Duration::from_secs(5),
    )
    .await;
    assert!(hung.error.unwrap().contains("stopped after 5 seconds"));
    assert!(started.elapsed() < Duration::from_secs(20));
    let pid: i32 = std::fs::read_to_string(worktree.join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only asks whether the process exists.
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "the command still runs");

    // Their output stays with the chat, and does not hold the worktree.
    let listed = terminals.list_owned("chat");
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0].title.as_deref(), Some("Stop (teardown)"));
    assert!(!terminals.has_live_checkout(&worktree));
    terminals.close_checkout(&worktree).await.unwrap();
    assert_eq!(terminals.list_owned("chat").len(), 3);
}
