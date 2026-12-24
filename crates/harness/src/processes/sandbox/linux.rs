//! Landlock decides which files a command may change. A seccomp filter
//! decides what it may connect to: Landlock alone cannot tell this computer
//! from the internet, and only newer kernels let it restrict the network.
//!
//! Connections are not judged inside the filter, which cannot read an address.
//! The filter hands each one to the supervisor, which copies the address, and
//! then makes an allowed connection itself on a duplicate of the command's own
//! socket. The command never gets to swap the address after it was checked.
use super::{Refused, SandboxPolicy, Unavailable, report::SERVICE};
use std::{
    ffi::CString,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{ffi::OsStrExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};
use tokio::process::Command;

const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;
const FS_EXECUTE: u64 = 1;
const FS_WRITE_FILE: u64 = 1 << 1;
const FS_READ_FILE: u64 = 1 << 2;
const FS_READ_DIR: u64 = 1 << 3;
/// Removing and creating every kind of entry (`REMOVE_DIR` to `MAKE_SYM`).
const FS_ENTRIES: u64 = 0x1ff0;
/// Moving a file between folders. Always refused before version 2.
const FS_REFER: u64 = 1 << 13;
const FS_TRUNCATE: u64 = 1 << 14;
const FS_READ: u64 = FS_EXECUTE | FS_READ_FILE | FS_READ_DIR;

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
}
#[repr(C, packed)]
struct PathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

/// The kernel's Landlock version, or 0 when it has none.
fn landlock_version() -> i64 {
    unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<RulesetAttr>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    }
    .max(0)
}

/// Everything the child needs, collected before the fork: between fork and
/// exec it may only make system calls.
struct Rules {
    handled: u64,
    paths: Vec<(CString, u64)>,
    filter: Vec<libc::sock_filter>,
    listener: Option<RawFd>,
}

/// Restrict `command` when it is spawned.
pub(super) fn restrict(
    command: &mut Command,
    policy: &SandboxPolicy,
) -> io::Result<Option<Monitor>> {
    let (rules, monitor) = rules(policy)?;
    // SAFETY: `apply` only makes async-signal-safe system calls on data that
    // was allocated above.
    unsafe {
        command.pre_exec(move || rules.apply());
    }
    Ok(monitor)
}

/// The same for a program of Zuse's own, whose policy allows no connection:
/// there is nothing to supervise.
pub(super) fn confine(
    command: &mut std::process::Command,
    policy: &SandboxPolicy,
) -> io::Result<()> {
    let (rules, _) = rules(policy)?;
    // SAFETY: as in `restrict`.
    unsafe {
        command.pre_exec(move || rules.apply());
    }
    Ok(())
}

fn rules(policy: &SandboxPolicy) -> io::Result<(Rules, Option<Monitor>)> {
    let version = landlock_version();
    if version < 1 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            Unavailable::Landlock.to_string(),
        ));
    }
    let mut handled = FS_READ | FS_WRITE_FILE | FS_ENTRIES;
    if version >= 2 {
        handled |= FS_REFER;
    }
    if version >= 3 {
        handled |= FS_TRUNCATE;
    }
    let mut paths = vec![(CString::from(c"/"), FS_READ)];
    let mut open = |path: &Path| {
        let Ok(metadata) = std::fs::metadata(path) else {
            return;
        };
        let access = if metadata.is_dir() {
            handled
        } else {
            // A file rule may only name rights that apply to files.
            handled & (FS_EXECUTE | FS_READ_FILE | FS_WRITE_FILE | FS_TRUNCATE)
        };
        if let Ok(path) = CString::new(path.as_os_str().as_bytes()) {
            paths.push((path, access));
        }
    };
    for device in [
        "null", "zero", "full", "random", "urandom", "tty", "ptmx", "pts",
    ] {
        open(&Path::new("/dev").join(device));
    }
    let roots = policy.writable();
    for root in &roots {
        open(root);
    }
    // Even with the network allowed, some services on this computer are not.
    let monitor = (!policy.isolated)
        .then(|| Monitor::new(policy, roots))
        .transpose()?;
    let connect = if policy.isolated {
        Connect::Never
    } else {
        Connect::Ask
    };
    let rules = Rules {
        handled,
        paths,
        filter: filter(version < 3, connect, policy.allow_network),
        listener: monitor.as_ref().map(|monitor| monitor.child.as_raw_fd()),
    };
    Ok((rules, monitor))
}

