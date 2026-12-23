//! An update the server gave the supervisor a standing order for
//! (`zuse_protocol::computer_control`).
//!
//! The runtime hands the order over before it swaps, and then only says how
//! far its own start got. Whether the previous version comes back is no
//! longer its decision: a start that failed cannot tell a bad version from a
//! server it could not reach or a kill, and used to restore for all of them.
//! Without an order, or beside an older supervisor, everything in
//! [`super::swap`] works as before.
use super::{Config, read_json, write_json};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    time::Duration,
};
use zuse_protocol::computer_control::{Command, CommandFrame, Reply, ReplyStatus};

/// Set by a supervisor that carries out orders.
const SUPERVISOR: &str = "ZUSE_SUPERVISOR_CONTROLLER_VERSION";
/// The swap waits this long for the supervisor's answer.
const ANSWER: Duration = Duration::from_millis(500);

pub fn supervisor_carries_out_orders() -> bool {
    std::env::var(SUPERVISOR).is_ok_and(|v| v.parse::<u32>().is_ok_and(|v| v >= 1))
}

/// How far a start got. The supervisor reads it from
/// `<data>/runtime-updates/proof.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    Started,
    /// It runs and the server cannot be reached.
    WaitingForServer,
    /// It opened its storage and its local socket.
    Proven,
}
pub fn write_stage(config: &Config, stage: Stage) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    // A swap keeps the process, so the executable is part of the answer.
    let own = if cfg!(target_os = "linux") {
        std::fs::metadata("/proc/self/exe")?
    } else {
        std::fs::metadata(&config.binary)?
    };
    write_json(
        &config.root().join("proof.json"),
        &json!({"pid":std::process::id(),"executable":format!("{}:{}",own.dev(),own.ino()),"stage":stage,"at":crate::now_ms()}),
    )
}

/// Whether the supervisor that runs now holds an unsettled order for `own`.
/// An order restored onto a computer with an older supervisor names another
/// one, and then the runtime looks after itself.
pub fn governs(config: &Config, own: &str) -> bool {
    let resident = read_json::<Value>(&config.data.join(".runtime-supervision/supervisor.json"));
    let order = read_json::<Value>(&config.root().join("order.json"));
    let (Some(resident), Some(order)) = (resident, order) else {
        return false;
    };
    order["outcome"] == "in-progress"
        && order["frame"]["command"]["to"] == own
        && order["supervisorNonce"].is_string()
        && order["supervisorNonce"] == resident["bootNonce"]
}

/// Gives the supervisor the order for the release `update_id` staged as
/// `sha256`, from `running`. `false`: it is about another swap, or was not
/// taken; the update then goes ahead as one without an order.
pub fn hand_over(
    data: &Path,
    frame: &CommandFrame,
    update_id: &str,
    sha256: &str,
    running: &str,
) -> bool {
    if frame.step_id != update_id
        || !matches!(&frame.command, Command::Swap { to, order } if to == sha256 && order.previous == running)
    {
        return false;
    }
    match deliver(data, frame) {
        Ok(reply) if matches!(reply.status, ReplyStatus::Accepted) => true,
        Ok(reply) => {
            tracing::warn!(code = ?reply.code, "runtime_update_order_refused");
            false
        }
        Err(error) => {
            tracing::warn!(%error, "runtime_update_order_not_delivered");
            false
        }
    }
}
fn deliver(data: &Path, frame: &CommandFrame) -> anyhow::Result<Reply> {
    let mut socket =
        std::os::unix::net::UnixStream::connect(data.join(".runtime-supervision/control.sock"))?;
    socket.set_read_timeout(Some(ANSWER))?;
    socket.set_write_timeout(Some(ANSWER))?;
    let mut line = serde_json::to_vec(&json!({"version":1,"action":"control","frame":frame}))?;
    line.push(b'\n');
    socket.write_all(&line)?;
    let mut answer = String::new();
    BufReader::new(socket.take(64 * 1024)).read_line(&mut answer)?;
    Ok(serde_json::from_str(&answer)?)
}
