//! The sites a page may reach, as its resource declares them.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// More than any real page needs, and still a short header.
const MAX_DOMAINS: usize = 32;

/// Origins a page declared, already checked. An empty list allows nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Domains {
    pub connect: Vec<String>,
    pub resource: Vec<String>,
    pub frame: Vec<String>,
    pub base_uri: Vec<String>,
}

impl Domains {
    /// Read a resource's `_meta.ui.csp`. Anything that isn't a public https or
    /// wss origin is left out.
    pub(crate) fn from_meta(csp: &Value) -> Self {
        let read = |key: &str| {
            let declared = csp[key].as_array().into_iter().flatten();
            public_origins(declared.filter_map(Value::as_str), MAX_DOMAINS)
        };
        Self {
            connect: read("connectDomains"),
            resource: read("resourceDomains"),
            frame: read("frameDomains"),
            base_uri: read("baseUriDomains"),
        }
    }

    /// The same origins, checked again.
    pub(crate) fn checked(&self) -> Self {
        let read =
            |origins: &[String]| public_origins(origins.iter().map(String::as_str), MAX_DOMAINS);
        Self {
            connect: read(&self.connect),
            resource: read(&self.resource),
            frame: read(&self.frame),
            base_uri: read(&self.base_uri),
        }
    }

    /// The `Connection-Allowlist` header for [`SHELL`](crate::SHELL).
    ///
    /// A Content Security Policy doesn't cover everything Chromium can be told
    /// to fetch (`<link rel=prerender>`, DNS lookups). This does, but only as a
    /// header. Other browsers ignore it.
    pub fn connection_allowlist(&self) -> String {
        let all = [&self.connect, &self.resource, &self.frame];
        allowlist(all.into_iter().flatten())
    }

    /// The policy the page and every frame inside it run under.
    pub fn content_security_policy(&self) -> String {
        let with = |fixed: &str, origins: &[String]| {
            let mut sources: Vec<&str> = fixed.split_whitespace().collect();
            sources.extend(origins.iter().map(String::as_str));
            if sources.is_empty() {
                "'none'".to_owned()
            } else {
                sources.join(" ")
            }
        };
        [
            ("default-src", with("", &[])),
            (
                "script-src",
                with("'unsafe-inline' 'unsafe-eval' blob: data:", &self.resource),
            ),
            (
                "style-src",
                with("'unsafe-inline' blob: data:", &self.resource),
            ),
            ("img-src", with("blob: data:", &self.resource)),
            ("font-src", with("blob: data:", &self.resource)),
            ("media-src", with("blob: data:", &self.resource)),
            ("worker-src", with("blob: data:", &self.resource)),
            ("connect-src", with("blob: data:", &self.connect)),
            ("frame-src", with("", &self.frame)),
            ("base-uri", with("", &self.base_uri)),
            ("object-src", with("", &[])),
            ("form-action", with("", &[])),
        ]
        .map(|(directive, sources)| format!("{directive} {sources}"))
        .join("; ")
    }
}

fn public_origins<'a>(declared: impl Iterator<Item = &'a str>, most: usize) -> Vec<String> {
    let mut origins: Vec<String> = Vec::new();
    for origin in declared.filter_map(public_origin) {
        if origins.len() < most && !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    origins
}

/// `https://host[:port]` or `wss://…`, where the host is a public name. A
/// leading `*.` covers subdomains. Names that only mean something on this
/// computer or its network are refused, and so are addresses.
fn public_origin(declared: &str) -> Option<String> {
    let declared = declared.trim();
    let (scheme, rest) = declared.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "https" | "wss") {
        return None;
    }
    let (wildcard, rest) = match rest.strip_prefix("*.") {
        Some(rest) => ("*.", rest),
        None => ("", rest),
    };
    let url = url::Url::parse(&format!("https://{rest}")).ok()?;
    let plain = url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none();
    let Some(url::Host::Domain(host)) = url.host() else {
        return None;
    };
    let host = host.to_ascii_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    let named = labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        });
    let private = matches!(
        labels.last().copied(),
        Some("localhost" | "local" | "internal" | "lan" | "home" | "arpa" | "test" | "invalid")
    );
    if !plain || !named || private {
        return None;
    }
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    Some(format!("{scheme}://{wildcard}{host}{port}"))
}