fn check(result: i64) -> io::Result<i64> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

impl Rules {
    fn apply(&self) -> io::Result<()> {
        unsafe {
            let attr = RulesetAttr {
                handled_access_fs: self.handled,
            };
            let ruleset = check(libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &attr as *const RulesetAttr,
                size_of::<RulesetAttr>(),
                0u32,
            ))? as RawFd;
            for (path, allowed_access) in &self.paths {
                let parent_fd = libc::open(path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC);
                if parent_fd < 0 {
                    // Gone since it was listed: nothing to allow there.
                    continue;
                }
                let rule = PathBeneathAttr {
                    allowed_access: *allowed_access,
                    parent_fd,
                };
                let added = check(libc::syscall(
                    libc::SYS_landlock_add_rule,
                    ruleset,
                    LANDLOCK_RULE_PATH_BENEATH,
                    &rule as *const PathBeneathAttr,
                    0u32,
                ));
                libc::close(parent_fd);
                added?;
            }
            check(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0).into())?;
            check(libc::syscall(
                libc::SYS_landlock_restrict_self,
                ruleset,
                0u32,
            ))?;
            libc::close(ruleset);
            let program = libc::sock_fprog {
                len: self.filter.len() as u16,
                filter: self.filter.as_ptr().cast_mut(),
            };
            let flags = if self.listener.is_some() {
                libc::SECCOMP_FILTER_FLAG_NEW_LISTENER
            } else {
                0
            };
            let listener = check(libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                flags,
                &program as *const libc::sock_fprog,
            ))? as RawFd;
            if let Some(channel) = self.listener {
                let sent = send_descriptor(channel, listener);
                libc::close(listener);
                sent?;
            }
            Ok(())
        }
    }
}

#[cfg(target_arch = "x86_64")]
const ARCHITECTURE: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCHITECTURE: u32 = 0xc000_00b7;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
compile_error!("Name this processor's audit architecture for the command sandbox");

/// Offsets into `seccomp_data`: the call, its architecture, and the low half
/// of each argument (both supported processors are little-endian).
const CALL: u32 = 0;
const ARCH: u32 = 4;
const fn argument(index: u32) -> u32 {
    16 + index * 8
}

#[derive(Clone, Copy, PartialEq)]
enum Connect {
    /// The supervisor decides each one.
    Ask,
    Never,
}

