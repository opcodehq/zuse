//! Observe only this user's listeners. HTTP probes run only after project
//! ownership has been established from the process's actual working directory
//! and commands performing authentication have been excluded.
#[cfg(target_os = "linux")]
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, Clone)]
pub struct Listener {
    pub pid: u32,
    pub parent: u32,
    pub cwd: PathBuf,
    pub args: Vec<String>,
    pub started_at: u64,
    pub address: SocketAddr,
    pub zuse_owned: bool,
}

pub(crate) fn belongs_to_root(cwd: &Path, root: &Path) -> bool {
    cwd.starts_with(root)
}

/// A login CLI may open an HTTP listener in the project's cwd, but that
/// listener is a browser callback, not a development server. Some (such as
/// Infisical) abort the login on an unsolicited HEAD, so exclude explicit
/// authentication commands before connecting at all. Match whole arguments,
/// not paths, URLs or source strings that happen to mention authentication.
pub(crate) fn is_authentication_command_args(args: &[String]) -> bool {
    args.iter()
        .skip(1)
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| {
            matches!(
                arg.as_str(),
                "login"
                    | "auth"
                    | "authenticate"
                    | "signin"
                    | "sign-in"
                    | "sso"
                    | "oauth"
                    | "oauth2"
            )
        })
}

impl Listener {
    pub fn belongs_to(&self, root: &Path) -> bool {
        belongs_to_root(&self.cwd, root)
    }

    pub(crate) fn is_authentication_command(&self) -> bool {
        is_authentication_command_args(&self.args)
    }
}

/// Reuses per-process cwd/cmdline metadata across scans so non-project OS
/// processes do not pay socket FD enumeration or repeated sysctl queries.
#[derive(Default)]
pub struct DiscoveryCache {
    #[cfg(target_os = "macos")]
    entries: std::collections::HashMap<u32, macos_proc::CachedProc>,
}

/// Preserve a useful framework label without advertising process arguments,
/// which may contain credentials. Rank frontends above generic HTTP services.
pub fn framework(args: &[String]) -> (&'static str, u8) {
    for (needle, name) in [
        ("vite", "Vite"),
        ("next", "Next.js"),
        ("astro", "Astro"),
        ("miniflare", "Miniflare"),
    ] {
        if args.iter().any(|arg| {
            let arg = arg.to_lowercase();
            Path::new(&arg).file_stem().and_then(|s| s.to_str()) == Some(needle)
                || arg.contains(&format!("/{needle}/"))
                || arg.starts_with(&format!("{needle}-server"))
        }) {
            return (name, if needle == "miniflare" { 80 } else { 100 });
        }
    }
    if args.first().is_some_and(|s| {
        Path::new(s)
            .file_name()
            .is_some_and(|n| n == "node" || n == "bun" || n == "deno")
    }) {
        ("Node HTTP server", 50)
    } else {
        ("HTTP server", 40)
    }
}

/// Port flags are operational settings, never part of a service identity.
pub fn command_identity(args: &[String]) -> String {
    let mut skip = false;
    let python_http = args.iter().any(|arg| arg == "http.server");
    args.iter()
        .filter_map(|arg| {
            if skip {
                skip = false;
                return None;
            }
            if matches!(arg.as_str(), "--port" | "-p" | "--inspect-port") {
                skip = true;
                return None;
            }
            if arg.starts_with("--port=")
                || arg.starts_with("PORT=")
                || arg.starts_with("--inspect-port=")
            {
                return None;
            }
            if python_http && arg.parse::<u16>().is_ok() {
                return None;
            }
            Some(arg.as_str())
        })
        .collect::<Vec<_>>()
        .join("\0")
}

pub async fn is_http(address: SocketAddr) -> bool {
    tokio::time::timeout(Duration::from_millis(800), async move {
        let mut socket = tokio::net::TcpStream::connect(address).await.ok()?;
        socket
            .write_all(
                format!(
                    "HEAD / HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\r\n",
                    address.port()
                )
                .as_bytes(),
            )
            .await
            .ok()?;
        let mut prefix = [0; 12];
        socket.read_exact(&mut prefix).await.ok()?;
        let version = &prefix[..9];
        let status = std::str::from_utf8(&prefix[9..])
            .ok()?
            .parse::<u16>()
            .ok()?;
        ((version == b"HTTP/1.1 " || version == b"HTTP/1.0 ") && (100..600).contains(&status))
            .then_some(())
    })
    .await
    .ok()
    .flatten()
    .is_some()
}

