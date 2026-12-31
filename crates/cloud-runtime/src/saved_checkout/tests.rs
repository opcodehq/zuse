use super::*;
use std::cell::Cell;

const URL: &str = "https://github.com/acme/app.git";

fn run(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "core.hooksPath=/dev/null", "-c", "user.name=Dev"])
        .args(["-c", "user.email=dev@example.invalid"])
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {args:?}: {stderr}");
    String::from_utf8(output.stdout).unwrap().trim_end().into()
}
pub(crate) fn put(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
/// A computer whose checkout was prepared from a repository on GitHub, which
/// here is a folder Git is told to use for that address.
pub(crate) struct Computer {
    pub github: PathBuf,
    pub data: PathBuf,
    pub checkout: PathBuf,
}
impl Computer {
    pub(crate) fn new(base: &Path, data: PathBuf, checkout: PathBuf) -> Self {
        let github = base.join("github");
        fs::create_dir_all(&github).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&checkout).unwrap();
        run(&github, &["init", "-q", "--initial-branch=main"]);
        for setting in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
            run(&github, &["config", setting, "true"]);
        }
        put(&github.join("same.txt"), "from GitHub\n".repeat(400));
        put(&github.join("src/same.rs"), "fn same() {}\n");
        put(&github.join("changed.txt"), "one\n");
        put(&github.join("staged.txt"), "one\n");
        put(&github.join("deleted.txt"), "one\n");
        put(&github.join(".gitignore"), "node_modules/\n.env\n*.bin\n");
        run(&github, &["add", "-A"]);
        run(&github, &["commit", "-qm", "Before"]);
        put(&github.join("same.txt"), "from GitHub again\n".repeat(400));
        run(&github, &["commit", "-qam", "Start"]);

        run(&checkout, &["init", "-q", "--initial-branch=main"]);
        run(&checkout, &["remote", "add", "origin", URL]);
        let instead = format!("url.file://{}.insteadOf", github.display());
        run(&checkout, &["config", &instead, URL]);
        let computer = Self {
            github,
            data,
            checkout,
        };
        computer.git("fetch -q --no-tags --depth=1 --filter=blob:none origin main");
        computer.git("checkout -q -b cloud/work FETCH_HEAD");
        computer.git("update-ref refs/remotes/origin/main HEAD");
        computer.git("update-ref refs/zuse/requested-source HEAD");
        let checkout = fs::canonicalize(&computer.checkout).unwrap();
        let journal = serde_json::json!({
            "version":1,"workspace":"workspace","incarnation":"storage","checkout":checkout,
            "plan":{"fetchRemote":true,"branch":"cloud/work","baseRef":"main","repositoryUrl":URL},
            "baseCommit":computer.git("rev-parse HEAD"),"ready":true
        });
        put(
            &computer.data.join("rust-repository-ready.json"),
            journal.to_string(),
        );
        computer
    }
    pub(crate) fn git(&self, args: &str) -> String {
        run(&self.checkout, &args.split(' ').collect::<Vec<_>>())
    }
    /// A day of work: commits, a stash, and staged, unstaged and new files.
    pub(crate) fn work(&self) {
        let file = |name: &str| self.checkout.join(name);
        put(&file("stashed.txt"), "stashed\n");
        self.git("add stashed.txt");
        self.git("stash push -q -m first");
        put(&file("changed.txt"), "stashed too\n");
        self.git("stash push -q -m second");
        put(&file("src/new.rs"), "fn committed() {}\n");
        self.git("add -A");
        self.git("commit -qm Mine");
        self.git("branch other HEAD~1");
        put(&file("staged.txt"), "staged\n");
        self.git("add staged.txt");
        put(&file("staged.txt"), "staged, then edited\n");
        put(&file("changed.txt"), "edited\n");
        fs::remove_file(file("deleted.txt")).unwrap();
        put(&file("notes/new file.txt"), "never added\n");
        std::os::unix::fs::symlink("same.txt", file("link")).unwrap();
        put(&file(".env"), "TOKEN=mine\n");
        put(&file("node_modules/pkg/index.js"), "packages\n");
        put(&file("large.dat"), vec![0; MAX_NEW_FILE as usize + 1]);
        put(&file("cache.bin"), vec![0; MAX_IGNORED_FILE as usize + 1]);
    }
    pub(crate) fn state(&self) -> String {
        [
            "status --porcelain --branch",
            "for-each-ref",
            "log --format=%H%s",
            "stash list",
            "stash show -p stash@{0}",
            "show --stat stash@{1}",
            "diff",
            "diff --cached",
        ]
        .map(|args| self.git(args))
        .join("\n--\n")
    }
}
fn computer(base: &Path) -> Computer {
    Computer::new(base, base.join("home/data"), base.join("home/checkout"))
}
pub(crate) fn fetch(folder: &Path, args: &[&str], input: &[u8]) -> Result<()> {
    let mut child = Command::new("git")
        .arg("--git-dir")
        .arg(folder)
        .args(["-c", "fetch.negotiationAlgorithm=noop"])
        .args(["fetch", "-q", "--no-tags", "--no-write-fetch-head"])
        .arg("--filter=blob:none")
        .args(args)
        .stdin(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(input)?;
    ensure!(child.wait()?.success(), "fetch failed");
    Ok(())
}
/// Moves what the backup holds to an empty checkout, as a restore does.
fn reopen(base: &Path, old: Computer, kept: &Kept) -> Computer {
    fn hold(kept: &Kept, from: &Path, to: &Path, relative: &Path) {
        for entry in fs::read_dir(from.join(relative)).unwrap() {
            let path = relative.join(entry.unwrap().file_name());
            if !kept.holds(&path) {
                continue;
            }
            if fs::symlink_metadata(from.join(&path)).unwrap().is_dir() {
                fs::create_dir(to.join(&path)).unwrap();
                hold(kept, from, to, &path);
            } else {
                copy(&from.join(&path), &to.join(&path)).unwrap();
            }
        }
    }
    let checkout = base.join("reopened");
    fs::create_dir(&checkout).unwrap();
    hold(kept, &old.checkout, &checkout, Path::new(""));
    Computer { checkout, ..old }
}

#[test]
fn a_reopened_checkout_is_as_it_was_without_what_github_or_a_tool_makes_again() {
    let temp = tempfile::tempdir().unwrap();
    let old = computer(temp.path());
    old.work();
    fs::remove_file(old.checkout.join("large.dat")).unwrap();
    let before = old.state();
    let index = fs::read(old.checkout.join(".git/index")).unwrap();
    let saved = directory(temp.path());
    let kept = leave_out(&old.data, &old.checkout, &saved).unwrap();
    assert!(index == fs::read(old.checkout.join(".git/index")).unwrap());
    assert_eq!(old.state(), before, "the checkout was only read");
    let mut held: Vec<_> = kept.files.iter().map(|p| p.to_str().unwrap()).collect();
    held.sort_unstable();
    assert_eq!(
        held,
        [
            ".env",
            "changed.txt",
            "link",
            "notes/new file.txt",
            "staged.txt"
        ]
    );
    assert!(!kept.holds(Path::new(".git")) && !kept.holds(Path::new("node_modules")));
    let unchanged = run(&old.github, &["rev-parse", "HEAD:same.txt"]);
    let git_dir = saved.join("git");
    let place = [OsStr::new("--git-dir"), git_dir.as_os_str()];
    assert!(
        git(&place, &["cat-file", "-e", &unchanged], None).is_err(),
        "GitHub's own files are not in the backup"
    );

    let new = reopen(temp.path(), old, &kept);
    assert!(pending(temp.path()));
    // The first attempt loses its connection halfway.
    let calls = Cell::new(0);
    let refused = put_back(&saved, &new.checkout, &|folder, args, input| {
        calls.set(calls.get() + 1);
        ensure!(calls.get() == 1, "connection lost");
        fetch(folder, args, input)
    });
    assert!(refused.is_err() && pending(temp.path()));
    assert!(!new.checkout.join(".git").exists());
    put_back(&saved, &new.checkout, &fetch).unwrap();
    assert!(!pending(temp.path()));
    assert_eq!(new.state(), before);
    let read = |name: &str| fs::read_to_string(new.checkout.join(name)).unwrap();
    assert_eq!(read("same.txt"), "from GitHub again\n".repeat(400));
    assert_eq!(read(".env"), "TOKEN=mine\n");
    assert_eq!(read("staged.txt"), "staged, then edited\n");
    assert!(!new.checkout.join("deleted.txt").exists());
    assert!(!new.checkout.join("node_modules").exists());
    assert!(!new.checkout.join("cache.bin").exists());
    // It is a working checkout: the stash and the other branch open.
    new.git("commit -qam More");
    new.git("switch -q other");
    new.git("stash pop -q");
    assert_eq!(read("changed.txt"), "stashed too\n");
}

/// Its branch can be deleted on GitHub once it is merged.
#[test]
fn pushed_work_is_kept_and_a_very_large_new_file_is_not() {
    let temp = tempfile::tempdir().unwrap();
    let old = computer(temp.path());
    old.work();
    old.git("update-ref refs/remotes/origin/cloud/work HEAD");
    let head = old.git("rev-parse HEAD");
    let saved = directory(temp.path());
    let kept = leave_out(&old.data, &old.checkout, &saved).unwrap();
    assert!(!kept.holds(Path::new("large.dat")));
    let new = reopen(temp.path(), old, &kept);
    put_back(&saved, &new.checkout, &fetch).unwrap();
    assert_eq!(new.git("rev-parse origin/cloud/work"), head);
    assert_eq!(new.git("show HEAD:src/new.rs"), "fn committed() {}");
}

#[test]
fn a_checkout_it_cannot_describe_is_backed_up_whole() {
    type Change = fn(&Computer);
    let cases: [(&str, Change); 7] = [
        ("saved_checkout_source_unknown", |c| {
            fs::remove_file(c.data.join("rust-repository-ready.json")).unwrap()
        }),
        ("saved_checkout_source_changed", |c| {
            c.git("remote set-url origin https://github.com/acme/other.git");
        }),
        ("saved_checkout_source_missing", |c| {
            c.git("update-ref -d refs/zuse/requested-source");
            c.git("update-ref -d refs/remotes/origin/main");
        }),
        ("saved_checkout_unusual", |c| {
            put(&c.checkout.join(".git/MERGE_HEAD"), "x")
        }),
        ("saved_checkout_unusual", |c| {
            c.git("worktree add -q ../side other");
        }),
        ("saved_checkout_unusual", |c| {
            let head = c.git("rev-parse HEAD");
            c.git(&format!(
                "update-index --add --cacheinfo 160000,{head},module"
            ));
        }),
        ("saved_checkout_not_a_checkout", |c| {
            fs::remove_dir_all(c.checkout.join(".git")).unwrap()
        }),
    ];
    for (code, change) in cases {
        let temp = tempfile::tempdir().unwrap();
        let old = computer(temp.path());
        old.work();
        change(&old);
        let refused = leave_out(&old.data, &old.checkout, &directory(temp.path()));
        assert_eq!(refused.unwrap_err().to_string(), code);
        assert!(!pending(temp.path()));
    }
}

/// Another repository inside the checkout, and a file a program writes.
#[test]
fn a_nested_repository_and_filtered_files_are_kept_whole() {
    let temp = tempfile::tempdir().unwrap();
    let old = computer(temp.path());
    put(&old.checkout.join("inner/file.txt"), "inner\n");
    run(&old.checkout.join("inner"), &["init", "-q"]);
    put(
        &old.checkout.join(".gitattributes"),
        "same.txt filter=secret\n",
    );
    let kept = leave_out(&old.data, &old.checkout, &directory(temp.path())).unwrap();
    assert!(kept.holds(Path::new("inner/.git/HEAD")));
    assert!(kept.holds(Path::new("inner/file.txt")));
    assert!(kept.holds(Path::new("same.txt")));
    assert!(!kept.holds(Path::new("src/same.rs")));
}

/// A folder the repository ignores can hold another project someone works on.
#[test]
fn an_ignored_checkout_is_kept_only_with_work_of_its_own() {
    let temp = tempfile::tempdir().unwrap();
    let old = computer(temp.path());
    let folder = old.checkout.join("node_modules");
    let github = old.github.to_str().unwrap();
    for name in ["clean", "edited", "committed", "stashed", "local"] {
        let inner = folder.join("deep").join(name);
        fs::create_dir_all(inner.parent().unwrap()).unwrap();
        run(
            temp.path(),
            &["clone", "-q", github, inner.to_str().unwrap()],
        );
        match name {
            "edited" => put(&inner.join("new.txt"), "x"),
            "committed" => {
                run(&inner, &["commit", "-q", "--allow-empty", "-m", "Mine"]);
            }
            "stashed" => {
                put(&inner.join("same.txt"), "x");
                run(&inner, &["stash", "push", "-q"]);
            }
            "local" => {
                run(&inner, &["remote", "remove", "origin"]);
            }
            _ => {}
        }
    }
    put(&folder.join("pkg/index.js"), "packages\n");
    let kept = leave_out(&old.data, &old.checkout, &directory(temp.path())).unwrap();
    for (name, stays) in [
        ("clean", false),
        ("edited", true),
        ("committed", true),
        ("stashed", true),
        ("local", true),
    ] {
        let inner = Path::new("node_modules/deep").join(name);
        assert_eq!(kept.holds(&inner.join(".git/HEAD")), stays, "{name}");
        assert_eq!(kept.holds(&inner.join("same.txt")), stays, "{name}");
    }
    assert!(!kept.holds(Path::new("node_modules/pkg")));
}