/// The seccomp program: a list of calls, each with its own short check.
/// Anything not named stays allowed.
fn filter(guard_truncate: bool, connect: Connect, online: bool) -> Vec<libc::sock_filter> {
    const LOAD: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
    const AND: u16 = (libc::BPF_ALU | libc::BPF_AND | libc::BPF_K) as u16;
    const EQUAL: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
    const BITS: u16 = (libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K) as u16;
    const RETURN: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
    const ALLOW: u32 = libc::SECCOMP_RET_ALLOW;
    const ASK: u32 = libc::SECCOMP_RET_USER_NOTIF;
    let refuse = |errno: i32| libc::SECCOMP_RET_ERRNO | errno as u32;
    let op = |code: u16, k: u32, jt: u8, jf: u8| libc::sock_filter { code, jt, jf, k };
    // Calls made through another architecture's table have other numbers.
    let mut program = vec![
        op(LOAD, ARCH, 0, 0),
        op(EQUAL, ARCHITECTURE, 1, 0),
        op(RETURN, refuse(libc::ENOSYS), 0, 0),
        op(LOAD, CALL, 0, 0),
        op(BITS, 0x4000_0000, 0, 1),
        op(RETURN, refuse(libc::ENOSYS), 0, 0),
    ];
    let mut call = |number: libc::c_long, body: Vec<libc::sock_filter>| {
        program.push(op(EQUAL, number as u32, 0, body.len() as u8));
        program.extend(body);
    };
    if guard_truncate {
        // Before version 3 Landlock lets any file be emptied by its path.
        call(
            libc::SYS_truncate,
            vec![op(RETURN, refuse(libc::EACCES), 0, 0)],
        );
    }
    let decision = match connect {
        Connect::Ask => ASK,
        Connect::Never => refuse(libc::EACCES),
    };
    call(libc::SYS_connect, vec![op(RETURN, decision, 0, 0)]);
    // io_uring connects without making the calls checked here.
    call(
        libc::SYS_io_uring_setup,
        vec![op(RETURN, refuse(libc::ENOSYS), 0, 0)],
    );
    if !online {
        // Sockets that send without connecting first (UDP, raw, packet) stay
        // closed. That includes DNS, which could carry data out by itself.
        call(
            libc::SYS_socket,
            vec![
                op(LOAD, argument(0), 0, 0),
                op(EQUAL, libc::AF_UNIX as u32, 10, 0),
                op(EQUAL, libc::AF_NETLINK as u32, 9, 0),
                op(EQUAL, libc::AF_INET as u32, 2, 0),
                op(EQUAL, libc::AF_INET6 as u32, 1, 0),
                op(RETURN, refuse(libc::EAFNOSUPPORT), 0, 0),
                op(LOAD, argument(1), 0, 0),
                op(AND, 0xf, 0, 0),
                op(EQUAL, libc::SOCK_STREAM as u32, 0, 4),
                op(LOAD, argument(2), 0, 0),
                op(EQUAL, 0, 1, 0),
                op(EQUAL, libc::IPPROTO_TCP as u32, 0, 1),
                op(RETURN, ALLOW, 0, 0),
                op(RETURN, refuse(libc::EACCES), 0, 0),
            ],
        );
    }
    // "Fast open" connects while sending.
    for (number, flags) in [
        (libc::SYS_sendto, 3),
        (libc::SYS_sendmsg, 2),
        (libc::SYS_sendmmsg, 3),
    ] {
        call(
            number,
            vec![
                op(LOAD, argument(flags), 0, 0),
                op(BITS, libc::MSG_FASTOPEN as u32, 0, 1),
                op(RETURN, refuse(libc::EOPNOTSUPP), 0, 0),
                op(RETURN, ALLOW, 0, 0),
            ],
        );
    }
    program.push(op(RETURN, ALLOW, 0, 0));
    program
}

#[repr(align(8))]
struct Control([u8; 64]);

