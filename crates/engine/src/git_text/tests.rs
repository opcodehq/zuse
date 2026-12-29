use std::process::Command;

use super::*;

struct Repo(tempfile::TempDir);

impl Repo {
    fn new() -> Self {
        let repo = Self(tempfile::tempdir().unwrap());
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }
    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .current_dir(self.0.path())
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@localhost")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@localhost")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().into()
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    fn commit(&self, path: &str, text: &str, subject: &str) {
        self.write(path, text);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", subject]);
    }
    async fn read(&self, kind: GitTextKind) -> Result<serde_json::Value, String> {
        let brief = Brief::read(self.0.path(), &kind, "Write in French.")
            .await
            .map_err(|error| error.to_string())?;
        Ok(serde_json::from_str(&brief.input).unwrap())
    }
}

fn pull_request(base: &str) -> GitTextKind {
    GitTextKind::PullRequest {
        base: base.into(),
        base_repository: None,
    }
}

#[tokio::test]
async fn a_commit_message_is_about_the_staged_changes_only() {
    let repo = Repo::new();
    let error = repo.read(GitTextKind::CommitMessage).await.unwrap_err();
    assert_eq!(error, "Stage changes before writing a commit message.");

    // Works before the first commit, too.
    repo.write("a.rs", "fn first() {}\n");
    repo.git(&["add", "a.rs"]);
    let input = repo.read(GitTextKind::CommitMessage).await.unwrap();
    assert_eq!(input["files"], "a.rs +1 -0\n");
    assert_eq!(input["recentCommits"], "");
    repo.git(&["commit", "-qm", "feat(app): add the first thing"]);

    repo.write("a.rs", "fn staged() {}\n");
    repo.write(".env", "TOKEN=hunter2\n");
    repo.write("Cargo.lock", "version = 4\n");
    repo.write("api.ts", "export type A = 1\n");
    repo.write(".gitattributes", "api.ts linguist-generated\n");
    repo.git(&["add", "-A"]);
    repo.write("a.rs", "fn unstaged() {}\n");
    let input = repo.read(GitTextKind::CommitMessage).await.unwrap();
    let changes = input["changes"].as_str().unwrap();
    assert!(changes.contains("+fn staged() {}") && changes.contains("-fn first() {}"));
    let whole = input.to_string();
    for hidden in ["unstaged", "hunter2", "version = 4", "export type"] {
        assert!(!whole.contains(hidden), "{hidden}");
    }
    let files = input["files"].as_str().unwrap();
    assert!(
        files.contains(".env +1 -0 (private, not shown)\n"),
        "{files}"
    );
    assert!(files.contains("Cargo.lock +1 -0 (lockfile)\n"));
    assert!(files.contains("api.ts +1 -0 (generated)\n"));
    assert_eq!(input["recentCommits"], "feat(app): add the first thing");
    assert_eq!(input["yourInstructions"], "Write in French.");
}

#[tokio::test]
async fn a_file_that_became_a_folder_does_not_show_the_secrets_in_it() {
    let repo = Repo::new();
    repo.commit("config", "plain\n", "Start");
    std::fs::remove_file(repo.0.path().join("config")).unwrap();
    repo.write("config/.env", "TOKEN=hunter2\n");
    repo.git(&["add", "-A"]);
    let input = repo.read(GitTextKind::CommitMessage).await.unwrap();
    assert!(!input.to_string().contains("hunter2"));
    assert!(input["files"].as_str().unwrap().contains("config/.env"));

    // The same when the file with secrets was moved out of that folder.
    let repo = Repo::new();
    repo.commit("config/.env", "TOKEN=hunter2\n", "Start");
    std::fs::remove_dir_all(repo.0.path().join("config")).unwrap();
    repo.write("settings.txt", "TOKEN=hunter2\n");
    repo.write("config", "plain\n");
    repo.git(&["add", "-A"]);
    let input = repo.read(GitTextKind::CommitMessage).await.unwrap();
    assert!(!input.to_string().contains("hunter2"));
}

#[tokio::test]
async fn a_pull_request_is_about_the_branchs_own_commits() {
    let repo = Repo::new();
    repo.commit("a.rs", "one\n", "Start");
    repo.commit(
        ".github/PULL_REQUEST_TEMPLATE.md",
        "## What\n",
        "Add template",
    );
    repo.git(&["switch", "-qc", "feature"]);
    let error = repo.read(pull_request("")).await.unwrap_err();
    assert!(error.contains("no commits to describe"), "{error}");

    repo.commit("b.rs", "new\n", "Add b\n\nBecause a needs it.");
    // Neither what main did since, nor what isn't committed.
    repo.git(&["switch", "-q", "main"]);
    repo.commit("c.rs", "theirs\n", "Someone else's work");
    repo.git(&["switch", "-q", "feature"]);
    repo.write("a.rs", "uncommitted\n");
    repo.git(&["add", "-A"]);

    let input = repo.read(pull_request("main")).await.unwrap();
    assert_eq!(input["branch"], "feature");
    assert_eq!(input["commits"], "Add b\nBecause a needs it.");
    assert_eq!(input["files"], "b.rs +1 -0\n");
    assert_eq!(input["template"], "## What");
    assert!(!input["changes"].to_string().contains("uncommitted"));

    let error = repo.read(pull_request("nowhere")).await.unwrap_err();
    assert!(error.contains("base branch"), "{error}");
    let error = repo.read(pull_request("--output=x")).await.unwrap_err();
    assert!(error.contains("base branch"), "{error}");
}

#[tokio::test]
async fn the_base_is_read_from_the_remote_the_pull_request_goes_to() {
    let repo = Repo::new();
    repo.commit("a", "1\n", "One");
    let old = repo.git(&["rev-parse", "HEAD"]);
    repo.commit("a", "2\n", "Two");
    let new = repo.git(&["rev-parse", "HEAD"]);
    for (remote, url, at) in [
        ("origin", "https://github.com/fork/app.git", &old),
        ("upstream", "git@github.com:Sample/App.git", &new),
    ] {
        repo.git(&["remote", "add", remote, url]);
        repo.git(&["update-ref", &format!("refs/remotes/{remote}/main"), at]);
    }
    let root = repo.0.path();
    assert_eq!(
        base_ref(root, "main", Some("sample/app")).await.unwrap(),
        "refs/remotes/upstream/main"
    );
    assert_eq!(
        base_ref(root, "main", None).await.unwrap(),
        "refs/remotes/origin/main"
    );
    // A branch only the fork has isn't the parent repository's.
    repo.git(&["update-ref", "refs/remotes/origin/release", &old]);
    assert_eq!(base_ref(root, "release", Some("sample/app")).await, None);
    // The remote's own default branch, whatever it is called.
    repo.git(&["update-ref", "refs/remotes/origin/trunk", &old]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/trunk",
    ]);
    assert_eq!(
        base_ref(root, "", None).await.unwrap(),
        "refs/remotes/origin/HEAD"
    );
}

#[test]
fn a_title_is_one_line() {
    let text = tidy(GitText {
        title: "  Add b\nand more ".into(),
        body: "\r\nWhy\r\n".into(),
    });
    assert_eq!((text.title.as_str(), text.body.as_str()), ("Add b", "Why"));
    assert_eq!(text.commit_message(), "Add b\n\nWhy");
}
