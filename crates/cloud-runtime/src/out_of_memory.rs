//! Keeps the runtime alive when an agent's work runs the computer out of
//! memory. A large build used to make the kernel kill the runtime itself, and
//! the turn was lost until the server's quiet-awake backstop slept the
//! computer. (The supervisor now relaunches a killed runtime, but the turn in
//! flight still ends; agent work also runs in its own systemd scopes, see
//! `zuse_providers::process::scope`.)
//!
//! Everything the runtime starts (agent CLIs, terminals, previews and the
//! builds they run) is marked as the kernel's first choice instead. Raising a
//! process's own-user score needs no privilege, and children inherit it, so
//! after one sweep new descendants are already marked when they start.
use std::time::Duration;

/// `oom_score_adj` for the runtime's workload (-1000..=1000; the runtime
/// keeps 0).
pub const WORKLOAD_SCORE: i32 = 800;
const SWEEP_EVERY: Duration = Duration::from_secs(2);

/// Marks the runtime's descendants every couple of seconds. Never returns.
pub async fn maintain() {
    loop {
        let _ = tokio::task::spawn_blocking(sweep).await;
        tokio::time::sleep(SWEEP_EVERY).await;
    }
}

/// Marks every descendant of this process that is not already marked.
/// Returns how many were newly marked.
#[cfg(target_os = "linux")]
pub fn sweep() -> usize {
    use std::collections::HashMap;
    let root = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return 0;
    };
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        if let Some(parent) = parent_of(&stat) {
            children.entry(parent).or_default().push(pid);
        }
    }
    let mut marked = 0;
    let mut pending = children.remove(&root).unwrap_or_default();
    while let Some(pid) = pending.pop() {
        pending.extend(children.remove(&pid).unwrap_or_default());
        let path = format!("/proc/{pid}/oom_score_adj");
        let current = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok());
        // Only raise: a process that asked to be killed even sooner keeps it.
        if current.is_some_and(|score| score < WORKLOAD_SCORE)
            && std::fs::write(&path, WORKLOAD_SCORE.to_string()).is_ok()
        {
            marked += 1;
        }
    }
    marked
}

#[cfg(not(target_os = "linux"))]
pub fn sweep() -> usize {
    0
}

/// The parent pid from a `/proc/<pid>/stat` line. The command name sits in
/// parentheses and may itself contain spaces or parentheses, so parse after
/// the last `)`: `<state> <ppid> ...`.
fn parent_of(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_is_read_after_the_command_name() {
        assert_eq!(parent_of("42 (cargo) S 7 42 42 0"), Some(7));
        assert_eq!(parent_of("42 (a) b (c)) R 9 1 1"), Some(9));
        assert_eq!(parent_of("garbage"), None);
    }

    /// A build the runtime started is chosen by the out-of-memory killer
    /// before the runtime: its score is raised, the runtime's is not.
    #[cfg(target_os = "linux")]
    #[test]
    fn started_work_is_marked_ahead_of_the_runtime() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let own = std::fs::read_to_string("/proc/self/oom_score_adj").unwrap();
        sweep();
        let score = std::fs::read_to_string(format!("/proc/{}/oom_score_adj", child.id())).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(score.trim(), WORKLOAD_SCORE.to_string());
        assert_eq!(
            std::fs::read_to_string("/proc/self/oom_score_adj").unwrap(),
            own
        );
    }
}