/// Runs between fork and exec: system calls and stack memory only.
unsafe fn send_descriptor(channel: RawFd, descriptor: RawFd) -> io::Result<()> {
    unsafe {
        let mut byte = 0u8;
        let mut data = libc::iovec {
            iov_base: (&raw mut byte).cast(),
            iov_len: 1,
        };
        let mut control = Control([0; 64]);
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &raw mut data;
        message.msg_iovlen = 1;
        message.msg_control = control.0.as_mut_ptr().cast();
        message.msg_controllen = libc::CMSG_SPACE(size_of::<RawFd>() as u32) as _;
        let header = libc::CMSG_FIRSTHDR(&raw const message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(size_of::<RawFd>() as u32) as _;
        libc::CMSG_DATA(header)
            .cast::<RawFd>()
            .write_unaligned(descriptor);
        check(libc::sendmsg(channel, &raw const message, 0) as i64).map(drop)
    }
}
fn receive_descriptor(channel: &OwnedFd) -> io::Result<OwnedFd> {
    unsafe {
        let mut byte = 0u8;
        let mut data = libc::iovec {
            iov_base: (&raw mut byte).cast(),
            iov_len: 1,
        };
        let mut control = Control([0; 64]);
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &raw mut data;
        message.msg_iovlen = 1;
        message.msg_control = control.0.as_mut_ptr().cast();
        message.msg_controllen = control.0.len() as _;
        check(libc::recvmsg(
            channel.as_raw_fd(),
            &raw mut message,
            libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT,
        ) as i64)?;
        let header = libc::CMSG_FIRSTHDR(&raw const message);
        if header.is_null() || (*header).cmsg_type != libc::SCM_RIGHTS {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(OwnedFd::from_raw_fd(
            libc::CMSG_DATA(header).cast::<RawFd>().read_unaligned(),
        ))
    }
}

/// Decides each connection a command makes, from outside the sandbox.
pub(super) struct Monitor {
    own: OwnedFd,
    child: OwnedFd,
    limits: Arc<Limits>,
}
struct Limits {
    online: bool,
    closed_ports: Vec<u16>,
    zuse: Option<u32>,
    roots: Vec<PathBuf>,
    ssh_agent: Option<PathBuf>,
}
impl Limits {
    /// Whether Zuse answers at `port` on this computer. Its ports can open
    /// after the command started, so its process is looked at again.
    fn is_zuse(&self, port: u16) -> bool {
        self.closed_ports.contains(&port) || self.zuse.is_some_and(|process| listens(process, port))
    }
}
/// Whether `process` listens on TCP `port`.
fn listens(process: u32, port: u16) -> bool {
    let open = format!(":{port:04X}");
    let sockets: Vec<String> = ["tcp", "tcp6"]
        .iter()
        .filter_map(|table| std::fs::read_to_string(format!("/proc/net/{table}")).ok())
        .flat_map(|table| {
            table
                .lines()
                .filter_map(|line| {
                    // Slot, own address, other address, state (0A listens),
                    // ... and the socket's inode tenth.
                    let fields: Vec<_> = line.split_whitespace().collect();
                    (fields.get(1)?.ends_with(&open) && *fields.get(3)? == "0A")
                        .then(|| format!("socket:[{}]", fields[9]))
                })
                .collect::<Vec<_>>()
        })
        .collect();
    !sockets.is_empty()
        && std::fs::read_dir(format!("/proc/{process}/fd")).is_ok_and(|open| {
            open.flatten().any(|entry| {
                std::fs::read_link(entry.path()).is_ok_and(|to| {
                    sockets
                        .iter()
                        .any(|socket| to.as_os_str() == socket.as_str())
                })
            })
        })
}
/// Whether `ip` is one of this computer's own addresses, such as the one other
/// computers on the same network use.
fn assigned(ip: IpAddr) -> bool {
    UdpSocket::bind((ip, 0)).is_ok()
}
impl Monitor {
    fn new(policy: &SandboxPolicy, roots: Vec<PathBuf>) -> io::Result<Self> {
        let mut pair = [0; 2];
        unsafe {
            check(
                libc::socketpair(
                    libc::AF_UNIX,
                    libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
                    0,
                    pair.as_mut_ptr(),
                )
                .into(),
            )?;
            Ok(Self {
                own: OwnedFd::from_raw_fd(pair[0]),
                child: OwnedFd::from_raw_fd(pair[1]),
                limits: Arc::new(Limits {
                    online: policy.allow_network,
                    closed_ports: policy.closed_ports.clone(),
                    zuse: policy.zuse,
                    roots,
                    ssh_agent: std::env::var_os("SSH_AUTH_SOCK")
                        .and_then(|path| std::fs::canonicalize(path).ok()),
                }),
            })
        }
    }
    /// The spawned command sent its listener before it started its program.
    pub(super) fn start(self) -> io::Result<Refused> {
        drop(self.child);
        let listener = Arc::new(receive_descriptor(&self.own)?);
        let limits = self.limits;
        let (refused, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("command-network".into())
            .spawn(move || {
                while let Some(request) = next(&listener) {
                    // A connection can wait for its other end. Others go on.
                    let (listener, limits, refused) =
                        (listener.clone(), limits.clone(), refused.clone());
                    std::thread::spawn(move || {
                        let error = match connect(&listener, &request, &limits, &refused) {
                            Ok(()) => 0,
                            Err(error) => -error.raw_os_error().unwrap_or(libc::EACCES),
                        };
                        respond(&listener, request.id, error);
                    });
                }
            })?;
        Ok(receiver)
    }
}

/// The next connection attempt, or `None` once no process can make one.
fn next(listener: &OwnedFd) -> Option<libc::seccomp_notif> {
    loop {
        let mut ready = libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        unsafe {
            if libc::poll(&raw mut ready, 1, -1) < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return None;
            }
            if ready.revents & libc::POLLIN == 0 {
                return None;
            }
            let mut request: libc::seccomp_notif = std::mem::zeroed();
            if libc::ioctl(
                listener.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_RECV,
                &raw mut request,
            ) == 0
            {
                return Some(request);
            }
            // The caller was killed before its request was read.
        }
    }
}
fn respond(listener: &OwnedFd, id: u64, error: i32) {
    let mut response = libc::seccomp_notif_resp {
        id,
        val: 0,
        error,
        flags: 0,
    };
    unsafe {
        libc::ioctl(
            listener.as_raw_fd(),
            libc::SECCOMP_IOCTL_NOTIF_SEND,
            &raw mut response,
        );
    }
}
fn refuse(errno: i32) -> io::Error {
    io::Error::from_raw_os_error(errno)
}

/// Copy a descriptor out of a process of ours.
fn descriptor_of(process: u32, descriptor: RawFd) -> io::Result<OwnedFd> {
    unsafe {
        let handle = check(libc::syscall(libc::SYS_pidfd_open, process, 0u32))?;
        let handle = OwnedFd::from_raw_fd(handle as RawFd);
        let copy = check(libc::syscall(
            libc::SYS_pidfd_getfd,
            handle.as_raw_fd(),
            descriptor,
            0u32,
        ))?;
        Ok(OwnedFd::from_raw_fd(copy as RawFd))
    }
}

fn connect(
    listener: &OwnedFd,
    request: &libc::seccomp_notif,
    limits: &Limits,
    refused: &mpsc::Sender<String>,
) -> io::Result<()> {
    let [descriptor, address, length, ..] = request.data.args;
    let mut bytes = [0u8; 128];
    let length = length as u32 as usize;
    if !(2..=bytes.len()).contains(&length) {
        return Err(refuse(libc::EINVAL));
    }
    let local = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: length,
    };
    let remote = libc::iovec {
        iov_base: address as *mut _,
        iov_len: length,
    };
    let read =
        unsafe { libc::process_vm_readv(request.pid as i32, &local, 1, &remote, 1, 0) } as i64;
    if check(read)? as usize != length {
        return Err(refuse(libc::EFAULT));
    }
    // A thread shares its process's descriptors; only the process has a handle.
    let status = std::fs::read_to_string(format!("/proc/{}/status", request.pid))?;
    let process = status
        .lines()
        .find_map(|line| line.strip_prefix("Tgid:"))
        .and_then(|value| value.trim().parse().ok())
        .ok_or_else(|| refuse(libc::ESRCH))?;
    let socket = descriptor_of(process, descriptor as RawFd)?;
    // Everything above was read from a process that is still the caller.
    check(
        unsafe {
            libc::ioctl(
                listener.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_ID_VALID,
                &raw const request.id,
            )
        }
        .into(),
    )?;
    let mut domain = 0i32;
    let mut size = size_of::<i32>() as libc::socklen_t;
    check(
        unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_DOMAIN,
                (&raw mut domain).cast(),
                &raw mut size,
            )
        }
        .into(),
    )?;
    let family = u16::from_ne_bytes([bytes[0], bytes[1]]) as i32;
    let caller = Caller {
        listener,
        request: request.id,
        process,
        descriptor: descriptor as RawFd,
        socket: &socket,
    };
    match domain {
        // Without a family this ends a connection instead of making one.
        libc::AF_INET | libc::AF_INET6 if family != libc::AF_UNSPEC => {
            let target =
                internet(family, &bytes[..length]).ok_or_else(|| refuse(libc::EAFNOSUPPORT))?;
            let ip = target.ip().to_canonical();
            let here = ip.is_loopback() || ip.is_unspecified();
            if (here || limits.online && assigned(ip)) && limits.is_zuse(target.port()) {
                let _ = refused.send(super::report::ZUSE.into());
                return Err(refuse(libc::EACCES));
            }
            // A name server on this computer passes questions on.
            if !limits.online && (!here || target.port() == 53) {
                let _ = refused.send(SocketAddr::new(ip, target.port()).to_string());
                return Err(refuse(libc::ENETUNREACH));
            }
        }
        libc::AF_UNIX if family == libc::AF_UNIX => {
            let name = &bytes[2..length];
            // Abstract names start with a zero byte and belong to no folder.
            if name.first().is_some_and(|first| *first != 0) {
                let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
                return local_service(
                    &caller,
                    Path::new(std::ffi::OsStr::from_bytes(&name[..end])),
                    limits,
                    refused,
                );
            }
            return own_service(&caller, &bytes[..length], "a local service", refused);
        }
        _ => {}
    }
    perform(&socket, &bytes[..length])
}

