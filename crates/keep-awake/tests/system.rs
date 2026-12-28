//! What the system's own tools say about a hold. A Linux computer that grants
//! none (no login session, no logind) says so instead.
use std::process::{Command, Stdio};
use zuse_keep_awake::{Hold, hold};

/// Set for the copy of this test program that holds and then dies.
const HOLDER: &str = "ZUSE_TEST_HOLDER";

/// Our entries in the system's list of what keeps it awake.
fn listed() -> usize {
    #[cfg(target_os = "macos")]
    let (tool, arguments) = ("pmset", ["-g", "assertions"]);
    #[cfg(target_os = "linux")]
    let (tool, arguments) = ("systemd-inhibit", ["--list", "--no-pager"]);
    #[cfg(windows)]
    let (tool, arguments) = ("powercfg", ["/requests", ""]);
    let arguments = arguments.iter().filter(|argument| !argument.is_empty());
    let out = Command::new(tool).args(arguments).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    println!("{text}");
    text.lines()
        .filter(|line| line.contains("Zuse") && line.contains("Agents are working"))
        .count()
}

/// Wait for the list to hold `count` of ours: the system ends a dead
/// process's holds a moment after it died.
fn lists(count: usize) -> bool {
    (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        listed() == count
    })
}

fn granted() -> Option<Hold> {
    match hold() {
        Ok(hold) => Some(hold),
        Err(refused) if cfg!(target_os = "linux") => {
            println!("not granted here: {refused:?}");
            None
        }
        Err(refused) => panic!("{refused:?}"),
    }
}

/// One test, because the system's list is one for the whole computer.
#[test]
fn the_system_lists_a_hold_until_it_is_dropped_or_its_process_dies() {
    if std::env::var_os(HOLDER).is_some() {
        let _hold = hold().unwrap();
        println!("holding");
        std::thread::sleep(std::time::Duration::from_secs(60));
        return;
    }
    let before = listed();
    let Some(mut held) = granted() else { return };
    assert!(held.active());
    assert_eq!(listed(), before + 1);
    drop(held);
    assert!(lists(before));

    let mut holder = Command::new(std::env::current_exe().unwrap())
        .arg("--nocapture")
        .env(HOLDER, "1")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    assert!(lists(before + 1));
    // Killed, so nothing of ours runs any more: the same as a crash.
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert!(lists(before));

    println!("on battery: {}", zuse_keep_awake::on_battery());
}