#[cfg(target_os = "linux")]
fn mark_descendants(listeners: &mut [Listener], parents: &HashMap<u32, u32>, owner: u32) {
    for listener in listeners {
        let mut pid = listener.pid;
        for _ in 0..128 {
            if pid == owner {
                listener.zuse_owned = true;
                break;
            }
            let Some(&parent) = parents.get(&pid) else {
                break;
            };
            if parent == pid || parent == 0 {
                break;
            }
            pid = parent;
        }
    }
}

/// Process start in ms since the epoch, derived the same way for the scanner
/// and for [`same_process`] so the two agree exactly.
#[cfg(target_os = "linux")]
fn linux_clock() -> (u64, u64) {
    let boot = std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|line| {
                line.strip_prefix("btime ")
                    .and_then(|v| v.parse::<u64>().ok())
            })
        })
        .unwrap_or(0);
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    (boot, ticks)
}
#[cfg(target_os = "linux")]
fn linux_started_at(stat_fields: &[&str], boot: u64, ticks: u64) -> u64 {
    boot * 1000
        + stat_fields
            .get(19)
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
            * 1000
            / ticks
}

/// Whether `pid` is still the process the scanner observed with `started_at`.
/// Cheap enough to run per proxied connection; a full [`listeners`] pass
/// walks every process (and spawns lsof/ps on macOS), which the proxy used
/// to do for every asset a remote page requested.
#[cfg(target_os = "linux")]
pub fn same_process(pid: u32, started_at: u64) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let Some((_, tail)) = stat.rsplit_once(") ") else {
        return false;
    };
    let fields: Vec<_> = tail.split_whitespace().collect();
    let (boot, ticks) = linux_clock();
    linux_started_at(&fields, boot, ticks) == started_at
}

#[cfg(target_os = "linux")]
pub fn listeners() -> Vec<Listener> {
    linux_listeners(None)
}

#[cfg(target_os = "linux")]
pub fn listeners_for_roots(roots: &[PathBuf], _cache: &mut DiscoveryCache) -> Vec<Listener> {
    if roots.is_empty() {
        return Vec::new();
    }
    linux_listeners(Some(roots))
}

#[cfg(target_os = "linux")]
fn linux_listeners(roots: Option<&[PathBuf]>) -> Vec<Listener> {
    use std::{fs, os::unix::fs::MetadataExt};
    let mut sockets = HashMap::new();
    for (file, ipv6) in [("/proc/net/tcp", false), ("/proc/net/tcp6", true)] {
        if let Ok(text) = fs::read_to_string(file) {
            for line in text.lines().skip(1) {
                let parts: Vec<_> = line.split_whitespace().collect();
                if parts.len() <= 9 || parts[3] != "0A" {
                    continue;
                }
                if let Some(address) = proc_address(parts[1], ipv6) {
                    sockets.insert(parts[9].to_string(), address);
                }
            }
        }
    }
    let (boot, ticks) = linux_clock();
    let uid = unsafe { libc::geteuid() };
    let mut result = Vec::new();
    let mut parents = HashMap::new();
    let Ok(processes) = fs::read_dir("/proc") else {
        return result;
    };
    for process in processes.flatten() {
        let Ok(pid) = process.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let path = process.path();
        if !fs::metadata(&path).is_ok_and(|m| m.uid() == uid) {
            continue;
        }
        let Ok(stat) = fs::read_to_string(path.join("stat")) else {
            continue;
        };
        let Some((_, tail)) = stat.rsplit_once(") ") else {
            continue;
        };
        let fields: Vec<_> = tail.split_whitespace().collect();
        let Some(parent) = fields.get(1).and_then(|v| v.parse().ok()) else {
            continue;
        };
        parents.insert(pid, parent);
        let Ok(cwd) = fs::read_link(path.join("cwd")) else {
            continue;
        };
        if let Some(roots) = roots
            && !roots.iter().any(|root| belongs_to_root(&cwd, root))
        {
            continue;
        }
        let started_at = linux_started_at(&fields, boot, ticks);
        let args = fs::read(path.join("cmdline"))
            .unwrap_or_default()
            .split(|b| *b == 0)
            .filter(|b| !b.is_empty())
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<Vec<_>>();
        if roots.is_some() && is_authentication_command_args(&args) {
            continue;
        }
        let Ok(fds) = fs::read_dir(path.join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(link) = fs::read_link(fd.path()) else {
                continue;
            };
            let link = link.to_string_lossy();
            let Some(inode) = link
                .strip_prefix("socket:[")
                .and_then(|s| s.strip_suffix(']'))
            else {
                continue;
            };
            if let Some(&address) = sockets.get(inode) {
                result.push(Listener {
                    pid,
                    parent,
                    cwd: cwd.clone(),
                    args: args.clone(),
                    started_at,
                    address,
                    zuse_owned: false,
                });
            }
        }
    }
    mark_descendants(&mut result, &parents, std::process::id());
    result.sort_by_key(|l| (l.address, l.pid));
    result.dedup_by_key(|l| (l.address, l.pid));
    result
}

