//! Go requires every signal handler in the process to run on the alternate
//! signal stack: one that doesn't can land on a goroutine's small stack and
//! overwrite its neighbours, which later aborts the app from Go's GC.
#![cfg(unix)]

use std::{ptr, time::Duration};
use tokio::{process::Command, time::timeout};

fn action(signal: libc::c_int) -> libc::sigaction {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::sigaction(signal, ptr::null(), &mut action) };
    assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
    action
}

/// Tokio installs its `SIGCHLD` handler only once a child is dropped before it
/// has exited, so this goes through a dropped child rather than `signal()`.
#[tokio::test]
async fn a_dropped_child_installs_its_handler_on_the_alternate_stack() {
    drop(Command::new("sleep").arg("0.2").spawn().unwrap());

    let installed = timeout(Duration::from_secs(10), async {
        loop {
            let action = action(libc::SIGCHLD);
            if action.sa_sigaction != libc::SIG_DFL {
                return action;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("tokio never installed its SIGCHLD handler");

    assert_ne!(installed.sa_flags & libc::SA_ONSTACK, 0);
}
