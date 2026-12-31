//! What an archived chat's backup keeps of its checkout: the work GitHub
//! doesn't have. The rest comes from GitHub again when the chat is reopened.
//!
//! A checkout is mostly the repository itself, which a backup used to hold
//! once per chat. [`leave_out`] builds a Git folder with every local branch,
//! stash and staged change, but only the objects made on this computer, and
//! names the tracked files whose content is unchanged. [`put_back`] fetches
//! what is missing and writes those files, so the checkout is as it was.
//!
//! Folders the repository ignores (`node_modules`, build output), except other
//! checkouts with work of their own in them, and very large files that were
//! never added are not kept. A checkout this can't
//! describe, such as one in the middle of a merge, is refused with a code, and
//! the caller backs it up whole.
use crate::repository::{Source, ready_source};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeSet, HashSet},
    ffi::OsStr,
    fs,
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// The backup's folder for it. Software from before it refuses a backup with
/// a folder it doesn't know, instead of starting without the files.
pub const ROOT: &str = "saved-checkout";
const VERSION: &[u8] = b"1";
/// A file that was never added to Git, and one the repository ignores, such as
/// `.env`. Bigger ones are left out.
const MAX_NEW_FILE: u64 = 10 * 1024 * 1024;
const MAX_IGNORED_FILE: u64 = 1024 * 1024;
/// More starting points than any real chat has.
const MAX_COMMITS: usize = 256;

/// Where a restored backup waits for the runtime to put the rest back.
pub fn directory(home: &Path) -> PathBuf {
    home.join(".zuse-saved-checkout")
}
/// Whether the checkout still misses what the backup left out.
pub fn pending(home: &Path) -> bool {
    directory(home).join("version").is_file()
}

/// The part of a checkout its backup holds, besides the Git folder.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    files: HashSet<PathBuf>,
    /// The folders those files are in.
    parents: HashSet<PathBuf>,
    /// Other repositories inside this one, kept whole.
    whole: HashSet<PathBuf>,
}
impl Kept {
    fn add(&mut self, path: &Path) {
        for parent in path.ancestors().skip(1) {
            if !self.parents.insert(parent.to_owned()) {
                break;
            }
        }
        self.files.insert(path.to_owned());
    }
    pub(crate) fn holds(&self, relative: &Path) -> bool {
        relative.as_os_str().is_empty()
            || self.files.contains(relative)
            || self.parents.contains(relative)
            || relative.ancestors().any(|path| self.whole.contains(path))
    }
}

