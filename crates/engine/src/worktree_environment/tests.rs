use super::*;
use std::collections::HashSet;

struct Project {
    temp: tempfile::TempDir,
    root: PathBuf,
}

impl Project {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("project");
        std::fs::create_dir(&root).unwrap();
        Self { temp, root }
    }

    fn environments(&self) -> WorktreeEnvironments {
        WorktreeEnvironments::open(&self.temp.path().join("data"))
    }

    /// A Git folder that ignores `ignored`, standing in for a new worktree.
    fn worktree(&self, name: &str, ignored: &str) -> PathBuf {
        let path = self.root.parent().unwrap().join(name);
        std::fs::create_dir(&path).unwrap();
        let init = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&path)
            .status()
            .unwrap();
        assert!(init.success());
        std::fs::write(path.join(".gitignore"), ignored).unwrap();
        path
    }

    fn copy(&self, worktree: &Path, paths: &[&str]) -> Vec<Option<String>> {
        let paths: Vec<String> = paths.iter().map(|path| path.to_string()).collect();
        copy_files(&self.root, worktree, &paths)
            .into_iter()
            .map(|file| file.skipped)
            .collect()
    }
}

fn settings(port_count: u16) -> ProjectEnvironment {
    ProjectEnvironment {
        port_count,
        copy_files: Vec::new(),
    }
}

#[test]
fn worktrees_created_at_once_never_share_a_port() {
    let project = Project::new();
    let paths: Vec<PathBuf> = (0..24)
        .map(|index| {
            let path = project.root.parent().unwrap().join(format!("wt-{index}"));
            std::fs::create_dir(&path).unwrap();
            path
        })
        .collect();
    let environments: Vec<WorktreeEnvironment> = std::thread::scope(|scope| {
        let running: Vec<_> = paths
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let project = &project;
                // Separate handles, as two engines on one computer would have.
                scope.spawn(move || {
                    project
                        .environments()
                        .prepare(&project.root, path, &settings(5 + index as u16))
                        .unwrap()
                })
            })
            .collect();
        running.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let all: Vec<u16> = environments.iter().flat_map(|e| e.ports.clone()).collect();
    assert_eq!(all.len(), (0..24).map(|index| 5 + index).sum::<usize>());
    assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
}

#[test]
fn a_worktree_keeps_its_ports_until_it_is_removed() {
    let project = Project::new();
    let worktree = project.worktree("calm-river", "");
    let first = project
        .environments()
        .prepare(&project.root, &worktree, &settings(3))
        .unwrap();
    assert_eq!(first.ports.len(), 3);

    // A restart, and a change of the project's settings, leave it alone.
    let reopened = project.environments();
    assert_eq!(reopened.get(&worktree).unwrap().unwrap().ports, first.ports);
    let again = reopened
        .ensure(&project.root, &worktree, &settings(20))
        .unwrap();
    assert_eq!(again.ports, first.ports);

    // Removed: another worktree may take the block, even this very one.
    reopened.release(&worktree, None).unwrap();
    assert!(reopened.get(&worktree).unwrap().unwrap().ports.is_empty());
    let taken = first.ports[0];
    let records = reopened.read().unwrap().worktrees;
    assert_eq!(
        free_block(&records, Path::new("/elsewhere"), Some(taken), 3),
        Some(taken)
    );
    // Restored: it gets the same ports back while they are free.
    let restored = reopened
        .ensure(&project.root, &worktree, &settings(3))
        .unwrap();
    assert_eq!(restored.ports, first.ports);
}

#[test]
fn a_port_something_listens_on_is_not_handed_out() {
    let project = Project::new();
    let worktree = project.worktree("busy", "");
    let environments = project.environments();
    let first = environments
        .prepare(&project.root, &worktree, &settings(2))
        .unwrap();
    environments.release(&worktree, None).unwrap();
    let _server = TcpListener::bind((Ipv4Addr::LOCALHOST, first.ports[1])).unwrap();
    let next = environments
        .ensure(&project.root, &worktree, &settings(2))
        .unwrap();
    assert!(!next.ports.contains(&first.ports[1]));
}

#[test]
fn processes_in_the_worktree_get_its_variables() {
    let project = Project::new();
    let worktree = project.worktree("quiet-lake", "");
    let environments = project.environments();
    let environment = environments
        .prepare(&project.root, &worktree, &settings(3))
        .unwrap();
    let variables = checkout_env::for_directory(&worktree);
    let base = environment.ports[0];
    assert_eq!(variables["ZUSE_PORT"], base.to_string());
    assert_eq!(variables["ZUSE_PORT_2"], (base + 2).to_string());
    assert_eq!(variables["ZUSE_PORT_COUNT"], "3");
    assert_eq!(variables["ZUSE_WORKTREE_NAME"], "quiet-lake");
    assert_eq!(variables["ZUSE_WORKTREE_PATH"], worktree.to_string_lossy());
    assert!(!variables.contains_key("ZUSE_PORT_3"));
    assert!(checkout_env::for_directory(&project.root).is_empty());
    environments.forget(&worktree).unwrap();
    assert!(checkout_env::for_directory(&worktree).is_empty());
    assert!(environments.get(&worktree).unwrap().is_none());
}