#[cfg(target_os = "linux")]
fn proc_address(value: &str, ipv6: bool) -> Option<SocketAddr> {
    let (host, port) = value.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let ip = if ipv6 {
        if host.len() != 32 {
            return None;
        }
        let mut bytes = [0; 16];
        for (i, chunk) in host.as_bytes().chunks_exact(8).enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(
                &u32::from_str_radix(std::str::from_utf8(chunk).ok()?, 16)
                    .ok()?
                    .to_le_bytes(),
            );
        }
        IpAddr::V6(Ipv6Addr::from(bytes))
    } else {
        IpAddr::V4(Ipv4Addr::from(
            u32::from_str_radix(host, 16).ok()?.to_le_bytes(),
        ))
    };
    if !ip.is_loopback() && !ip.is_unspecified() {
        return None;
    }
    Some(SocketAddr::new(
        if ip.is_unspecified() {
            if ipv6 {
                Ipv6Addr::LOCALHOST.into()
            } else {
                Ipv4Addr::LOCALHOST.into()
            }
        } else {
            ip
        },
        port,
    ))
}

#[cfg(target_os = "macos")]
mod macos_proc {
    use std::collections::{HashMap, HashSet};
    use std::ffi::CStr;
    use std::mem::{MaybeUninit, size_of};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use super::Listener;

    const CWD_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

    pub(super) struct CachedProc {
        pub(super) started_at: u64,
        pub(super) cwd: Option<PathBuf>,
        pub(super) cwd_checked_at: Instant,
        pub(super) matched_root: bool,
        pub(super) args: Option<Vec<String>>,
    }

    // Stable Darwin <sys/proc_info.h> / <libproc.h> constants and ABI offsets.
    const PROC_UID_ONLY: u32 = 4;
    const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
    const SOCKINFO_TCP: i32 = 2;
    const TSI_S_LISTEN: i32 = 1;
    const INI_IPV4: u8 = 1;
    const INI_IPV6: u8 = 2;

    const SOCKET_FDINFO_SIZE: usize = 792;
    const OFF_PSI: usize = 24;
    const OFF_SOI_FAMILY: usize = OFF_PSI + 160;
    const OFF_SOI_KIND: usize = OFF_PSI + 232;
    const OFF_SOI_PROTO: usize = OFF_PSI + 240;
    const OFF_INSI_LPORT: usize = OFF_SOI_PROTO + 4;
    const OFF_INSI_VFLAG: usize = OFF_SOI_PROTO + 24;
    const OFF_INSI_LADDR: usize = OFF_SOI_PROTO + 48;
    const OFF_I46A_ADDR4: usize = OFF_INSI_LADDR + 12;
    const OFF_TCPSI_STATE: usize = OFF_SOI_PROTO + 80;

    fn read_i32_ne(buf: &[u8], offset: usize) -> i32 {
        i32::from_ne_bytes(buf[offset..offset + 4].try_into().unwrap())
    }