fn perform(socket: &OwnedFd, address: &[u8]) -> io::Result<()> {
    check(
        unsafe {
            libc::connect(
                socket.as_raw_fd(),
                address.as_ptr().cast(),
                address.len() as u32,
            )
        }
        .into(),
    )
    .map(drop)
}

/// One process waiting for its `connect` to be answered.
struct Caller<'a> {
    listener: &'a OwnedFd,
    request: u64,
    process: u32,
    /// The socket's number in that process, and a duplicate of it here.
    descriptor: RawFd,
    socket: &'a OwnedFd,
}

/// Services on this computer listen on socket files. The command may use its
/// own; others (a container engine, the session bus, a terminal server) would
/// act for it outside the sandbox. The network permission adds the two that
/// connecting needs: name lookup and the SSH agent.
fn local_service(
    caller: &Caller,
    path: &Path,
    limits: &Limits,
    refused: &mpsc::Sender<String>,
) -> io::Result<()> {
    let from = std::fs::read_link(format!("/proc/{}/cwd", caller.process))?;
    let real = std::fs::canonicalize(from.join(path))?;
    let lookup = ["/run/nscd", "/run/systemd/resolve"]
        .iter()
        .any(|service| real.starts_with(service));
    let trusted =
        |path: &Path| limits.online && (lookup || limits.ssh_agent.as_deref() == Some(path));
    let own = |path: &Path| limits.roots.iter().any(|root| path.starts_with(root));
    if !trusted(&real) && !own(&real) {
        // Programs try these first and go on without them.
        let optional = ["/run/systemd", "/run/dbus", "/dev/log"];
        if !lookup && !optional.iter().any(|service| real.starts_with(service)) {
            let _ = refused.send(format!("{SERVICE}{}", real.display()));
        }
        return Err(refuse(libc::EACCES));
    }
    // Through a handle on the checked file: its name cannot be swapped, and a
    // long path still fits in an address.
    let file = CString::new(real.as_os_str().as_bytes()).map_err(|_| refuse(libc::EINVAL))?;
    let file = unsafe {
        let file = libc::open(
            file.as_ptr(),
            libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        );
        OwnedFd::from_raw_fd(check(file.into())? as RawFd)
    };
    let handle = format!("/proc/self/fd/{}", file.as_raw_fd());
    let held = std::fs::read_link(&handle)?;
    if !trusted(&held) && !own(&held) {
        return Err(refuse(libc::EACCES));
    }
    let mut address = (libc::AF_UNIX as u16).to_ne_bytes().to_vec();
    address.extend_from_slice(handle.as_bytes());
    address.push(0);
    if trusted(&held) {
        return perform(caller.socket, &address);
    }
    own_service(caller, &address, &real.to_string_lossy(), refused)
}

