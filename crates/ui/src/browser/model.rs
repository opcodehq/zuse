//! Browser state shared by the chrome and platform host. No native handles.
use std::net::IpAddr;

/// NSEvent supplies characters, while GPUI bindings name non-printing keys.
/// Shift+Tab can arrive as NSBackTabCharacter rather than a literal tab.
#[cfg(any(target_os = "macos", test))]
pub(super) fn native_shortcut_key(characters: &str) -> &str {
    match characters {
        "\t" | "\u{19}" => "tab",
        other => other,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub struct PageState {
    pub url: Option<String>,
    pub title: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub error: Option<String>,
}

impl PageState {
    pub fn label(&self) -> String {
        if !self.title.trim().is_empty() {
            self.title.clone()
        } else {
            self.url
                .as_deref()
                .and_then(|s| url::Url::parse(s).ok())
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_else(|| "Browser".into())
        }
    }
}

pub fn loopback(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => host == "localhost" || host.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(url::Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        None => false,
    }
}

/// A local proxy exception comes only from the selected profile's authenticated
/// preview catalogue. A matching port or a `.localhost` suffix alone is not authority.
pub(super) fn trusted_preview(snapshot: &zuse_protocol::PreviewSnapshot, url: &url::Url) -> bool {
    snapshot.error.is_none()
        && snapshot.proxy_port != 0
        && url.scheme() == "http"
        && url.port() == Some(snapshot.proxy_port)
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| {
            host.ends_with(".localhost")
                && host.len() > ".localhost".len()
                && snapshot
                    .services
                    .iter()
                    .any(|service| service.hostname == host)
        })
}

#[cfg(test)]
mod preview_authority_tests {
    use super::*;
    #[test]
    fn dynamic_preview_port_requires_the_current_catalogue_hostname() {
        let mut snapshot = zuse_protocol::PreviewSnapshot {
            proxy_port: 49152,
            services: vec![zuse_protocol::PreviewService {
                id: "service".into(),
                project_id: "project".into(),
                project_name: "Project".into(),
                project_cwd: "/project".into(),
                device_id: "device".into(),
                device_name: "Device".into(),
                hostname: "trusted.localhost".into(),
                url: None,
                name: "Web".into(),
                port: 3000,
                pid: 1,
                cwd: "/project".into(),
                started_at: 1,
                zuse_owned: true,
                url: None,
            }],
            ..Default::default()
        };
        let allows = |snapshot: &zuse_protocol::PreviewSnapshot, address: &str| {
            trusted_preview(snapshot, &url::Url::parse(address).unwrap())
        };
        assert!(allows(
            &snapshot,
            "http://trusted.localhost:49152/app?query=1"
        ));
        for address in [
            "http://other.localhost:49152/",
            "http://127.0.0.1:49152/",
            "http://trusted.localhost:7331/",
            "http://user:secret@trusted.localhost:49152/",
            "https://trusted.localhost:49152/",
        ] {
            assert!(!allows(&snapshot, address), "{address}");
        }
        snapshot.proxy_port = 49153;
        assert!(!allows(&snapshot, "http://trusted.localhost:49152/"));
        snapshot.error = Some("authority expired".into());
        assert!(!allows(&snapshot, "http://trusted.localhost:49153/"));
        snapshot.error = None;
        snapshot.services.clear();
        assert!(!allows(&snapshot, "http://trusted.localhost:49153/"));
    }
}

pub fn normalize_address(input: &str) -> Result<String, &'static str> {
    let text = input.trim();
    if text.is_empty() {
        return Err("Enter a website or localhost address.");
    }
    if text.chars().any(|c| c.is_control()) {
        return Err("This address contains invalid characters.");
    }
    // A bare host:port looks like a URI scheme to a URL parser. Only accept
    // that ambiguity when the suffix is an actual numeric port.
    let authority = text.split(['/', '?', '#']).next().unwrap_or(text);
    let host_port = authority
        .rsplit_once(':')
        .is_some_and(|(_, port)| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()));
    let explicit =
        text.contains("://") || (text.contains(':') && !host_port && !text.starts_with('['));
    let mut parsed = url::Url::parse(&if explicit {
        text.to_owned()
    } else {
        format!("https://{text}")
    })
    .map_err(|_| "Enter a valid website or localhost address.")?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("Only http and https addresses are supported.");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Use an address without an embedded username or password.");
    }
    if !explicit && loopback(&parsed) {
        let _ = parsed.set_scheme("http");
    }
    Ok(parsed.into())
}

