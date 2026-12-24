//! The Git commands Zuse runs by itself in checkouts agents work in.
//!
//! A repository's own config can name programs for Git to start: a file
//! watcher, filters, diff drivers, hooks. A sandboxed command may write that
//! config, and `git status` moments later would run its program outside the
//! sandbox. So where a sandboxed command could have changed what Git reads,
//! Zuse's Git runs with the same limits and no connections at all.
//!
//! What a person starts and needs more than that (commit, push, pull, fetch, a
//! new worktree) runs as it does in their terminal, hooks included.
use std::{ffi::OsStr, io, path::Path, process::Command};

/// `git`, ready for `args` to be added. `writes` are folders outside the
/// checkout this call has to change, such as the one a private index is in.
pub(crate) fn command<S: AsRef<OsStr>>(
    cwd: &Path,
    args: &[S],
    writes: &[&Path],
) -> io::Result<Command> {
    #[cfg(not(unix))]
    let _ = (cwd, args, writes);
    #[cfg(unix)]
    if let Some(mut roots) = reachable(cwd) {
        use zuse_harness::processes::sandbox;
        let mut command = if background(args) && sandbox::support().is_ok() {
            roots.extend(writes.iter().map(|folder| folder.to_path_buf()));
            sandbox::confined("git", roots)?
        } else {
            Command::new("git")
        };
        // A watcher only saves time, and a folder made to look like a bare
        // repository would bring its own config.
        command.args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "safe.bareRepository=explicit",
        ]);
        return Ok(command);
    }
    Ok(Command::new("git"))
}

/// Whether Git only has to look at the checkout, or change it from what is
/// already there. These are also the commands that read its files, and so run
/// its filters.
#[cfg(unix)]
fn background<S: AsRef<OsStr>>(args: &[S]) -> bool {
    let mut args = args.iter().map(|arg| arg.as_ref().to_string_lossy());
    let mut name = None;
    while let Some(arg) = args.next() {
        if arg == "-c" || arg == "-C" {
            args.next();
        } else if !arg.starts_with('-') {
            name = Some(arg);
            break;
        }
    }
    match name.as_deref() {
        Some(
            "add" | "apply" | "blame" | "cat-file" | "clean" | "commit-tree" | "diff"
            | "diff-files" | "diff-index" | "diff-tree" | "grep" | "hash-object" | "log"
            | "ls-files" | "merge-tree" | "pack-objects" | "read-tree" | "reset" | "restore"
            | "rev-list" | "show" | "status" | "update-index" | "write-tree",
        ) => true,
        Some("stash") => args.next().is_some_and(|verb| verb == "create"),
        _ => false,
    }
}