/// The shared temporary folder also holds sockets of programs that are not
/// sandboxed. Connect a socket the command cannot touch, look at who answers
/// it, and only then put it in place of the command's own.
fn own_service(
    caller: &Caller,
    address: &[u8],
    name: &str,
    refused: &mpsc::Sender<String>,
) -> io::Result<()> {
    let option = |socket: &OwnedFd, option: i32| -> io::Result<i32> {
        let mut value = 0i32;
        let mut size = size_of::<i32>() as libc::socklen_t;
        check(
            unsafe {
                libc::getsockopt(
                    socket.as_raw_fd(),
                    libc::SOL_SOCKET,
                    option,
                    (&raw mut value).cast(),
                    &raw mut size,
                )
            }
            .into(),
        )?;
        Ok(value)
    };
    let kind = option(caller.socket, libc::SO_TYPE)?;
    let flags = check(unsafe { libc::fcntl(caller.socket.as_raw_fd(), libc::F_GETFL) }.into())?;
    let nonblocking = flags as i32 & libc::O_NONBLOCK;
    let socket = unsafe {
        let socket = libc::socket(libc::AF_UNIX, kind | libc::SOCK_CLOEXEC | nonblocking, 0);
        OwnedFd::from_raw_fd(check(socket.into())? as RawFd)
    };
    for number in [libc::SO_PASSCRED, libc::SO_SNDBUF, libc::SO_RCVBUF] {
        // Linux reports twice the buffer size that was asked for.
        let buffer = number != libc::SO_PASSCRED;
        let value = option(caller.socket, number)? / if buffer { 2 } else { 1 };
        if value != option(&socket, number)? / if buffer { 2 } else { 1 } {
            unsafe {
                libc::setsockopt(
                    socket.as_raw_fd(),
                    libc::SOL_SOCKET,
                    number,
                    (&raw const value).cast(),
                    size_of::<i32>() as libc::socklen_t,
                );
            }
        }
    }
    perform(&socket, address)?;
    let mut peer: libc::ucred = unsafe { std::mem::zeroed() };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    let known = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &raw mut size,
        )
    } == 0;
    if !known || !sandboxed(peer.pid) {
        let _ = refused.send(format!("{SERVICE}{name}"));
        return Err(refuse(libc::EACCES));
    }
    let info = std::fs::read_to_string(format!(
        "/proc/{}/fdinfo/{}",
        caller.process, caller.descriptor
    ))?;
    let closes = info
        .lines()
        .find_map(|line| line.strip_prefix("flags:"))
        .and_then(|flags| i32::from_str_radix(flags.trim(), 8).ok())
        .is_some_and(|flags| flags & libc::O_CLOEXEC != 0);
    let replace = libc::seccomp_notif_addfd {
        id: caller.request,
        flags: libc::SECCOMP_ADDFD_FLAG_SETFD as u32,
        srcfd: socket.as_raw_fd() as u32,
        newfd: caller.descriptor as u32,
        newfd_flags: if closes { libc::O_CLOEXEC as u32 } else { 0 },
    };
    check(
        unsafe {
            libc::ioctl(
                caller.listener.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_ADDFD,
                &raw const replace,
            )
        }
        .into(),
    )
    .map(drop)
}
fn sandboxed(process: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{process}/status")).is_ok_and(|status| {
        let has = |name: &str, value: &str| {
            status.lines().any(|line| {
                line.strip_prefix(name)
                    .is_some_and(|rest| rest.trim() == value)
            })
        };
        has("NoNewPrivs:", "1") && has("Seccomp:", "2")
    })
}