/// Response headers for [`SHELL`](crate::SHELL) in the web app, from the query
/// of its URL: `allow=<origin>,<origin>` names the page's origins.
///
/// `embedder=credentialless` lets a cross-origin isolated app show a page whose
/// sites don't know about isolation, in browsers that support it.
pub fn shell_headers(query: &str) -> [(&'static str, String); 2] {
    let mut allowed = Vec::new();
    let mut embedder = "require-corp";
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            // All three kinds of address in one list.
            "allow" => allowed = public_origins(value.split(','), 3 * MAX_DOMAINS),
            "embedder" if value == "credentialless" => embedder = "credentialless",
            _ => {}
        }
    }
    [
        ("connection-allowlist", allowlist(allowed.iter())),
        ("cross-origin-embedder-policy", embedder.to_owned()),
    ]
}

fn allowlist<'a>(origins: impl Iterator<Item = &'a String>) -> String {
    let mut allowed = vec!["response-origin".to_owned()];
    for origin in origins {
        // The list has one pattern for a site; a socket to it matches too.
        let pattern = format!("\"{}\"", origin.replacen("wss://", "https://", 1));
        if !allowed.contains(&pattern) {
            allowed.push(pattern);
        }
    }
    // Blocking WebRTC here ends Chromium's renderer, and the chat with it, when
    // a page tries. The shell removes it from the page instead.
    format!("({});webrtc=allow", allowed.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_public_origins_only() {
        let domains = Domains::from_meta(&json!({ "connectDomains": [
            "https://api.example.com", "https://API.example.com/", "wss://live.example.com:8443",
            "https://*.tiles.example.org",
            // None of these.
            "http://api.example.com", "*", "https://*", "https://*.com:443/x", "https:", "data:",
            "https://localhost", "https://localhost:3000", "https://printer.local", "https://router",
            "https://127.0.0.1", "https://192.168.1.1", "https://[::1]", "https://2130706433",
            "https://db.internal", "https://user:pass@example.com", "https://example.com/path",
            "https://example.com; script-src *", "https://a.com 'unsafe-eval'", 7,
        ]}));
        assert_eq!(
            domains.connect,
            [
                "https://api.example.com",
                "wss://live.example.com:8443",
                "https://*.tiles.example.org"
            ]
        );
    }

    #[test]
    fn a_page_that_declares_nothing_reaches_nothing() {
        let policy = Domains::from_meta(&json!(null)).content_security_policy();
        assert!(policy.starts_with("default-src 'none'; "));
        for directive in ["frame-src", "object-src", "base-uri", "form-action"] {
            assert!(policy.contains(&format!("{directive} 'none'")), "{policy}");
        }
        assert!(policy.contains("connect-src blob: data:;"));
        assert!(!policy.contains("https:"));
    }

    #[test]
    fn declared_origins_reach_only_their_directive() {
        let policy = Domains::from_meta(&json!({
            "connectDomains": ["https://api.example.com"],
            "resourceDomains": ["https://cdn.example.com"],
        }))
        .content_security_policy();
        assert!(policy.contains("connect-src blob: data: https://api.example.com;"));
        assert!(policy.contains("img-src blob: data: https://cdn.example.com;"));
        assert!(policy.contains("frame-src 'none'"));
        assert_eq!(policy.matches("api.example.com").count(), 1);
    }

    #[test]
    fn shell_headers_carry_the_origins_and_nothing_else() {
        let headers = |query| shell_headers(query).map(|(_, value)| value);
        assert_eq!(
            headers(""),
            ["(response-origin);webrtc=allow", "require-corp"]
        );
        assert_eq!(
            headers(
                "allow=https%3A%2F%2Fcdn.example.com,wss%3A%2F%2Fcdn.example.com,http%3A%2F%2F10.0.0.1&embedder=credentialless"
            ),
            [
                "(response-origin \"https://cdn.example.com\");webrtc=allow",
                "credentialless"
            ]
        );
        assert_eq!(
            headers("allow=x%22)%0D%0Aset-cookie:a&embedder=unsafe-none"),
            ["(response-origin);webrtc=allow", "require-corp"]
        );
    }
}
