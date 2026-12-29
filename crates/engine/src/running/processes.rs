//! The processes Zuse started, with what they use. Read only when somebody
//! asks: nothing here runs on its own.
use std::collections::HashMap;
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::EngineError;

/// Two askers at once share one reading.
const FRESH: Duration = Duration::from_secs(1);
/// An earlier reading older than this says nothing about now.
const STALE: Duration = Duration::from_secs(30);
/// Between the two readings the first answer needs.
const FIRST: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Process {
    pub pid: u32,
    pub parent: u32,
    /// Seconds since the epoch. With `pid` it names one process for good.
    pub started: u64,
    pub name: String,
    pub args: Vec<String>,
    /// Processor time used since it started.
    pub cpu_ms: u64,
    /// Percent of one processor since the reading before.
    pub cpu: f32,
    pub memory: u64,
}

#[derive(Clone)]
pub(super) struct Reading {
    at: Instant,
    /// Zuse's own process and everything below it.
    pub processes: Vec<Process>,
    pub memory_total: u64,
}

fn unreadable(error: impl std::fmt::Display) -> EngineError {
    EngineError::Other(format!(
        "Could not read what runs on this computer: {error}"
    ))
}

/// `root` and everything below it, parents first.
pub(super) fn below<T>(root: u32, all: &[T], ids: impl Fn(&T) -> (u32, u32)) -> Vec<&T> {
    let mut children: HashMap<u32, Vec<&T>> = HashMap::new();
    let mut found = Vec::new();
    for process in all {
        let (pid, parent) = ids(process);
        if pid == root {
            found.push(process);
        } else {
            children.entry(parent).or_default().push(process);
        }
    }
    let mut next = 0;
    while let Some(process) = found.get(next) {
        found.extend(children.remove(&ids(process).0).unwrap_or_default());
        next += 1;
    }
    found
}

fn read(root: u32) -> Result<Reading, EngineError> {
    let mut system = System::new().map_err(unreadable)?;
    system.refresh_memory();
    let usage = ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .without_tasks();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, usage);
    let all: Vec<_> = system
        .processes()
        .values()
        .map(|process| {
            let parent = process.parent().map_or(0, Pid::as_u32);
            (process.pid().as_u32(), parent)
        })
        .collect();
    let ours: Vec<Pid> = below(root, &all, |ids| *ids)
        .into_iter()
        .map(|(pid, _)| Pid::from_u32(*pid))
        .collect();
    // Command lines are read for our own processes only.
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&ours),
        false,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::OnlyIfNotSet)
            .without_tasks(),
    );
    let processes = ours
        .iter()
        .filter_map(|pid| system.process(*pid))
        .map(|process| Process {
            pid: process.pid().as_u32(),
            parent: process.parent().map_or(0, Pid::as_u32),
            started: process.start_time(),
            name: process.name().to_string_lossy().into_owned(),
            args: process
                .cmd()
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect(),
            cpu_ms: process.accumulated_cpu_time(),
            cpu: 0.0,
            memory: process.memory(),
        })
        .collect();
    Ok(Reading {
        at: Instant::now(),
        processes,
        memory_total: system.total_memory(),
    })
}

/// Fill in what `now` used since `before`.
fn compare(before: &Reading, now: &mut Reading) {
    let earlier: HashMap<_, _> = before
        .processes
        .iter()
        .map(|process| ((process.pid, process.started), process.cpu_ms))
        .collect();
    let elapsed = now.at.duration_since(before.at).as_millis().max(1) as f32;
    for process in &mut now.processes {
        // A process that was not there before did all its work since then.
        let before = earlier.get(&(process.pid, process.started)).unwrap_or(&0);
        process.cpu = process.cpu_ms.saturating_sub(*before) as f32 / elapsed * 100.0;
    }
}

/// What runs below this process, and what each used since the last call.
pub(super) async fn now() -> Result<Reading, EngineError> {
    /// There is one list of processes, whichever part of Zuse asks.
    static LAST: tokio::sync::Mutex<Option<Reading>> = tokio::sync::Mutex::const_new(None);
    let read = async || {
        let root = std::process::id();
        tokio::task::spawn_blocking(move || read(root))
            .await
            .map_err(unreadable)?
    };
    let mut last = LAST.lock().await;
    if let Some(reading) = last.as_ref().filter(|r| r.at.elapsed() < FRESH) {
        return Ok(reading.clone());
    }
    let before = match last.take().filter(|r| r.at.elapsed() < STALE) {
        Some(reading) => reading,
        None => {
            let first = read().await?;
            tokio::time::sleep(FIRST).await;
            first
        }
    };
    let mut now = read().await?;
    compare(&before, &mut now);
    *last = Some(now.clone());
    Ok(now)
}

/// End the process `pid` started at `started` and everything it started: ask
/// first, then force what is still there after `grace`. False when it was
/// already gone.
pub(super) async fn end(pid: u32, started: u64, grace: Duration) -> Result<bool, EngineError> {
    tokio::task::spawn_blocking(move || {
        let mut system = System::new().map_err(unreadable)?;
        let kind = ProcessRefreshKind::nothing().without_tasks();
        system.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        if system
            .process(Pid::from_u32(pid))
            .is_none_or(|process| process.start_time() != started)
        {
            return Ok(false);
        }
        let all: Vec<_> = system
            .processes()
            .values()
            .map(|process| {
                let parent = process.parent().map_or(0, Pid::as_u32);
                (process.pid().as_u32(), parent, process.start_time())
            })
            .collect();
        let doomed: Vec<_> = below(pid, &all, |(pid, parent, _)| (*pid, *parent))
            .into_iter()
            .map(|(pid, _, started)| (Pid::from_u32(*pid), *started))
            .collect();
        for (pid, _) in &doomed {
            if let Some(process) = system.process(*pid)
                && process.kill_with(sysinfo::Signal::Term).is_none()
            {
                // Windows has no polite way to ask.
                process.kill();
            }
        }
        let pids: Vec<_> = doomed.iter().map(|(pid, _)| *pid).collect();
        let deadline = Instant::now() + grace;
        loop {
            system.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), true, kind);
            let left: Vec<_> = doomed
                .iter()
                .filter_map(|(pid, started)| {
                    system.process(*pid).filter(|process| {
                        process.start_time() == *started
                            && process.status() != sysinfo::ProcessStatus::Zombie
                    })
                })
                .collect();
            if left.is_empty() {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                for process in left {
                    process.kill();
                }
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    })
    .await
    .map_err(unreadable)?
}
