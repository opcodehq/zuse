//! Inside WSL it is Windows that goes to sleep. Nothing asked of Linux stops
//! that, so a small PowerShell on the Windows side asks for us.
use base64::Engine as _;
use std::process::Command;

use crate::{
    Refused,
    child::{HELD, Hold},
};

/// ES_CONTINUOUS | ES_SYSTEM_REQUIRED, which Windows keeps for as long as the
/// thread that asked lives.
const KEEP_AWAKE: u32 = 0x8000_0001;
/// Where it usually is. The PATH need not name the Windows folders.
#[cfg(target_os = "linux")]
const POWERSHELL: &str = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe";

#[cfg(target_os = "linux")]
pub(crate) fn inside() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .is_ok_and(|release| release.to_lowercase().contains("microsoft"))
}

#[cfg(target_os = "linux")]
pub(crate) fn hold() -> Result<Hold, Refused> {
    let usual = std::path::Path::new(POWERSHELL);
    start(if usual.exists() {
        POWERSHELL
    } else {
        "powershell.exe"
    })
}

fn start(powershell: &str) -> Result<Hold, Refused> {
    let script = format!(
        "$kernel = Add-Type -PassThru -Namespace Zuse -Name Kernel -MemberDefinition \
         '[DllImport(\"kernel32.dll\")] public static extern uint SetThreadExecutionState(uint state);'; \
         if ($kernel::SetThreadExecutionState([uint32]{KEEP_AWAKE}) -eq 0) {{ exit 1 }}; \
         [Console]::Out.WriteLine('{HELD}'); \
         [void][Console]::In.ReadToEnd()"
    );
    // PowerShell takes the script as UTF-16 in base64, so no shell between
    // here and there reads its quotes.
    Hold::start(Command::new(powershell).args([
        "-NoProfile",
        "-NonInteractive",
        "-EncodedCommand",
        &encoded(&script),
    ]))
}

fn encoded(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The Windows side of it, on Windows itself.
#[cfg(all(windows, test))]
mod tests {
    #[test]
    fn windows_lists_the_hold_until_it_is_dropped() {
        let listed = || {
            let out = std::process::Command::new("powercfg")
                .arg("/requests")
                .output();
            String::from_utf8_lossy(&out.unwrap().stdout).contains("powershell.exe")
        };
        assert!(!listed());
        let mut hold = super::start("powershell.exe").unwrap();
        assert!(hold.active());
        assert!(listed());
        drop(hold);
        assert!(!listed());
    }
}
