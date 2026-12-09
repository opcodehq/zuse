use super::super::{Error, Result};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

/// Start a verified connector owned by the supplied cancellation token.
/// Cancel and await the returned task to retire its child and credential file.
pub async fn start_connector(
    root: &Path,
    token: &str,
    stop: CancellationToken,
) -> Result<tokio::task::JoinHandle<()>> {
    if token.is_empty() || token.len() > 16384 {
        return Err(Error::Invalid);
    }
    let binary = tokio::select! {biased;
        _ = stop.cancelled() => return Err(Error::Changed),
        result = super::install::ensure(root) => result?,
    };
    let token = token_file(&root.join("managed-access/previews"), token)?;
    Ok(tokio::spawn(run(|_| {}, binary, token, stop)))
}
fn backoff(failures: u32) -> Duration {
    Duration::from_secs((1u64 << failures.min(6)).min(60))
}
pub(super) fn token_file(directory: &Path, token: &str) -> Result<tempfile::NamedTempFile> {
    use std::io::Write;
    std::fs::create_dir_all(directory).map_err(|_| Error::Storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Error::Storage)?;
    }
    let mut file = tempfile::Builder::new()
        .prefix("connector-")
        .rand_bytes(12)
        .tempfile_in(directory)
        .map_err(|_| Error::Storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|_| Error::Storage)?;
    }
    file.write_all(token.as_bytes())
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| Error::Storage)?;
    Ok(file)
}
async fn terminate(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // This is an owned, unreaped Child, never a PID found by scanning processes.
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
    }
    #[cfg(not(unix))]
    let _ = child.start_kill();
    if tokio::time::timeout(Duration::from_secs(2), child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}
pub(super) async fn run(
    mut status: impl FnMut(bool),
    binary: PathBuf,
    token: tempfile::NamedTempFile,
    stop: CancellationToken,
) {
    let mut failures = 0;
    loop {
        if stop.is_cancelled() {
            break;
        }
        let started = Instant::now();
        let mut command = tokio::process::Command::new(&binary);
        #[cfg(target_os = "linux")]
        unsafe {
            let parent = libc::getpid();
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
                }
                Ok(())
            });
        }
        let spawn = command
            .env_remove("TUNNEL_TOKEN")
            .env_remove("TUNNEL_TOKEN_FILE")
            .args(["tunnel", "--no-autoupdate", "run", "--token-file"])
            .arg(token.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn();
        match spawn {
            Ok(mut child) => {
                status(true);
                tokio::select! {biased;
                    _=stop.cancelled()=>{terminate(&mut child).await;break;},
                    _=child.wait()=>{},
                }
            }
            Err(_) => {}
        }
        status(false);
        if started.elapsed() > Duration::from_secs(60) {
            failures = 0;
        }
        failures += 1;
        tokio::select! {biased;_=stop.cancelled()=>break,_=tokio::time::sleep(backoff(failures))=>{}}
    }
    status(false);
    // Drop removes this launch's credential file only after its child has exited.
    drop(token);
}
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        ffi::CString,
        io::Read,
        os::unix::{
            ffi::OsStrExt,
            fs::{OpenOptionsExt, PermissionsExt},
        },
    };

    fn events(binary: &Path) -> tokio::io::unix::AsyncFd<std::fs::File> {
        let path = binary.with_extension("events");
        let name = CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .unwrap();
        // SAFETY: The owned File keeps its descriptor open and stable until AsyncFd drops it.
        unsafe { tokio::io::unix::AsyncFd::register(file) }.unwrap()
    }

    async fn next_event(events: &tokio::io::unix::AsyncFd<std::fs::File>) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let mut ready = events.readable().await.unwrap();
                match ready.try_io(|fd| (&mut fd.get_ref()).read_exact(&mut [0u8; 1])) {
                    Ok(result) => return result.unwrap(),
                    Err(_) => continue,
                }
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn cancellation_reaps_child_and_removes_private_token() {
        let root = tempfile::tempdir().unwrap();
        let binary = root.path().join("fixture");
        let events = events(&binary);
        std::fs::write(
            &binary,
            "#!/bin/sh\ntrap '' TERM\nprintf '%s\\n' \"$@\" > \"$0.args\"\nprintf '%s' \"$$\" > \"$0.pid\"\nprintf r > \"$0.events\"\nexec /bin/sleep 300\n",
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let token = token_file(
            &root.path().join("managed-access/previews"),
            "private-fixture-secret",
        )
        .unwrap();
        let token_path = token.path().to_path_buf();
        assert_eq!(
            std::fs::metadata(&token_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let stop = CancellationToken::new();
        let task = tokio::spawn(run(|_| {}, binary.clone(), token, stop.clone()));
        next_event(&events).await;
        let arguments = std::fs::read_to_string(binary.with_extension("args")).unwrap();
        super::super::orphans::cleanup(root.path()).await.unwrap();
        assert!(token_path.exists());
        assert!(arguments.contains("--token-file\n"));
        assert!(!arguments.contains("private-fixture-secret"));
        assert_eq!(
            std::fs::read_to_string(&token_path).unwrap(),
            "private-fixture-secret"
        );
        let pid: i32 = std::fs::read_to_string(binary.with_extension("pid"))
            .unwrap()
            .parse()
            .unwrap();
        stop.cancel();
        tokio::time::timeout(Duration::from_secs(4), task)
            .await
            .unwrap()
            .unwrap();
        assert!(!token_path.exists());
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }

    #[tokio::test]
    async fn exited_child_restarts_and_cancellation_stops_it() {
        let root = tempfile::tempdir().unwrap();
        let binary = root.path().join("fixture");
        let events = events(&binary);
        std::fs::write(&binary, "#!/bin/sh\nprintf r > \"$0.events\"\nexit 1\n").unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let token = token_file(
            &root.path().join("managed-access/previews"),
            "private-fixture-secret",
        )
        .unwrap();
        let token_path = token.path().to_path_buf();
        let stop = CancellationToken::new();
        let task = tokio::spawn(run(|_| {}, binary.clone(), token, stop.clone()));
        next_event(&events).await;
        next_event(&events).await;
        stop.cancel();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert!(!token_path.exists());
    }

    #[tokio::test]
    async fn cancelled_start_does_not_install_or_create_credentials() {
        let root = tempfile::tempdir().unwrap();
        let stop = CancellationToken::new();
        stop.cancel();
        assert!(matches!(
            start_connector(root.path(), "secret", stop).await,
            Err(Error::Changed)
        ));
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
