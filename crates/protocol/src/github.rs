//! GitHub link checks shared by the engine, Zuse Cloud and the desktop app.

/// `text` as an `https://github.com/...` URL that is safe to show and open: https only, the
/// `github.com` host on its default port, no credentials, and no whitespace or control
/// characters anywhere (the URL parser would otherwise silently drop them). `None` for
/// anything else. Callers that need a particular page (a pull request, a review) check the
/// path themselves.
pub fn https_url(text: &str) -> Option<url::Url> {
    if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    url::Url::parse(text).ok().filter(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_https_github_links_are_accepted() {
        assert_eq!(
            https_url("https://github.com/o/r/pull/7#pullrequestreview-1")
                .unwrap()
                .as_str(),
            "https://github.com/o/r/pull/7#pullrequestreview-1"
        );
        // The default port is the same link.
        assert!(https_url("https://github.com:443/o/r").is_some());
        for rejected in [
            "http://github.com/o/r",
            "https://evil.test/o/r",
            "https://github.com.evil.test/o/r",
            "https://evil.test/https://github.com/o/r",
            "https://github.com:8443/o/r",
            "https://user@github.com/o/r",
            "https://user:token@github.com/o/r",
            " https://github.com/o/r",
            "https://github.com/o/r\n",
            "https://github.com/o/\tr",
            "https://github.com/o r",
            "https://github.com/o/r\u{7}",
            "github.com/o/r",
            "",
        ] {
            assert!(https_url(rejected).is_none(), "{rejected:?}");
        }
    }
}