    pub(super) fn task_ppid_and_start_ms(pid: u32) -> Option<(u32, u64)> {
        let mut info = MaybeUninit::<libc::proc_taskallinfo>::zeroed();
        let expected = size_of::<libc::proc_taskallinfo>() as libc::c_int;
        let ret = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDTASKALLINFO,
                0,
                info.as_mut_ptr().cast(),
                expected,
            )
        };
        if ret < expected {
            return None;
        }
        let info = unsafe { info.assume_init() };
        let start_ms = info
            .pbsd
            .pbi_start_tvsec
            .saturating_mul(1_000)
            .saturating_add(info.pbsd.pbi_start_tvusec / 1_000);
        Some((info.pbsd.pbi_ppid, start_ms))
    }

    fn proc_cwd(pid: u32) -> Option<PathBuf> {
        let mut vpi = MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
        let expected = size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
        let ret = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDVNODEPATHINFO,
                0,
                vpi.as_mut_ptr().cast(),
                expected,
            )
        };
        if ret < expected {
            return None;
        }
        let vpi = unsafe { vpi.assume_init() };
        let raw_ptr = vpi.pvi_cdir.vip_path.as_ptr().cast::<libc::c_char>();
        let path = unsafe { CStr::from_ptr(raw_ptr) }.to_str().ok()?;
        if path.is_empty() {
            return None;
        }
        std::fs::canonicalize(path).ok()
    }

    fn proc_args(pid: u32) -> Vec<String> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
        let mut size: libc::size_t = 0;
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } != 0
            || size < size_of::<i32>()
        {
            return Vec::new();
        }
        let mut buf = vec![0u8; size.min(256 * 1024)];
        let mut actual = buf.len();
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                buf.as_mut_ptr().cast(),
                &mut actual,
                std::ptr::null_mut(),
                0,
            )
        } != 0
            || actual < size_of::<i32>()
        {
            return Vec::new();
        }
        buf.truncate(actual);
        let argc = read_i32_ne(&buf, 0).max(0) as usize;
        let mut pos = size_of::<i32>();
        // Skip exec_path (NUL-terminated) and trailing NUL padding before argv[0].
        while pos < buf.len() && buf[pos] != 0 {
            pos += 1;
        }
        while pos < buf.len() && buf[pos] == 0 {
            pos += 1;
        }
        let mut args = Vec::with_capacity(argc.min(64));
        for _ in 0..argc {
            if pos >= buf.len() {
                break;
            }
            let start = pos;
            while pos < buf.len() && buf[pos] != 0 {
                pos += 1;
            }
            args.push(String::from_utf8_lossy(&buf[start..pos]).into_owned());
            pos += 1;
        }
        args
    }

    fn user_pids(uid: u32) -> Vec<u32> {
        let needed = unsafe { libc::proc_listpids(PROC_UID_ONLY, uid, std::ptr::null_mut(), 0) };
        if needed <= 0 {
            return Vec::new();
        }
        let capacity = (needed as usize / size_of::<libc::c_int>()) + 64;
        let mut pids = vec![0i32; capacity];
        let bytes = unsafe {
            libc::proc_listpids(
                PROC_UID_ONLY,
                uid,
                pids.as_mut_ptr().cast(),
                (pids.len() * size_of::<libc::c_int>()) as libc::c_int,
            )
        };
        if bytes <= 0 {
            return Vec::new();
        }
        let count = (bytes as usize / size_of::<libc::c_int>()).min(pids.len());
        pids.truncate(count);
        pids.into_iter()
            .filter(|&p| p > 0)
            .map(|p| p as u32)
            .collect()
    }

    fn tcp_listen_addresses(pid: u32) -> Vec<SocketAddr> {
        let needed = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDLISTFDS,
                0,
                std::ptr::null_mut(),
                0,
            )
        };
        if needed <= 0 {
            return Vec::new();
        }
        let fd_size = size_of::<libc::proc_fdinfo>();
        let capacity = (needed as usize / fd_size) + 16;
        let mut fds = vec![
            libc::proc_fdinfo {
                proc_fd: 0,
                proc_fdtype: 0,
            };
            capacity
        ];
        let bytes = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast(),
                (fds.len() * fd_size) as libc::c_int,
            )
        };
        if bytes <= 0 {
            return Vec::new();
        }
        let count = (bytes as usize / fd_size).min(fds.len());
        let mut addresses = Vec::new();
        let mut sock_buf = [0u8; SOCKET_FDINFO_SIZE];

        for fd in &fds[..count] {
            if fd.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 {
                continue;
            }
            let ret = unsafe {
                libc::proc_pidfdinfo(
                    pid as libc::c_int,
                    fd.proc_fd,
                    PROC_PIDFDSOCKETINFO,
                    sock_buf.as_mut_ptr().cast(),
                    SOCKET_FDINFO_SIZE as libc::c_int,
                )
            };
            if ret < SOCKET_FDINFO_SIZE as libc::c_int {
                continue;
            }
            if read_i32_ne(&sock_buf, OFF_SOI_KIND) != SOCKINFO_TCP {
                continue;
            }
            if read_i32_ne(&sock_buf, OFF_TCPSI_STATE) != TSI_S_LISTEN {
                continue;
            }
            let family = read_i32_ne(&sock_buf, OFF_SOI_FAMILY);
            if family != libc::AF_INET && family != libc::AF_INET6 {
                continue;
            }
            let raw_port = read_i32_ne(&sock_buf, OFF_INSI_LPORT) as u16;
            let port = u16::from_be(raw_port);
            if port == 0 {
                continue;
            }
            let vflag = sock_buf[OFF_INSI_VFLAG];
            if (vflag & INI_IPV6) != 0 {
                let octets: [u8; 16] = sock_buf[OFF_INSI_LADDR..OFF_INSI_LADDR + 16]
                    .try_into()
                    .unwrap();
                let ip = Ipv6Addr::from(octets);
                if ip.is_unspecified() {
                    addresses.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
                    addresses.push(SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port));
                } else if ip.is_loopback() {
                    addresses.push(SocketAddr::new(IpAddr::V6(ip), port));
                } else if let Some(v4) = ip.to_ipv4_mapped() {
                    if v4.is_unspecified() {
                        addresses.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
                    } else if v4.is_loopback() {
                        addresses.push(SocketAddr::new(IpAddr::V4(v4), port));
                    }
                }
            } else if (vflag & INI_IPV4) != 0 {
                let octets: [u8; 4] = sock_buf[OFF_I46A_ADDR4..OFF_I46A_ADDR4 + 4]
                    .try_into()
                    .unwrap();
                let ip = Ipv4Addr::from(octets);
                if ip.is_unspecified() {
                    addresses.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
                    addresses.push(SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port));
                } else if ip.is_loopback() {
                    addresses.push(SocketAddr::new(IpAddr::V4(ip), port));
                }
            }
        }
        addresses
    }

    fn is_descendant_of(pid: u32, owner: u32, parents: &mut HashMap<u32, u32>) -> bool {
        let mut cur = pid;
        for _ in 0..128 {
            if cur == owner {
                return true;
            }
            let parent = if let Some(&cached) = parents.get(&cur) {
                cached
            } else {
                let resolved = task_ppid_and_start_ms(cur).map_or(0, |(ppid, _)| ppid);
                parents.insert(cur, resolved);
                resolved
            };
            if parent == cur || parent == 0 {
                return false;
            }
            cur = parent;
        }
        false
    }

    pub(super) fn listeners_for_roots(
        roots: &[PathBuf],
        cache: &mut HashMap<u32, CachedProc>,
        skip_owner: bool,
    ) -> Vec<Listener> {
        if roots.is_empty() {
            cache.clear();
            return Vec::new();
        }
        let uid = unsafe { libc::geteuid() };
        let owner = std::process::id();
        let pids = user_pids(uid);
        let live: HashSet<u32> = pids.iter().copied().collect();
        cache.retain(|pid, _| live.contains(pid));

        let now = Instant::now();
        let mut parents = HashMap::new();
        let mut result = Vec::new();

        for pid in pids {
            if skip_owner && pid == owner {
                continue;
            }
            let Some((parent, started_at)) = task_ppid_and_start_ms(pid) else {
                cache.remove(&pid);
                continue;
            };
            parents.insert(pid, parent);

            let entry = match cache.get_mut(&pid) {
                Some(existing) if existing.started_at == started_at => {
                    if existing.matched_root
                        || now.duration_since(existing.cwd_checked_at) >= CWD_REFRESH_INTERVAL
                    {
                        existing.cwd = proc_cwd(pid);
                        existing.cwd_checked_at = now;
                    }
                    existing
                }
                _ => {
                    cache.insert(
                        pid,
                        CachedProc {
                            started_at,
                            cwd: proc_cwd(pid),
                            cwd_checked_at: now,
                            matched_root: false,
                            args: None,
                        },
                    );
                    cache.get_mut(&pid).expect("inserted")
                }
            };

            let matches = entry
                .cwd
                .as_ref()
                .is_some_and(|cwd| roots.iter().any(|root| super::belongs_to_root(cwd, root)));
            entry.matched_root = matches;
            if !matches {
                continue;
            }

            let Some(cwd) = entry.cwd.clone() else {
                continue;
            };
            let args = entry.args.get_or_insert_with(|| proc_args(pid)).clone();
            if super::is_authentication_command_args(&args) {
                continue;
            }

            let addresses = tcp_listen_addresses(pid);
            if addresses.is_empty() {
                continue;
            }
            let zuse_owned = is_descendant_of(pid, owner, &mut parents);
            for address in addresses {
                result.push(Listener {
                    pid,
                    parent,
                    cwd: cwd.clone(),
                    args: args.clone(),
                    started_at,
                    address,
                    zuse_owned,
                });
            }
        }
        result
    }

    pub(super) fn listeners() -> Vec<Listener> {
        let uid = unsafe { libc::geteuid() };
        let owner = std::process::id();
        let mut parents = HashMap::new();
        let mut result = Vec::new();

        for pid in user_pids(uid) {
            let addresses = tcp_listen_addresses(pid);
            if addresses.is_empty() {
                continue;
            }
            let Some((parent, started_at)) = task_ppid_and_start_ms(pid) else {
                continue;
            };
            parents.insert(pid, parent);
            let Some(cwd) = proc_cwd(pid) else {
                continue;
            };
            let args = proc_args(pid);
            let zuse_owned = is_descendant_of(pid, owner, &mut parents);
            for address in addresses {
                result.push(Listener {
                    pid,
                    parent,
                    cwd: cwd.clone(),
                    args: args.clone(),
                    started_at,
                    address,
                    zuse_owned,
                });
            }
        }
        result
    }
}

