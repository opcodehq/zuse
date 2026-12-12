//! Which account, organization and API origin cloud replies belong to, and
//! when a reply means that scope really changed.

/// One side of a scope comparison.
#[derive(Clone, Copy)]
pub(super) struct Scope<'a> {
    pub account: Option<&'a str>,
    pub organization: Option<&'a str>,
    pub origin: Option<&'a str>,
    /// The origin is the opener's guess, not a cloud reply.
    pub origin_provisional: bool,
}

/// What differs between the scope this view holds and a cloud reply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Change {
    pub account: bool,
    pub organization: bool,
    pub origin: bool,
}

impl Change {
    /// Only an established scope can change: a view that has not yet bound
    /// an account adopts the first reply, and a provisional origin is
    /// replaced by the engine's own.
    pub(super) fn between(current: Scope, reply: Scope) -> Self {
        let bound = current.account.is_some();
        Self {
            account: bound && current.account != reply.account,
            organization: bound && current.organization != reply.organization,
            origin: current.origin.is_some()
                && !current.origin_provisional
                && !same_origin(current.origin, reply.origin),
        }
    }

    pub(super) fn any(self) -> bool {
        self.account || self.organization || self.origin
    }

    /// One-time explanation shown as a notice, not an error.
    pub(super) fn notice(self) -> &'static str {
        if self.account || self.organization {
            "Switched to a different Cloud account. Repositories were reloaded for it; your previous draft was saved."
        } else {
            "Cloud server changed. Repositories were reloaded; your previous draft was saved."
        }
    }
}

/// Origins compare as URLs: `https://host` and `https://host/` are the same
/// server, as are differently cased hosts.
pub(super) fn same_origin(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => normalize(a) == normalize(b),
        (a, b) => a == b,
    }
}

fn normalize(origin: &str) -> String {
    url::Url::parse(origin.trim())
        .map(|url| url.as_str().trim_end_matches('/').to_owned())
        .unwrap_or_else(|_| origin.trim().trim_end_matches('/').to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope<'a>(account: &'a str, organization: Option<&'a str>, origin: &'a str) -> Scope<'a> {
        Scope {
            account: Some(account),
            organization,
            origin: Some(origin),
            origin_provisional: false,
        }
    }

    #[test]
    fn real_account_organization_and_server_changes_are_reported() {
        let reply = scope("owner", Some("team"), "https://api.example/");
        let change = Change::between(scope("other", Some("team"), "https://api.example"), reply);
        assert!(change.account && !change.organization && !change.origin);
        assert!(change.notice().contains("different Cloud account"));
        let change = Change::between(scope("owner", None, "https://api.example"), reply);
        assert!(change.organization && !change.account);
        let change = Change::between(scope("owner", Some("team"), "https://old.example"), reply);
        assert!(change.origin && !change.account && !change.organization);
        assert!(change.notice().contains("server changed"));
    }
}