/// Git on this computer only: it never fetches, asks, runs hooks or writes to
/// the checkout it reads.
fn git(place: &[&OsStr], args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut child = Command::new("git")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(place)
        .args(args)
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let writer = child.stdin.take().zip(input).map(|(mut pipe, bytes)| {
        let bytes = bytes.to_vec();
        std::thread::spawn(move || pipe.write_all(&bytes))
    });
    let output = child.wait_with_output()?;
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    ensure!(output.status.success(), "saved_checkout_git_failed");
    Ok(output.stdout)
}
fn lines(bytes: Vec<u8>) -> Result<Vec<String>> {
    Ok(String::from_utf8(bytes)?
        .lines()
        .map(str::to_owned)
        .collect())
}
fn paths(bytes: &[u8]) -> impl Iterator<Item = &Path> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| Path::new(OsStr::from_bytes(path)))
}
/// `<tag> <mode> <object> <stage>\t<path>` of each tracked file.
fn tracked(bytes: &[u8]) -> Result<Vec<(char, String, String, char, &Path)>> {
    paths(bytes)
        .map(|entry| {
            let entry = entry.as_os_str().as_bytes();
            let tab = entry
                .iter()
                .position(|byte| *byte == b'\t')
                .context("saved_checkout_index_invalid")?;
            let mut fields = std::str::from_utf8(&entry[..tab])?.split(' ');
            let mut next = || fields.next().context("saved_checkout_index_invalid");
            let (tag, mode, object, stage) = (next()?, next()?, next()?, next()?);
            Ok((
                tag.chars().next().context("saved_checkout_index_invalid")?,
                mode.to_owned(),
                object.to_owned(),
                stage
                    .chars()
                    .next()
                    .context("saved_checkout_index_invalid")?,
                Path::new(OsStr::from_bytes(&entry[tab + 1..])),
            ))
        })
        .collect()
}
fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}
/// Other checkouts in an ignored folder with work their own remotes don't
/// have. A clean copy of a dependency is made again like the rest of it.
fn own_checkouts(folder: &Path) -> Result<Vec<PathBuf>> {
    let (mut found, mut folders) = (vec![], vec![folder.to_owned()]);
    while let Some(folder) = folders.pop() {
        if exists(&folder.join(".git")) {
            let place = [OsStr::new("-C"), folder.as_os_str()];
            let silent = |args: &[&str]| git(&place, args, None).is_ok_and(|out| out.is_empty());
            let clean = silent(&["status", "--porcelain"])
                && silent(&["for-each-ref", "refs/stash"])
                && silent(&[
                    "rev-list",
                    "-n1",
                    "HEAD",
                    "--branches",
                    "--not",
                    "--remotes",
                    "--tags",
                ]);
            if !clean {
                found.push(folder);
            }
            continue;
        }
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    Ok(found)
}
fn joined(items: impl IntoIterator<Item = impl AsRef<[u8]>>, end: u8) -> Vec<u8> {
    let mut bytes = vec![];
    for item in items {
        bytes.extend_from_slice(item.as_ref());
        bytes.push(end);
    }
    bytes
}

/// Writes to `saved` what the checkout at `checkout` holds that GitHub
/// doesn't, and answers which of its files the backup must keep. Never
/// changes the checkout. An error's text is a code: back it up whole.
pub(crate) fn leave_out(data: &Path, checkout: &Path, saved: &Path) -> Result<Kept> {
    let checkout = fs::canonicalize(checkout)?;
    let source = ready_source(data, &checkout).context("saved_checkout_source_unknown")?;
    let folder = checkout.join(".git");
    ensure!(
        fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_dir()),
        "saved_checkout_not_a_checkout"
    );
    // Work in progress and layouts whose state is more than branches, stash,
    // index and files.
    for name in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "worktrees",
        "modules",
        "lfs",
        "reftable",
        "info/sparse-checkout",
        "info/grafts",
        "objects/info/alternates",
    ] {
        ensure!(!exists(&folder.join(name)), "saved_checkout_unusual");
    }
    let place = [OsStr::new("-C"), checkout.as_os_str()];
    let read = |args: &[&str]| git(&place, args, None);
    let answer = |args: &[&str], input: Vec<u8>| git(&place, args, Some(&input));
    let origin = lines(read(&["config", "--get", "remote.origin.url"])?)?;
    ensure!(
        origin
            .first()
            .is_some_and(|url| same_repository(url, &source)),
        "saved_checkout_source_changed"
    );

    // Commits GitHub keeps: what this chat started from and what was fetched
    // of the main branch. A work branch can be deleted there, so its commits
    // are saved even when they were pushed.
    let known: BTreeSet<String> = [
        "refs/zuse/requested-source".to_owned(),
        "refs/remotes/origin/HEAD".into(),
        "refs/remotes/origin/main".into(),
        "refs/remotes/origin/master".into(),
        format!("refs/remotes/origin/{}", source.base_ref),
    ]
    .iter()
    .filter_map(|name| {
        let name = format!("{name}^{{commit}}");
        let found = read(&[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &name,
        ]);
        lines(found.ok()?).ok()?.pop()
    })
    .collect();
    ensure!(!known.is_empty(), "saved_checkout_source_missing");
    let refs = lines(read(&[
        "for-each-ref",
        "--format=%(objectname) %(objecttype) %(refname)",
    ])?)?;
    let refs = refs
        .iter()
        .map(|line| {
            let mut fields = line.splitn(3, ' ');
            Some((fields.next()?, fields.next()?, fields.next()?))
        })
        .collect::<Option<Vec<_>>>()
        .context("saved_checkout_refs_invalid")?;
    let elsewhere =
        |name: &str| name.starts_with("refs/remotes/") || name.starts_with("refs/tags/");
    let head = lines(read(&["rev-parse", "--verify", "HEAD^{commit}"])?)?
        .pop()
        .context("saved_checkout_unborn")?;
    let mut commits = BTreeSet::from([head]);
    let mut tips = commits.clone();
    for (object, kind, name) in &refs {
        if !elsewhere(name) {
            tips.insert((*object).to_owned());
            if *kind == "commit" {
                commits.insert((*object).to_owned());
            }
        }
    }
    if refs.iter().any(|(_, _, name)| *name == "refs/stash") {
        let stashes = lines(read(&["log", "-g", "--format=%H", "refs/stash", "--"])?)?;
        commits.extend(stashes.iter().cloned());
        tips.extend(stashes);
    }
    let not_known = known.iter().map(|commit| format!("^{commit}"));
    let from =
        |tips: &BTreeSet<String>| joined(tips.iter().cloned().chain(not_known.clone()), b'\n');
    let mut own = HashSet::new();
    let mut fetch = BTreeSet::new();
    for line in lines(answer(
        &["rev-list", "--boundary", "--stdin"],
        from(&commits),
    )?)? {
        match line.strip_prefix('-') {
            Some(boundary) => fetch.insert(boundary.to_owned()),
            None => own.insert(line),
        };
    }
    fetch.extend(commits.iter().filter(|c| !own.contains(*c)).cloned());
    ensure!(
        fetch.len() <= MAX_COMMITS,
        "saved_checkout_too_many_sources"
    );

    // Every object of those commits, and what is staged on top of them. One
    // printed with `?` was never here either; Git asks GitHub for it if needed.
    let mut objects: Vec<String> = lines(answer(
        &["rev-list", "--objects", "--missing=print", "--stdin"],
        from(&tips),
    )?)?
    .into_iter()
    .filter(|line| !line.starts_with('?'))
    .filter_map(|line| line.split(' ').next().map(str::to_owned))
    .collect();
    let staged = read(&[
        "diff-index",
        "--cached",
        "--raw",
        "--no-abbrev",
        "--no-renames",
        "--no-ext-diff",
        "-z",
        "HEAD",
        "--",
    ])?;
    objects.extend(
        staged
            .split(|byte| *byte == 0)
            .filter(|field| field.starts_with(b":"))
            .filter_map(|field| std::str::from_utf8(field).ok()?.split(' ').nth(3))
            .filter(|object| object.bytes().any(|byte| byte != b'0'))
            .map(str::to_owned),
    );

    // Files: an unchanged tracked one comes back from Git.
    let index = read(&["ls-files", "-z", "-v", "--stage"])?;
    let index = tracked(&index)?;
    ensure!(
        index
            .iter()
            .all(|(_, mode, _, stage, _)| *stage == '0' && mode != "160000"),
        "saved_checkout_unusual"
    );
    let changed = read(&["diff-files", "--name-only", "--no-ext-diff", "-z", "--"])?;
    let mut mine: HashSet<PathBuf> = paths(&changed).map(Path::to_owned).collect();
    let names = joined(index.iter().map(|entry| entry.4.as_os_str().as_bytes()), 0);
    let filters = answer(&["check-attr", "-z", "--stdin", "filter"], names)?;
    let filters: Vec<&[u8]> = filters.split(|byte| *byte == 0).collect();
    for filter in filters.chunks_exact(3) {
        // A program outside Git writes these files.
        if !matches!(filter[2], b"unspecified" | b"unset") {
            mine.insert(Path::new(OsStr::from_bytes(filter[0])).to_owned());
        }
    }
    let mut kept = Kept::default();
    let mut left = vec![];
    for (tag, _, _, _, path) in &index {
        // Any other tag tells Git not to look at the file.
        if *tag == 'H' && !mine.contains(*path) {
            left.push(path.as_os_str().as_bytes());
        } else if exists(&checkout.join(path)) {
            kept.add(path);
        }
    }
    let size = |path: &Path| fs::symlink_metadata(checkout.join(path)).map_or(0, |meta| meta.len());
    let new = read(&["ls-files", "-z", "--others", "--exclude-standard"])?;
    let ignored = read(&[
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
    ])?;
    let mut too_large = 0u32;
    for path in paths(&new) {
        if path.as_os_str().as_bytes().ends_with(b"/") {
            kept.add(path);
            kept.whole.insert(path.components().collect());
        } else if size(path) <= MAX_NEW_FILE {
            kept.add(path);
        } else {
            too_large += 1;
        }
    }
    for path in paths(&ignored) {
        if path.as_os_str().as_bytes().ends_with(b"/") {
            for inner in own_checkouts(&checkout.join(path))? {
                let inner = inner.strip_prefix(&checkout)?;
                kept.add(inner);
                kept.whole.insert(inner.to_owned());
            }
        } else if size(path) <= MAX_IGNORED_FILE {
            kept.add(path);
        }
    }

    // The Git folder, without what `put_back` fetches.
    if saved.exists() {
        fs::remove_dir_all(saved)?;
    }
    let to = saved.join("git");
    fs::create_dir_all(to.join("objects/pack"))?;
    fs::create_dir_all(to.join("refs"))?;
    for entry in fs::read_dir(&folder)? {
        let name = entry?.file_name();
        if matches!(
            name.to_str(),
            Some("HEAD" | "config" | "index" | "info" | "hooks")
        ) || name.as_bytes().starts_with(b"sharedindex.")
        {
            copy(&folder.join(&name), &to.join(&name))?;
        }
    }
    let stash_log = Path::new("logs/refs/stash");
    if folder.join(stash_log).is_file() {
        fs::create_dir_all(to.join("logs/refs"))?;
        fs::copy(folder.join(stash_log), to.join(stash_log))?;
    }
    if !objects.is_empty() {
        let pack = to.join("objects/pack/pack");
        let pack = pack.to_str().context("saved_checkout_path")?;
        answer(&["pack-objects", "--quiet", pack], joined(&objects, b'\n'))?;
    }
    // Where fetched history stops; commits of our own may stop there too.
    if let Ok(shallow) = fs::read_to_string(folder.join("shallow")) {
        let ours: Vec<&str> = shallow.lines().filter(|c| own.contains(*c)).collect();
        if !ours.is_empty() {
            fs::write(to.join("shallow"), joined(ours, b'\n'))?;
        }
    }
    // Kept apart until the commits they name are there.
    let present = |object: &str| own.contains(object) || fetch.contains(object);
    let refs = refs.iter().filter(|(object, _, name)| {
        *name != "refs/remotes/origin/HEAD" && (!elsewhere(name) || present(object))
    });
    fs::write(
        saved.join("packed-refs"),
        joined(
            refs.map(|(object, _, name)| format!("{object} {name}")),
            b'\n',
        ),
    )?;
    fs::write(saved.join("commits"), joined(&fetch, b'\n'))?;
    fs::write(saved.join("files"), joined(&left, 0))?;
    fs::write(saved.join("version"), VERSION)?;
    eprintln!(
        "recovery: keeping {} changed or new files and {} objects; {} files and the history come from GitHub again; {too_large} new files were too large to keep",
        kept.files.len(),
        objects.len(),
        left.len(),
    );
    Ok(kept)
}
fn same_repository(url: &str, source: &Source) -> bool {
    let bare = |url: &str| {
        url.trim_end_matches('/')
            .trim_end_matches(".git")
            .to_lowercase()
    };
    bare(url) == bare(&source.url)
}
fn copy(from: &Path, to: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if meta.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let name = entry?.file_name();
            copy(&from.join(&name), &to.join(&name))?;
        }
    } else if meta.is_file() {
        fs::copy(from, to)?;
    } else if meta.file_type().is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)?;
    }
    Ok(())
}