/// Verify process identity via `proc_pidinfo(PROC_PIDTASKALLINFO)` without
/// spawning `/bin/ps` on every proxied request.
#[cfg(target_os = "macos")]
pub fn same_process(pid: u32, started_at: u64) -> bool {
    macos_proc::task_ppid_and_start_ms(pid).is_some_and(|(_, start)| start == started_at)
}

#[cfg(target_os = "macos")]
pub fn listeners() -> Vec<Listener> {
    macos_proc::listeners()
}

#[cfg(target_os = "macos")]
pub fn listeners_for_roots(roots: &[PathBuf], cache: &mut DiscoveryCache) -> Vec<Listener> {
    macos_proc::listeners_for_roots(roots, &mut cache.entries, true)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn listeners() -> Vec<Listener> {
    Vec::new()
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn listeners_for_roots(_roots: &[PathBuf], _cache: &mut DiscoveryCache) -> Vec<Listener> {
    Vec::new()
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn same_process(_pid: u32, _started_at: u64) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authentication_commands_are_not_preview_candidates() {
        let listener = |args: &[&str]| Listener {
            pid: 1,
            parent: 0,
            cwd: "/project".into(),
            args: args.iter().map(|arg| (*arg).into()).collect(),
            started_at: 1,
            address: "127.0.0.1:3000".parse().unwrap(),
            zuse_owned: true,
        };
        for args in [
            vec!["/usr/bin/infisical", "login"],
            vec![
                "infisical",
                "--silent",
                "login",
                "--domain",
                "https://app.infisical.com",
            ],
            vec!["gh", "auth", "login"],
            vec!["aws", "sso", "login"],
            vec!["gcloud", "auth", "application-default", "login"],
            vec!["codex", "login"],
            vec!["node", "/tools/firebase.js", "login"],
            vec!["cli", "authenticate"],
            vec!["cli", "signin"],
            vec!["cli", "sign-in"],
            vec!["cli", "oauth"],
            vec!["cli", "oauth2"],
        ] {
            assert!(listener(&args).is_authentication_command(), "{args:?}");
        }
        for args in [
            vec![],
            vec!["node", "/project/auth/server.js"],
            vec!["node", "/project/login.js"],
            vec!["node", "/project/node_modules/vite/bin/vite.js"],
            vec!["next", "dev"],
            vec!["python3", "-m", "http.server", "3000"],
            vec!["python3", "-c", "import auth; auth.serve()"],
            vec!["server", "--auth", "--login-url=https://example.com/login"],
            vec!["infisical", "run", "--", "node", "server.js", "login"],
        ] {
            assert!(!listener(&args).is_authentication_command(), "{args:?}");
        }
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn accepts_only_loopback_reachable_listeners() {
        assert_eq!(
            proc_address("0100007F:1435", false).unwrap(),
            "127.0.0.1:5173".parse::<SocketAddr>().unwrap()
        );
        assert_eq!(
            proc_address("00000000000000000000000001000000:1435", true).unwrap(),
            "[::1]:5173".parse::<SocketAddr>().unwrap()
        );
        assert!(proc_address("0101A8C0:1435", false).is_none());
        assert!(proc_address("malformed:00", true).is_none());
    }

    #[test]
    fn belongs_to_root_matches_project_descendants_only() {
        let root = Path::new("/Users/dev/project");
        assert!(belongs_to_root(root, root));
        assert!(belongs_to_root(
            Path::new("/Users/dev/project/apps/web"),
            root
        ));
        assert!(!belongs_to_root(Path::new("/Users/dev/project-two"), root));
        assert!(!belongs_to_root(Path::new("/Users/dev"), root));
    }

    #[test]
    fn empty_roots_clears_discovery_cache_and_skips_listeners() {
        let mut cache = DiscoveryCache::default();
        #[cfg(target_os = "macos")]
        cache.entries.insert(
            999_999,
            macos_proc::CachedProc {
                started_at: 1,
                cwd: Some(PathBuf::from("/tmp")),
                cwd_checked_at: std::time::Instant::now(),
                matched_root: false,
                args: None,
            },
        );
        assert!(listeners_for_roots(&[], &mut cache).is_empty());
        #[cfg(target_os = "macos")]
        assert!(cache.entries.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_libproc_discovers_loopback_listener_and_same_process() {
        let sock = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = sock.local_addr().expect("local addr");
        let my_pid = std::process::id();
        let my_cwd = std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap();

        let started = std::time::Instant::now();
        let found = listeners();
        let elapsed = started.elapsed();

        let matched = found
            .iter()
            .find(|l| l.pid == my_pid && l.address == addr)
            .unwrap_or_else(|| {
                panic!(
                    "expected to discover our own listener {addr} (pid {my_pid}); found {} listeners",
                    found.len()
                )
            });
        assert_eq!(matched.cwd, my_cwd);
        assert!(matched.zuse_owned);
        assert!(!matched.args.is_empty());
        assert!(matched.started_at > 0);
        assert!(same_process(my_pid, matched.started_at));
        assert!(!same_process(my_pid, matched.started_at.wrapping_add(1)));
        assert!(
            elapsed < Duration::from_secs(2),
            "libproc scan should be fast, took {elapsed:?}"
        );

        let mut cache = DiscoveryCache::default();
        cache.entries.insert(
            u32::MAX - 1,
            macos_proc::CachedProc {
                started_at: 1,
                cwd: Some(my_cwd.clone()),
                cwd_checked_at: std::time::Instant::now(),
                matched_root: true,
                args: None,
            },
        );
        let root_found =
            macos_proc::listeners_for_roots(&[my_cwd.clone()], &mut cache.entries, false);
        assert!(
            root_found
                .iter()
                .any(|l| l.pid == my_pid && l.address == addr),
            "filtered root scan should discover matching listener"
        );
        assert!(!cache.entries.contains_key(&(u32::MAX - 1)));
        assert!(
            listeners_for_roots(&[PathBuf::from("/nonexistent-zuse-root")], &mut cache).is_empty()
        );
        drop(sock);
    }
}
