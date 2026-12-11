//! Whether the signed-in account may see this cloud chat, read from the
//! account status and the account event feed. Only a definite change takes
//! a chat away: signing out, another account signing in, or the server
//! denying this account. Anything passing (a status stream that ends, a
//! feed that drops or reports a server hiccup) keeps the chat on screen;
//! the server checks access on every request anyway.
use serde_json::Value;

/// What one account status value means for a chat owned by `subject`
/// (within `organization`).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Check {
    /// The chat's owner is signed in, in the chat's scope. `label` names
    /// the account (its email or name) for messages if the owner leaves.
    Owner {
        label: Option<String>,
    },
    /// The owner is signed in under another organization scope. Not a loss
    /// of access by itself: requests in this chat's scope are refused by the
    /// engine and server until the scope returns.
    OtherScope,
    SignedOut,
    /// Another account is signed in.
    OtherAccount,
    /// The value names no account state (malformed or partial).
    Unknown,
}

pub(super) fn check(status: &Value, subject: &str, organization: Option<&str>) -> Check {
    let user = &status["user"];
    if user.is_null() {
        // An absent `user` key is not a sign-out; an explicit null is (the
        // engine reports null only once no session is saved).
        return if status.get("user").is_some() {
            Check::SignedOut
        } else {
            Check::Unknown
        };
    }
    let Some(id) = user["id"].as_str() else {
        return Check::Unknown;
    };
    if id != subject {
        return Check::OtherAccount;
    }
    if status["orgId"].as_str() != organization {
        return Check::OtherScope;
    }
    let label = ["email", "name"]
        .iter()
        .find_map(|key| user[key].as_str().map(str::trim).filter(|s| !s.is_empty()))
        .map(str::to_owned);
    Check::Owner { label }
}

/// Why a chat was taken away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Revocation {
    /// The server refused this account (or withdrew this chat).
    Denied,
    SignedOut,
    OtherAccount,
}
impl Revocation {
    pub(super) fn message(self, owner: Option<&str>) -> String {
        match (self, owner) {
            (Self::Denied, _) => "You no longer have access to this chat.".into(),
            (Self::SignedOut, Some(owner)) => format!("Sign in as {owner} to see this chat."),
            (Self::SignedOut, None) => "Sign in to see this chat.".into(),
            (Self::OtherAccount, Some(owner)) => {
                format!("This chat belongs to {owner}. Switch to that account to see it.")
            }
            (Self::OtherAccount, None) => "This chat belongs to another account.".into(),
        }
    }
}

/// What one account event feed frame (its `data`) means for this chat.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Feed {
    Ignore,
    /// Something about this chat may have changed: read its history again.
    Refresh,
    /// The feed dropped or hit a server error; invalidations may be missed
    /// until it is opened again.
    Reopen,
    /// The server withdrew this chat or refused this account.
    Revoke,
}

