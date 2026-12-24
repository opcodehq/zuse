//! The TCP ports this process listens on, read from its own descriptors so no
//! listener has to be registered, and none can be forgotten.
#[cfg(not(unix))]
pub(super) fn listening() -> Vec<u16> {
    vec![]
}
#[cfg(unix)]
pub(super) fn listening() -> Vec<u16> {
    let Ok(open) = std::fs::read_dir("/dev/fd") else {
        return vec![];
    };
    let mut ports: Vec<u16> = open
        .flatten()
        .filter_map(|entry| port(entry.file_name().to_str()?.parse().ok()?))
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

/// The port `descriptor` accepts connections on, if it is such a socket.
#[cfg(unix)]
fn port(descriptor: std::os::fd::RawFd) -> Option<u16> {
    let mut listens = 0i32;
    let mut size = size_of::<i32>() as libc::socklen_t;
    // SAFETY: both calls only fill the buffers they are given. The descriptor
    // may be closed or reused meanwhile, which at worst reads another socket.
    unsafe {
        let known = libc::getsockopt(
            descriptor,
            libc::SOL_SOCKET,
            libc::SO_ACCEPTCONN,
            (&raw mut listens).cast(),
            &raw mut size,
        );
        if known != 0 || listens == 0 {
            return None;
        }
        let mut address: libc::sockaddr_storage = std::mem::zeroed();
        let mut size = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        if libc::getsockname(descriptor, (&raw mut address).cast(), &raw mut size) != 0 {
            return None;
        }
        // Both families keep the port in the same place.
        matches!(
            i32::from(address.ss_family),
            libc::AF_INET | libc::AF_INET6
        )
        .then(|| u16::from_be((*(&raw const address).cast::<libc::sockaddr_in>()).sin_port))
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn a_port_counts_from_the_moment_it_opens_until_it_closes() {
        for address in ["127.0.0.1:0", "0.0.0.0:0", "[::1]:0"] {
            let Ok(server) = std::net::TcpListener::bind(address) else {
                continue; // No IPv6 here.
            };
            let port = server.local_addr().unwrap().port();
            assert!(super::listening().contains(&port), "{address}");
            // The other end of a connection only has a number, not a door.
            let client = std::net::TcpStream::connect(("localhost", port));
            if let Ok(client) = client {
                let own = client.local_addr().unwrap().port();
                assert!(!super::listening().contains(&own));
            }
        }
    }
}