/// Interpret text entered by a person in the address bar as a URL or a search.
pub fn address_bar_input(input: &str) -> Result<String, &'static str> {
    let text = input.trim();
    if text.is_empty() || text.chars().any(char::is_control) {
        return normalize_address(input);
    }

    let authority = text.split(['/', '?', '#']).next().unwrap_or(text);
    let spaced = text.chars().any(char::is_whitespace);
    let has_scheme = (!spaced || text.contains("://"))
        && authority.split_once(':').is_some_and(|(scheme, rest)| {
            !scheme.is_empty()
                && scheme
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
                && (rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()))
        });
    let looks_like_address = has_scheme
        || (!spaced
            && (authority.contains('.') || authority.contains(':') || authority == "localhost"));
    if looks_like_address {
        if text.chars().any(char::is_whitespace) {
            return Err("Enter a valid website or localhost address.");
        }
        return normalize_address(text);
    }

    let mut search = url::Url::parse("https://duckduckgo.com/").expect("valid search URL");
    search.query_pairs_mut().append_pair("q", text);
    Ok(search.into())
}

/// DuckDuckGo serves a compact layout to mobile browsers. Its desktop layout
/// has a minimum width that overflows the browser pane.
#[cfg(any(target_os = "macos", test))]
pub(super) fn compact_search_page(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| {
        url.scheme() == "https"
            && matches!(
                url.host_str(),
                Some("duckduckgo.com" | "www.duckduckgo.com")
            )
    })
}

/// Chat links require an explicit web authority; never infer a scheme or
/// silently strip controls, credentials, malformed escapes or backslashes.
pub fn transcript_address(input: &str) -> Result<String, &'static str> {
    let lower = input.to_ascii_lowercase();
    let authority = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or("Only explicit http and https links are supported.")?;
    if input.chars().any(|c| c.is_control() || c.is_whitespace())
        || input.contains('\\')
        || authority.is_empty()
        || authority.starts_with(['/', '?', '#'])
    {
        return Err("This link contains an invalid address.");
    }
    for (i, byte) in input.bytes().enumerate() {
        if byte == b'%'
            && !input
                .as_bytes()
                .get(i + 1..i + 3)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
        {
            return Err("This link contains an invalid escape.");
        }
    }
    normalize_address(input)
}

pub fn allowed_navigation(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

/// Subframe navigations: web content, including a frame's own documents
/// (`about:blank`, `about:srcdoc`, `data:`, `blob:`) — never a scheme that
/// leaves the page (`file:`, `javascript:`, app links).
pub fn allowed_frame_navigation(address: &str) -> bool {
    allowed_navigation(address)
        || url::Url::parse(address).is_ok_and(|u| matches!(u.scheme(), "about" | "data" | "blob"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Presentation {
    #[default]
    Hidden,
    Live,
    /// Keep rendering while GPUI owns drag input.
    Passthrough,
}

pub fn presentation(active: bool, dragging: bool) -> Presentation {
    if !active {
        Presentation::Hidden
    } else if dragging {
        Presentation::Passthrough
    } else {
        Presentation::Live
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_non_web_schemes_credentials_and_bad_input() {
        for input in [
            "",
            "javascript:alert(1)",
            "file:///tmp/a",
            "data:text/html,hi",
            "zuse://open/chat/a",
            "https://user:pass@example.com",
            "https://",
            "two words",
            "https://example.com/\nsecret",
        ] {
            assert!(normalize_address(input).is_err(), "{input}");
        }
        assert!(!allowed_navigation("javascript:alert(1)"));
        assert!(!allowed_navigation("https://user@example.com/"));
    }
    #[test]
    fn frames_load_web_content_but_never_leave_the_page() {
        for ok in [
            "https://example.com/embed",
            "about:blank",
            "about:srcdoc",
            "data:text/html,hi",
            "blob:https://example.com/0f3e",
        ] {
            assert!(allowed_frame_navigation(ok), "{ok}");
        }
        for blocked in [
            "zuse://open/chat/a",
            "ms-settings:privacy",
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "mailto:a@example.com",
            "",
        ] {
            assert!(!allowed_frame_navigation(blocked), "{blocked}");
        }
    }
}
