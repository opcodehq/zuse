//! A hold kept by a helper program: it says so on its output once it has the
//! hold, and gives it up when its input closes. That happens when the hold is
//! dropped and also when this process dies.
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::Refused;

/// What a helper prints once it has the hold.
pub(crate) const HELD: &str = "held";
/// Starting PowerShell from a cold disk is the slowest of them.
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub(crate) struct Hold(Child);

impl Hold {
    pub(crate) fn start(command: &mut Command) -> Result<Self, Refused> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| Refused::Unavailable(error.to_string()))?;
        let output = child.stdout.take().expect("the output is piped");
        let mut errors = child.stderr.take().expect("the errors are piped");
        // From here on every way out ends the helper.
        let hold = Self(child);
        let (said, answer) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(output).read_line(&mut line);
            let _ = said.send(line.trim() == HELD);
        });
        match answer.recv_timeout(PATIENCE) {
            Ok(true) => Ok(hold),
            Ok(false) => {
                drop(hold);
                let mut why = String::new();
                let _ = errors.read_to_string(&mut why);
                Err(refusal(why.trim()))
            }
            Err(_) => Err(Refused::Unavailable("no answer in time".into())),
        }
    }

    pub(crate) fn active(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        // `wait` closes the input first, which is what ends a helper that
        // Windows runs for WSL.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn refusal(why: &str) -> Refused {
    let lower = why.to_lowercase();
    if ["denied", "authentication required", "not permitted"]
        .iter()
        .any(|part| lower.contains(part))
    {
        Refused::NotAllowed
    } else {
        Refused::Unavailable(why.to_owned())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn helper(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn a_helper_holds_until_dropped() {
        let mut hold = Hold::start(&mut helper("echo held; exec cat")).unwrap();
        assert!(hold.active());
        let process = format!("/proc/{}", hold.0.id());
        drop(hold);
        assert!(!std::path::Path::new(&process).exists());
    }

    #[test]
    fn a_helper_that_ended_no_longer_holds() {
        let mut hold = Hold::start(&mut helper("echo held")).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while hold.active() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_refusal_says_whether_the_system_offers_it_at_all() {
        let refused = |script: &str| Hold::start(&mut helper(script)).unwrap_err();
        assert_eq!(
            refused("echo 'Failed to inhibit: Access denied' >&2; exit 1"),
            Refused::NotAllowed
        );
        assert_eq!(
            refused("echo 'Failed to inhibit: Interactive authentication required.' >&2; exit 1"),
            Refused::NotAllowed
        );
        assert_eq!(
            refused("echo 'Failed to connect to bus' >&2; exit 1"),
            Refused::Unavailable("Failed to connect to bus".into())
        );
        assert!(matches!(
            Hold::start(&mut Command::new("/nowhere/no-such-helper")),
            Err(Refused::Unavailable(_))
        ));
    }
}