fn internet(family: i32, bytes: &[u8]) -> Option<SocketAddr> {
    let port = u16::from_be_bytes(bytes.get(2..4)?.try_into().ok()?);
    let ip = match family {
        libc::AF_INET => IpAddr::from(Ipv4Addr::from(<[u8; 4]>::try_from(bytes.get(4..8)?).ok()?)),
        libc::AF_INET6 => IpAddr::from(Ipv6Addr::from(
            <[u8; 16]>::try_from(bytes.get(8..24)?).ok()?,
        )),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// Start a short command under the real rules, and check the supervisor can
/// make a connection for it. Containers and older kernels can lack either.
pub(super) fn probe() -> Result<(), Unavailable> {
    if landlock_version() < 1 {
        return Err(Unavailable::Landlock);
    }
    let attempt = || {
        let (rules, monitor) = rules(&SandboxPolicy::with_roots(vec![]))?;
        let mut command = std::process::Command::new("/bin/cat");
        command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // SAFETY: as in `restrict`.
        unsafe {
            command.pre_exec(move || rules.apply());
        }
        let mut child = command.spawn()?;
        let watched = monitor
            .map(Monitor::start)
            .transpose()
            .and_then(|_| descriptor_of(child.id(), 0).map(drop));
        drop(child.stdin.take());
        let status = child.wait()?;
        watched?;
        status
            .success()
            .then_some(())
            .ok_or_else(|| io::Error::other("the test command failed"))
    };
    attempt().map_err(|_: io::Error| Unavailable::Refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internet_addresses_are_read_from_the_caller_s_bytes() {
        let mut v4 = (libc::AF_INET as u16).to_ne_bytes().to_vec();
        v4.extend([0x01, 0xbb, 93, 184, 216, 34, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            internet(libc::AF_INET, &v4).unwrap().to_string(),
            "93.184.216.34:443"
        );
        assert!(internet(libc::AF_INET, &v4[..6]).is_none());
        assert!(internet(libc::AF_UNIX, &v4).is_none());
    }

    #[test]
    fn a_listening_port_is_found_by_the_process_that_holds_it() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        assert!(listens(std::process::id(), port));
        // The parent of a test did not open it.
        assert!(!listens(std::os::unix::process::parent_id(), port));
        drop(server);
        assert!(!listens(std::process::id(), port));
        assert!(assigned("127.0.0.1".parse().unwrap()));
        assert!(!assigned("192.0.2.1".parse().unwrap()));
    }
}
