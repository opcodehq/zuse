//! Native OS-level execution sandboxing for supervised commands:
//! - Linux: kernel Landlock LSM (ABI v1+, applied in `pre_exec` with no external binaries)
//! - macOS: Seatbelt (`/usr/bin/sandbox-exec -p <profile>`)
use serde::{Deserialize, Serialize};
use std::{io, path::PathBuf};
use tokio::process::Command;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxMode {
    #[default]
    Off,
    /// Allow writes only inside configured writable roots (plus temp dirs); read-only elsewhere.
    WorkspaceWrite,
    /// Disallow filesystem writes everywhere (except `/dev/null`, `/dev/tty`).
    ReadOnly,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxPolicy {
    #[serde(default)]
    pub mode: SandboxMode,
    #[serde(default)]
    pub writable_roots: Vec<PathBuf>,
    #[serde(default)]
    pub allow_network: bool,
}

impl SandboxPolicy {
    pub fn workspace_write(root: PathBuf) -> Self {
        Self {
            mode: SandboxMode::WorkspaceWrite,
            writable_roots: vec![root],
            allow_network: false,
        }
    }
    pub fn read_only() -> Self {
        Self {
            mode: SandboxMode::ReadOnly,
            writable_roots: vec![],
            allow_network: false,
        }
    }
    pub fn is_enabled(&self) -> bool {
        self.mode != SandboxMode::Off
    }
}

/// Build the `tokio::process::Command` for `file` + `args`, applying OS-level
/// sandboxing when `policy.mode != SandboxMode::Off`.
pub(crate) fn build_command(
    file: PathBuf,
    args: Vec<String>,
    policy: &SandboxPolicy,
) -> io::Result<Command> {
    if !policy.is_enabled() {
        let mut cmd = Command::new(file);
        cmd.args(args);
        return Ok(cmd);
    }

    #[cfg(target_os = "macos")]
    {
        let profile = macos::seatbelt_profile(policy);
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.arg("-p").arg(profile).arg("--").arg(file).args(args);
        Ok(cmd)
    }

    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new(file);
        cmd.args(args);
        let policy = policy.clone();
        // SAFETY: `apply_landlock` performs only async-signal-safe syscalls
        // (`prctl`, `open`, `syscall`, `close`) on pre-collected CStrings.
        let prepared = linux::PreparedLandlock::prepare(&policy)?;
        unsafe {
            cmd.pre_exec(move || prepared.apply());
        }
        Ok(cmd)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (file, args);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "OS sandboxing is only supported on Linux and macOS",
        ))
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;

    fn escape_sb(path: &std::path::Path) -> String {
        path.to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    }

    pub(super) fn seatbelt_profile(policy: &SandboxPolicy) -> String {
        let mut profile = String::from(
            "(version 1)\n\
             (allow default)\n\
             (deny file-write*)\n\
             (allow file-write* (literal \"/dev/null\") (literal \"/dev/tty\") (literal \"/dev/zero\"))\n",
        );
        if policy.mode == SandboxMode::WorkspaceWrite {
            let mut roots = policy.writable_roots.clone();
            for extra in ["/tmp", "/private/tmp", "/private/var/folders"] {
                roots.push(PathBuf::from(extra));
            }
            for root in roots {
                let canonical = std::fs::canonicalize(&root).unwrap_or(root);
                profile.push_str(&format!(
                    "(allow file-write* (subpath \"{}\"))\n",
                    escape_sb(&canonical)
                ));
            }
        }
        if !policy.allow_network {
            profile.push_str(
                "(deny network-outbound)\n\
                 (allow network-outbound (local ip))\n\
                 (allow network-outbound (remote unix-socket))\n",
            );
        }
        profile
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1 << 0;
    const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;

    // Landlock ABI v1 filesystem rights
    const FS_EXECUTE: u64 = 1 << 0;
    const FS_WRITE_FILE: u64 = 1 << 1;
    const FS_READ_FILE: u64 = 1 << 2;
    const FS_READ_DIR: u64 = 1 << 3;
    const FS_REMOVE_DIR: u64 = 1 << 4;
    const FS_REMOVE_FILE: u64 = 1 << 5;
    const FS_MAKE_CHAR: u64 = 1 << 6;
    const FS_MAKE_DIR: u64 = 1 << 7;
    const FS_MAKE_REG: u64 = 1 << 8;
    const FS_MAKE_SOCK: u64 = 1 << 9;
    const FS_MAKE_FIFO: u64 = 1 << 10;
    const FS_MAKE_BLOCK: u64 = 1 << 11;
    const FS_MAKE_SYM: u64 = 1 << 12;

    const FS_READ_ONLY: u64 = FS_EXECUTE | FS_READ_FILE | FS_READ_DIR;
    const FS_WRITE_FILE_ONLY: u64 = FS_READ_FILE | FS_WRITE_FILE;
    const FS_ALL_V1: u64 = FS_EXECUTE
        | FS_WRITE_FILE
        | FS_READ_FILE
        | FS_READ_DIR
        | FS_REMOVE_DIR
        | FS_REMOVE_FILE
        | FS_MAKE_CHAR
        | FS_MAKE_DIR
        | FS_MAKE_REG
        | FS_MAKE_SOCK
        | FS_MAKE_FIFO
        | FS_MAKE_BLOCK
        | FS_MAKE_SYM;

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
    }

    #[repr(C, packed)]
    struct PathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    pub(super) struct PreparedLandlock {
        read_roots: Vec<CString>,
        write_dirs: Vec<CString>,
        write_files: Vec<CString>,
    }

    fn to_cstring(path: &std::path::Path) -> Option<CString> {
        CString::new(path.as_os_str().as_bytes()).ok()
    }

    impl PreparedLandlock {
        pub(super) fn prepare(policy: &SandboxPolicy) -> io::Result<Self> {
            // Probe kernel Landlock availability before spawning so failures are
            // reported clearly.
            let abi = unsafe {
                libc::syscall(
                    libc::SYS_landlock_create_ruleset,
                    std::ptr::null::<RulesetAttr>(),
                    0usize,
                    LANDLOCK_CREATE_RULESET_VERSION,
                )
            };
            if abi < 1 {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Linux Landlock LSM is unavailable on this kernel",
                ));
            }

            let read_roots = vec![CString::new("/").unwrap()];
            let mut write_dirs = Vec::new();
            let mut write_files = Vec::new();

            for dev in ["/dev/null", "/dev/tty", "/dev/zero"] {
                let p = std::path::Path::new(dev);
                if p.exists()
                    && let Some(c) = to_cstring(p)
                {
                    write_files.push(c);
                }
            }

            if policy.mode == SandboxMode::WorkspaceWrite {
                for root in &policy.writable_roots {
                    let resolved = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
                    if resolved.exists()
                        && let Some(c) = to_cstring(&resolved)
                    {
                        write_dirs.push(c);
                    }
                }
                for extra in ["/tmp", "/var/tmp"] {
                    let p = std::path::Path::new(extra);
                    if p.exists()
                        && let Some(c) = to_cstring(p)
                    {
                        write_dirs.push(c);
                    }
                }
            }

            Ok(Self {
                read_roots,
                write_dirs,
                write_files,
            })
        }

        pub(super) fn apply(&self) -> io::Result<()> {
            let attr = RulesetAttr {
                handled_access_fs: FS_ALL_V1,
            };
            let ruleset_fd = unsafe {
                libc::syscall(
                    libc::SYS_landlock_create_ruleset,
                    &attr as *const RulesetAttr,
                    std::mem::size_of::<RulesetAttr>(),
                    0u32,
                )
            } as i32;
            if ruleset_fd < 0 {
                return Err(io::Error::last_os_error());
            }

            let add_rule = |path: &CString, access: u64| -> io::Result<()> {
                let fd = unsafe { libc::open(path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
                if fd < 0 {
                    // Skip missing optional paths (e.g., /dev/tty without a controlling terminal).
                    let err = io::Error::last_os_error();
                    if err.kind() == io::ErrorKind::NotFound {
                        return Ok(());
                    }
                    return Err(err);
                }
                let rule = PathBeneathAttr {
                    allowed_access: access,
                    parent_fd: fd,
                };
                let res = unsafe {
                    libc::syscall(
                        libc::SYS_landlock_add_rule,
                        ruleset_fd,
                        LANDLOCK_RULE_PATH_BENEATH,
                        &rule as *const PathBeneathAttr,
                        0u32,
                    )
                };
                let err = io::Error::last_os_error();
                unsafe {
                    libc::close(fd);
                }
                if res < 0 { Err(err) } else { Ok(()) }
            };

            let result = (|| {
                for root in &self.read_roots {
                    add_rule(root, FS_READ_ONLY)?;
                }
                for dir in &self.write_dirs {
                    add_rule(dir, FS_ALL_V1)?;
                }
                for file in &self.write_files {
                    add_rule(file, FS_WRITE_FILE_ONLY)?;
                }
                if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } < 0 {
                    return Err(io::Error::last_os_error());
                }
                if unsafe { libc::syscall(libc::SYS_landlock_restrict_self, ruleset_fd, 0u32) } < 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            })();

            unsafe {
                libc::close(ruleset_fd);
            }
            result
        }
    }
}
