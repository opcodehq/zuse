//! Linux asks logind, through its own command so that no D-Bus client is
//! needed. In WSL the computer that sleeps is Windows ([`crate::wsl`]).
use std::path::Path;
use std::process::Command;

pub(crate) use crate::child::Hold;
use crate::{NAME, REASON, Refused, child::HELD, wsl};

pub(crate) fn hold() -> Result<Hold, Refused> {
    if wsl::inside() {
        return wsl::hold();
    }
    // logind runs the inner command only once it granted the lock. `sleep`
    // alone lets the screen turn off, and a laptop's lid ignores it.
    Hold::start(
        Command::new("systemd-inhibit")
            .args(["--what=sleep", "--mode=block"])
            .arg(format!("--who={NAME}"))
            .arg(format!("--why={REASON}"))
            .args(["sh", "-c", &format!("echo {HELD}; exec cat")])
            .env("LC_ALL", "C"),
    )
}

pub(crate) fn on_battery() -> bool {
    supplies_say_battery(Path::new("/sys/class/power_supply"))
}

/// A system battery drains and no charger is connected. Batteries of mice
/// and headsets are listed there too, marked as a device's.
fn supplies_say_battery(root: &Path) -> bool {
    let Ok(supplies) = std::fs::read_dir(root) else {
        return false;
    };
    let mut draining = false;
    for supply in supplies.flatten() {
        let says = |name: &str| {
            std::fs::read_to_string(supply.path().join(name))
                .map(|text| text.trim().to_owned())
                .unwrap_or_default()
        };
        if says("type") == "Battery" {
            draining |= says("status") == "Discharging" && says("scope") != "Device";
        } else if says("online") == "1" {
            return false;
        }
    }
    draining
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supplies(list: &[(&str, &[(&str, &str)])]) -> bool {
        let root = std::env::temp_dir().join(format!(
            "zuse-supplies-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        for (supply, files) in list {
            std::fs::create_dir_all(root.join(supply)).unwrap();
            for (name, value) in *files {
                std::fs::write(root.join(supply).join(name), format!("{value}\n")).unwrap();
            }
        }
        let says = supplies_say_battery(&root);
        let _ = std::fs::remove_dir_all(root);
        says
    }

    #[test]
    fn only_a_draining_system_battery_without_a_charger_counts() {
        let battery: (&str, &[(&str, &str)]) =
            ("BAT0", &[("type", "Battery"), ("status", "Discharging")]);
        let full: (&str, &[(&str, &str)]) = ("BAT0", &[("type", "Battery"), ("status", "Full")]);
        let mouse: (&str, &[(&str, &str)]) = (
            "hidpp_battery_0",
            &[
                ("type", "Battery"),
                ("status", "Discharging"),
                ("scope", "Device"),
            ],
        );
        let charger: (&str, &[(&str, &str)]) = ("AC", &[("type", "Mains"), ("online", "1")]);
        let unplugged: (&str, &[(&str, &str)]) = ("AC", &[("type", "Mains"), ("online", "0")]);
        assert!(supplies(&[battery, unplugged]));
        assert!(supplies(&[battery]));
        assert!(!supplies(&[battery, charger]));
        assert!(!supplies(&[full, charger]));
        assert!(!supplies(&[mouse, unplugged]));
        assert!(!supplies(&[]));
    }
}