/// Runs one `git fetch` with the given Git folder, arguments and input,
/// signed in to GitHub.
pub(crate) type Fetch<'a> = dyn Fn(&Path, &[&str], &[u8]) -> Result<()> + 'a;

/// Fetches what a restored backup left out and writes the unchanged files. A
/// file already there is never overwritten. The Git folder moves into the
/// checkout last, so an interrupted or refused attempt starts over.
pub(crate) fn put_back(saved: &Path, checkout: &Path, fetch: &Fetch<'_>) -> Result<()> {
    ensure!(
        fs::read(saved.join("version"))? == VERSION,
        "saved_checkout_version_unknown"
    );
    let folder = saved.join("git");
    let place = checkout.join(".git");
    if !folder.exists() {
        // Only the clearing up was interrupted.
        ensure!(place.is_dir(), "saved_checkout_incomplete");
        return clear(saved);
    }
    ensure!(!exists(&place), "saved_checkout_destination_occupied");
    let mut work_tree = std::ffi::OsString::from("--work-tree=");
    work_tree.push(checkout);
    let mut git_dir = std::ffi::OsString::from("--git-dir=");
    git_dir.push(&folder);
    let place_args = [OsStr::new("-C"), checkout.as_os_str(), &git_dir, &work_tree];
    let run = |args: &[&str], input: &[u8]| git(&place_args, args, Some(input));
    // Asked for by name, an object that isn't here ends some versions of Git
    // (2.43, on our computers) once anything was fetched. So: what is here.
    let missing = |objects: Vec<String>| -> Result<Vec<String>> {
        let here = run(
            &[
                "cat-file",
                "--batch-all-objects",
                "--unordered",
                "--batch-check=%(objectname)",
            ],
            &[],
        )?;
        let here: HashSet<String> = lines(here)?.into_iter().collect();
        Ok(objects
            .into_iter()
            .filter(|object| !here.contains(object))
            .collect())
    };

    // Commits first, without the branches: Git offers GitHub what its
    // branches name, and those commits aren't here yet.
    let _ = fs::remove_file(folder.join("packed-refs"));
    let commits = missing(lines(fs::read(saved.join("commits"))?)?)?;
    if !commits.is_empty() {
        let mut args = vec!["--depth=1", "--", "origin"];
        args.extend(commits.iter().map(String::as_str));
        fetch(&folder, &args, &[])?;
    }
    fs::copy(saved.join("packed-refs"), folder.join("packed-refs"))?;

    let files = fs::read(saved.join("files"))?;
    let absent: Vec<&Path> = paths(&files)
        .filter(|path| !exists(&checkout.join(path)))
        .collect();
    // Also of files that changed, so a diff needs no connection.
    let index = run(&["ls-files", "-z", "-v", "--stage"], &[])?;
    let contents: BTreeSet<String> = tracked(&index)?.into_iter().map(|entry| entry.2).collect();
    let needed = missing(contents.into_iter().collect())?;
    if !needed.is_empty() {
        fetch(&folder, &["--stdin", "origin"], &joined(&needed, b'\n'))?;
    }
    // The files that say how others are written come first.
    let (rules, others): (Vec<&Path>, Vec<&Path>) = absent
        .into_iter()
        .partition(|path| path.file_name() == Some(OsStr::new(".gitattributes")));
    for batch in [rules, others] {
        let batch = joined(batch.iter().map(|path| path.as_os_str().as_bytes()), 0);
        run(&["checkout-index", "-q", "-u", "-z", "--stdin"], &batch)?;
    }
    if let Some(path) = paths(&files).find(|path| !exists(&checkout.join(path))) {
        tracing::warn!(path = %path.display(), "A saved checkout's file did not come back");
        bail!("saved_checkout_file_missing");
    }
    // Answers 1 when a file differs, which is what was saved.
    let _ = run(&["update-index", "-q", "--refresh"], &[]);
    ignore_leftovers(&folder)?;
    fs::File::open(&folder)?.sync_all()?;
    fs::rename(&folder, &place)?;
    fs::File::open(checkout)?.sync_all()?;
    clear(saved)
}
/// Installing a backup leaves its own folder in the checkout. It is not one of
/// the chat's changes, and `git add -A` must not take it.
pub(crate) fn ignore_leftovers(folder: &Path) -> Result<()> {
    const LINE: &str = "/.zuse-archive/";
    let path = folder.join("info/exclude");
    let mut text = match fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(error) => return Err(error.into()),
    };
    if text
        .split(|byte| *byte == b'\n')
        .any(|line| line == LINE.as_bytes())
    {
        return Ok(());
    }
    if text.last().is_some_and(|byte| *byte != b'\n') {
        text.push(b'\n');
    }
    text.extend_from_slice(LINE.as_bytes());
    text.push(b'\n');
    fs::create_dir_all(folder.join("info"))?;
    Ok(fs::write(path, text)?)
}
/// `version` goes last: while it is there, this has to finish.
fn clear(saved: &Path) -> Result<()> {
    for name in ["git", "packed-refs", "commits", "files", "version"] {
        let path = saved.join(name);
        if path.is_dir() {
            fs::remove_dir_all(path)?;
        } else if path.exists() {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
