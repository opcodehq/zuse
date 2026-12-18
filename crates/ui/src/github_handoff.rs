//! The browser hands GitHub's confirmation code to this app over loopback.
//!
//! After someone picks a GitHub account, the server's page navigates to
//! `http://127.0.0.1:{port}/github/confirm?operation=…&code=…&state=…`. Only
//! the app on this computer receives that, so it works where a `zuse://` link
//! goes to another installed copy or is blocked by the browser. The code is
//! turned into the same `zuse://github/confirm` link the app already handles:
//! the Settings page that started that operation submits it, and any other
//! operation (a connect link someone else started) is ignored. The browser is
//! sent back to the cloud server's own page, which says when it is connected.
use futures::channel::mpsc::UnboundedSender;
use std::ops::RangeInclusive;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The ports the cloud server accepts for the handoff.
const PORTS: RangeInclusive<u16> = 8980..=8983;
const MAX_REQUEST: usize = 8 * 1024;

/// Listens for the handoff and returns the port, or `None` when every port
/// is taken (another Zuse is running) and the `zuse://` link is the only way.
pub(crate) fn start(
    runtime: &tokio::runtime::Handle,
    cloud: String,
    urls: UnboundedSender<String>,
) -> Option<u16> {
    let (listener, port) = PORTS.into_iter().find_map(|port| {
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .ok()
            .map(|listener| (listener, port))
    })?;
    listener.set_nonblocking(true).ok()?;
    let _guard = runtime.enter();
    let listener = tokio::net::TcpListener::from_std(listener).ok()?;
    runtime.spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                continue;
            };
            let (cloud, urls) = (cloud.clone(), urls.clone());
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        socket.read(&mut buffer),
                    )
                    .await
                    {
                        Ok(Ok(n)) if n > 0 && request.len() + n <= MAX_REQUEST => {
                            request.extend_from_slice(&buffer[..n])
                        }
                        _ => return,
                    }
                }
                let response = match handoff(&String::from_utf8_lossy(&request), port, &cloud) {
                    Some((link, back)) => {
                        let _ = urls.unbounded_send(link);
                        format!(
                            "HTTP/1.1 302 Found\r\nLocation: {back}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                    }
                    None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned(),
                };
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    Some(port)
}

/// The app link for a well-formed handoff to this port, and where the
/// browser goes next: the cloud server's page for that connection.
fn handoff(request: &str, port: u16, cloud: &str) -> Option<(String, String)> {
    let mut lines = request.lines();
    let target = lines
        .next()?
        .strip_prefix("GET ")?
        .strip_suffix(" HTTP/1.1")?;
    // A page on another site can't reach this through a name that resolves
    // to this computer (DNS rebinding): the browser must have asked for us.
    let host = lines.take_while(|line| !line.is_empty()).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("host").then(|| value.trim())
    })?;
    if host != format!("127.0.0.1:{port}") {
        return None;
    }
    let url = url::Url::parse(&format!("http://127.0.0.1{target}")).ok()?;
    if url.path() != "/github/confirm" {
        return None;
    }
    let (mut operation, mut code, mut state) = (None, None, None);
    for (key, value) in url.query_pairs() {
        let slot = match key.as_ref() {
            "operation" => &mut operation,
            "code" => &mut code,
            "state" => &mut state,
            _ => return None,
        };
        if slot.replace(value.into_owned()).is_some() {
            return None;
        }
    }
    let (operation, code, state) = (operation?, code?, state?);
    if state.len() != 64 || !state.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let encode =
        |value: &str| url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>();
    let link = format!(
        "zuse://github/confirm?operation={}&code={}",
        encode(&operation),
        encode(&code)
    );
    crate::links::parse_github_confirm_link(&link)?;
    let mut back = url::Url::parse(cloud).ok()?;
    if !matches!(back.scheme(), "https" | "http") {
        return None;
    }
    back.set_path("/v1/cloud/github/browser");
    back.query_pairs_mut()
        .clear()
        .append_pair("state", &state)
        .append_pair("handoff", "1");
    Some((link, back.to_string()))
}

#[cfg(test)]
mod tests {
    use super::handoff;

    const STATE: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
    const OPERATION: &str = "00000000-0000-4000-8000-000000000000";

    fn get(target: &str, host: &str) -> String {
        format!("GET {target} HTTP/1.1\r\nHost: {host}\r\nAccept: */*\r\n\r\n")
    }

    #[test]
    fn a_handoff_becomes_the_app_link_and_returns_to_the_cloud_page() {
        let target = format!("/github/confirm?operation={OPERATION}&code=ABCD-EFGH&state={STATE}");
        let (link, back) = handoff(
            &get(&target, "127.0.0.1:8980"),
            8980,
            "https://api-rust.zuse.sh",
        )
        .unwrap();
        assert_eq!(
            link,
            format!("zuse://github/confirm?operation={OPERATION}&code=ABCD-EFGH")
        );
        assert_eq!(
            back,
            format!("https://api-rust.zuse.sh/v1/cloud/github/browser?state={STATE}&handoff=1")
        );
    }

    #[test]
    fn anything_else_is_refused() {
        let good = format!("/github/confirm?operation={OPERATION}&code=ABCD-EFGH&state={STATE}");
        let cloud = "https://api-rust.zuse.sh";
        // Another name for this computer, as a rebinding page would use.
        assert!(handoff(&get(&good, "evil.example:8980"), 8980, cloud).is_none());
        assert!(handoff(&get(&good, "127.0.0.1:8981"), 8980, cloud).is_none());
        // Other paths, extra or repeated fields, and a malformed state.
        assert!(handoff(&get("/plugins/callback", "127.0.0.1:8980"), 8980, cloud).is_none());
        let extra = format!("{good}&next=https://evil.example");
        assert!(handoff(&get(&extra, "127.0.0.1:8980"), 8980, cloud).is_none());
        let twice = format!("{good}&code=ZZZZ");
        assert!(handoff(&get(&twice, "127.0.0.1:8980"), 8980, cloud).is_none());
        let short = format!("/github/confirm?operation={OPERATION}&code=ABCD&state=abc");
        assert!(handoff(&get(&short, "127.0.0.1:8980"), 8980, cloud).is_none());
        // Only GET.
        let post = get(&good, "127.0.0.1:8980").replacen("GET", "POST", 1);
        assert!(handoff(&post, 8980, cloud).is_none());
    }
}