#[test]
fn local_files_are_copied_once_and_never_become_git_changes() {
    let project = Project::new();
    std::fs::create_dir(project.root.join("config")).unwrap();
    std::fs::write(project.root.join(".env"), "SECRET=1").unwrap();
    std::fs::write(project.root.join("config/local.toml"), "a = 1").unwrap();
    std::fs::write(project.root.join("notes.txt"), "tracked?").unwrap();
    let worktree = project.worktree("wt", ".env\nconfig/local.toml\n");
    let results = project.copy(
        &worktree,
        &[
            ".env",
            "config/local.toml",
            "notes.txt",
            ".env.local",
            "config",
        ],
    );
    assert_eq!(results[0], None);
    assert_eq!(results[1], None);
    assert!(results[2].as_ref().unwrap().contains("not ignored by Git"));
    assert!(results[3].as_ref().unwrap().contains("not found"));
    assert!(results[4].as_ref().unwrap().contains("not a file"));
    assert_eq!(
        std::fs::read_to_string(worktree.join("config/local.toml")).unwrap(),
        "a = 1"
    );
    assert!(!worktree.join("notes.txt").exists());

    // A second pass never replaces what the worktree has by now.
    std::fs::write(worktree.join(".env"), "SECRET=mine").unwrap();
    let again = project.copy(&worktree, &[".env"]);
    assert!(again[0].as_ref().unwrap().contains("already"));
    assert_eq!(
        std::fs::read_to_string(worktree.join(".env")).unwrap(),
        "SECRET=mine"
    );
}

#[test]
fn copies_stay_inside_the_size_limits() {
    let project = Project::new();
    let worktree = project.worktree("wt", "*.bin\n");
    let size = MAX_COPY_FILE_BYTES as usize;
    std::fs::write(project.root.join("big.bin"), vec![0; size + 1]).unwrap();
    for index in 0..5 {
        std::fs::write(project.root.join(format!("{index}.bin")), vec![0; size]).unwrap();
    }
    let results = project.copy(
        &worktree,
        &["big.bin", "0.bin", "1.bin", "2.bin", "3.bin", "4.bin"],
    );
    assert!(results[0].as_ref().unwrap().contains("larger than 5 MB"));
    assert!(results[1..5].iter().all(Option::is_none));
    assert!(results[5].as_ref().unwrap().contains("20 MB"));
    assert!(!worktree.join("4.bin").exists());
}

#[cfg(unix)]
#[test]
fn links_never_lead_a_copy_out_of_the_project_or_the_worktree() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let project = Project::new();
    let outside = project.root.parent().unwrap().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("key"), "private").unwrap();
    symlink(outside.join("key"), project.root.join("linked-file")).unwrap();
    symlink(&outside, project.root.join("linked-folder")).unwrap();
    std::fs::create_dir(project.root.join(".git")).unwrap();
    std::fs::write(project.root.join(".git/config"), "token").unwrap();
    symlink(".git/config", project.root.join("git-config")).unwrap();
    std::fs::create_dir(project.root.join("folder")).unwrap();
    std::fs::write(project.root.join("folder/file"), "x").unwrap();
    std::fs::write(project.root.join("shared.env"), "ok").unwrap();
    std::fs::set_permissions(
        project.root.join("shared.env"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    symlink("shared.env", project.root.join(".env")).unwrap();

    let worktree = project.worktree("wt", "*\n");
    symlink(&outside, worktree.join("folder")).unwrap();
    let results = project.copy(
        &worktree,
        &[
            "linked-file",
            "linked-folder/key",
            "git-config",
            "folder/file",
            ".env",
        ],
    );
    for index in 0..3 {
        assert!(
            results[index]
                .as_ref()
                .unwrap()
                .contains("outside the project"),
            "{results:?}"
        );
    }
    assert!(results[3].as_ref().unwrap().contains("plain folder"));
    assert!(!outside.join("file").exists());
    // A link that stays inside the project is copied as the file it names.
    assert_eq!(results[4], None);
    let copy = std::fs::symlink_metadata(worktree.join(".env")).unwrap();
    assert!(copy.is_file());
    assert_eq!(copy.permissions().mode() & 0o777, 0o600);
}

#[test]
fn settings_reject_paths_that_leave_the_project() {
    for path in ["../.env", "/etc/passwd", "a/../../b", ".git/config", "a\nb"] {
        let environment = ProjectEnvironment {
            port_count: 1,
            copy_files: vec![path.into()],
        };
        assert!(validate(environment).is_err(), "{path}");
    }
    assert!(validate(settings(MAX_PORT_COUNT + 1)).is_err());
    let tidy = validate(ProjectEnvironment {
        port_count: 0,
        copy_files: vec![" .env ".into(), "./.env".into(), String::new()],
    })
    .unwrap();
    assert_eq!(tidy.copy_files, [".env"]);
}