pub(super) fn feed(data: &Value, workspace: &str) -> Feed {
    let withdrawn = data["revokedWorkspaceIds"]
        .as_array()
        .is_some_and(|ids| ids.iter().any(|id| id == workspace));
    if withdrawn {
        return Feed::Revoke;
    }
    match data["type"].as_str() {
        // Only the server's refusal is a loss of access. Every other error
        // (an unavailable database, a replaced socket, a resync) is the
        // feed's own trouble, and a signed-out or switched account shows in
        // the account status.
        Some("error") if data["status"] == 403 => Feed::Revoke,
        Some("error" | "closed") => Feed::Reopen,
        Some("ready" | "reset" | "revalidate") => Feed::Refresh,
        _ if data["events"].as_array().is_some_and(|events| {
            events
                .iter()
                .any(|event| event["workspaceId"] == workspace || event["resourceId"] == workspace)
        }) =>
        {
            Feed::Refresh
        }
        _ => Feed::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_signed_out_or_different_account_is_a_change() {
        let owner = json!({"user":{"id":"owner","email":"owner@example.test"},"orgId":null});
        assert_eq!(
            check(&owner, "owner", None),
            Check::Owner {
                label: Some("owner@example.test".into())
            }
        );
        assert_eq!(
            check(&json!({"user":null,"orgId":null}), "owner", None),
            Check::SignedOut
        );
        assert_eq!(
            check(&json!({"user":{"id":"other"},"orgId":null}), "owner", None),
            Check::OtherAccount
        );
        assert_eq!(check(&json!({}), "owner", None), Check::Unknown);
        assert_eq!(
            check(&json!({"user":{"email":"x"}}), "owner", None),
            Check::Unknown
        );
    }

    #[test]
    fn organization_scope_is_compared_without_treating_it_as_another_account() {
        // A status without `orgId` (the engine had no workspace auth) is the
        // personal scope.
        assert!(matches!(
            check(&json!({"user":{"id":"owner"}}), "owner", None),
            Check::Owner { .. }
        ));
        assert!(matches!(
            check(
                &json!({"user":{"id":"owner"},"orgId":"team"}),
                "owner",
                Some("team")
            ),
            Check::Owner { .. }
        ));
        assert_eq!(
            check(
                &json!({"user":{"id":"owner"},"orgId":"team"}),
                "owner",
                None
            ),
            Check::OtherScope
        );
        assert_eq!(
            check(
                &json!({"user":{"id":"owner"},"orgId":null}),
                "owner",
                Some("team")
            ),
            Check::OtherScope
        );
    }

    #[test]
    fn feed_trouble_reopens_and_only_server_refusals_revoke() {
        // The server's error frame for any failure it hits while serving the
        // socket (a busy database answers 503 with cacheRevoked false). These
        // used to take the owner's open chat away until it was reselected.
        for data in [
            json!({"type":"error","code":"database_pool_exhausted","status":503,"cacheRevoked":false}),
            json!({"type":"error","code":"internal_error","status":500,"cacheRevoked":false}),
            json!({"type":"error","code":"account_event_device_replaced","status":409,"cacheRevoked":false}),
            json!({"type":"error","code":"account_event_scope_resync_required","status":409,"cacheRevoked":true}),
            json!({"type":"error","code":"cloud_event_access_denied","cacheRevoked":true}),
            json!({"type":"closed","cacheRevoked":true}),
        ] {
            assert_eq!(feed(&data, "task"), Feed::Reopen, "{data}");
        }
        assert_eq!(
            feed(
                &json!({"type":"error","code":"workspace_access_denied","status":403,"cacheRevoked":true}),
                "task"
            ),
            Feed::Revoke
        );
        assert_eq!(
            feed(
                &json!({"type":"events","events":[],"revokedWorkspaceIds":["task"]}),
                "task"
            ),
            Feed::Revoke
        );
        assert_eq!(
            feed(
                &json!({"type":"events","events":[],"revokedWorkspaceIds":["other"]}),
                "task"
            ),
            Feed::Ignore
        );
        for kind in ["ready", "reset", "revalidate"] {
            assert_eq!(
                feed(&json!({"type":kind,"cacheRevoked":true}), "task"),
                Feed::Refresh
            );
        }
        assert_eq!(
            feed(
                &json!({"type":"events","events":[{"kind":"workspace","resourceId":"task"}],"revokedWorkspaceIds":[]}),
                "task"
            ),
            Feed::Refresh
        );
        assert_eq!(feed(&json!({"type":"reconnecting"}), "task"), Feed::Ignore);
    }

    #[test]
    fn messages_name_the_expected_account_when_known() {
        assert_eq!(
            Revocation::OtherAccount.message(Some("owner@example.test")),
            "This chat belongs to owner@example.test. Switch to that account to see it."
        );
        assert_eq!(
            Revocation::OtherAccount.message(None),
            "This chat belongs to another account."
        );
        assert_eq!(
            Revocation::SignedOut.message(Some("owner@example.test")),
            "Sign in as owner@example.test to see this chat."
        );
    }
}