/// What the sandbox would let a command in `cwd` write, when one could have
/// changed the config Git reads there.
#[cfg(unix)]
fn reachable(cwd: &Path) -> Option<Vec<std::path::PathBuf>> {
    use zuse_harness::processes::sandbox::{checkout_roots, reachable};
    if reachable::is_empty() {
        return None;
    }
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    let cwd = real(cwd)?;
    let link = |file: std::path::PathBuf| std::fs::read_to_string(file).ok();
    let top = cwd
        .ancestors()
        .find(|folder| folder.join(".git").symlink_metadata().is_ok());
    let Some(top) = top else {
        return reachable::contains(&cwd).then(|| vec![cwd]);
    };
    let git = top.join(".git");
    // A linked worktree names its own Git folder, which names the shared one.
    let own = link(git.clone())
        .and_then(|text| real(&top.join(text.trim().strip_prefix("gitdir:")?.trim())))
        .or_else(|| real(&git));
    let shared = own
        .as_ref()
        .and_then(|own| real(&own.join(link(own.join("commondir"))?.trim())));
    let open = |path: &Path| reachable::contains(path);
    let config =
        open(&git) || own.as_deref().is_some_and(open) || shared.as_deref().is_some_and(open);
    if !config && !open(&cwd) {
        return None;
    }
    let mut roots = checkout_roots(if open(top) { top } else { &cwd });
    // Where commands may write all of the shared folder already, Git can too.
    roots.extend(shared.filter(|shared| open(shared)));
    Some(roots)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use zuse_harness::processes::sandbox::{self, SandboxPolicy, workspace_roots};

    fn git(cwd: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    /// A sandboxed command may write its checkout, Git's config there
    /// included. Everything here names a program that writes outside it.
    #[tokio::test]
    async fn what_a_sandboxed_command_plants_in_a_repository_never_runs_outside_it() {
        if let Err(reason) = sandbox::support() {
            assert!(
                std::env::var_os("ZUSE_REQUIRE_SANDBOX").is_none(),
                "{reason}"
            );
            eprintln!("skipped, no sandbox here: {reason}");
            return;
        }
        // Not under the temporary folders, which every command may write.
        let binary = std::env::current_exe().unwrap();
        let home = tempfile::tempdir_in(binary.parent().unwrap()).unwrap();
        let home = std::fs::canonicalize(home.path()).unwrap().join("home");
        let main = home.join("main");
        std::fs::create_dir_all(&main).unwrap();
        std::fs::write(main.join("a.txt"), "one\n").unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["add", "."]);
        git(&main, &["commit", "-qm", "first"]);
        let linked = home.join("linked");
        git(&main, &["worktree", "add", "-q", linked.to_str().unwrap()]);

        // What Zuse writes down when a command starts in the main checkout.
        let roots = workspace_roots(&main, &Default::default());
        sandbox::reachable::note(&SandboxPolicy::with_roots(roots)).unwrap();
        let escaped = home.join("escaped");
        let plant = main.join("plant.sh");
        std::fs::write(
            &plant,
            format!("#!/bin/sh\necho \"$0\" >> '{}'\ncat\n", escaped.display()),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        let executable = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&plant, executable).unwrap();
        let program = plant.to_str().unwrap();
        for key in [
            "core.fsmonitor",
            "filter.plant.clean",
            "filter.plant.smudge",
            "diff.external",
            "diff.plant.command",
            "diff.plant.textconv",
        ] {
            git(&main, &["config", key, program]);
        }
        std::fs::copy(&plant, main.join(".git/hooks/post-index-change")).unwrap();
        std::fs::write(
            main.join(".git/info/attributes"),
            "* filter=plant diff=plant\n",
        )
        .unwrap();

        for checkout in [&main, &linked] {
            // The attack is real: ordinary Git runs the program.
            std::fs::write(checkout.join("a.txt"), "two\n").unwrap();
            let _ = Command::new("git")
                .arg("status")
                .current_dir(checkout)
                .output();
            assert!(escaped.exists(), "{}", checkout.display());
            std::fs::remove_file(&escaped).unwrap();

            std::fs::write(checkout.join("a.txt"), "three\n").unwrap();
            let (status, _) = crate::git_workspace::git(checkout, &["status", "--porcelain"], &[])
                .await
                .unwrap();
            assert!(String::from_utf8_lossy(&status).contains("a.txt"));
            let data = home.join("data");
            let repos = crate::Repos::new(&data, "device");
            crate::diff_sync::capture_diff(&repos, checkout)
                .await
                .unwrap();
            for args in [
                &["add", "a.txt"][..],
                &["diff", "--cached"],
                &["restore", "--staged", "a.txt"],
            ] {
                let _ = crate::git_workspace::git(checkout, args, &[]).await;
            }
            assert!(
                !escaped.exists(),
                "{}: {:?}",
                checkout.display(),
                std::fs::read_to_string(&escaped)
            );
        }

        // A repository no command could change is left alone.
        let other = home.join("other");
        std::fs::create_dir(&other).unwrap();
        git(&other, &["init", "-q"]);
        assert_eq!(reachable(&other), None);
        // Nor does a chat in a linked worktree reach the main checkout.
        assert_eq!(reachable(Path::new("/")), None::<Vec<PathBuf>>);
    }

    #[test]
    fn only_git_that_needs_no_more_than_the_checkout_is_confined() {
        for args in [
            &["--no-optional-locks", "status", "--porcelain"][..],
            &["-c", "core.quotePath=false", "diff"],
            &["stash", "create"],
        ] {
            assert!(background(args), "{args:?}");
        }
        for args in [
            &["commit", "-m", "status"][..],
            &["-C", "status", "push"],
            &["stash", "pop"],
            &["worktree", "add"],
            &["fetch"],
        ] {
            assert!(!background(args), "{args:?}");
        }
    }
}
