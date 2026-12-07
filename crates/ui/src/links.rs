//! Stable conversation links shared by sidebar copy actions and inbound URL routing.

use sha2::{Digest, Sha256};
use zuse_protocol::{AuthState, Chat, HarnessId, WorkspaceScope};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationDeepLink {
    pub chat_id: String,
    pub workspace: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessConversationLink {
    pub label: &'static str,
    pub url: String,
}

/// Opaque locator: enough to reject links for a different local/synced
/// workspace without putting device, user, or organization ids in the URL.
pub fn workspace_locator(
    scope: Option<WorkspaceScope>,
    auth: Option<&AuthState>,
    local_device_id: Option<&str>,
) -> Option<String> {
    let scope = scope?;
    let identity = match scope {
        WorkspaceScope::Synced | WorkspaceScope::Development => {
            let Some(AuthState::SignedIn { user, org_id }) = auth else {
                return None;
            };
            format!(
                "user:{}:org:{}",
                user.id,
                org_id.as_deref().unwrap_or("personal")
            )
        }
        WorkspaceScope::Local => format!("device:{}", local_device_id?),
    };
    let mut hash = Sha256::new();
    hash.update(format!("{scope:?}\0{identity}"));
    Some(format!("{:x}", hash.finalize())[..16].to_string())
}

pub(crate) fn cloud_workspace_locator(account: &str, organization: Option<&str>) -> String {
    let mut hash = Sha256::new();
    let identity = organization.map_or_else(|| format!("user:{account}"), |id| format!("org:{id}"));
    hash.update(format!("cloud\0{identity}"));
    format!("{:x}", hash.finalize())[..16].to_string()
}

pub fn zuse_conversation_link(chat_id: &str, workspace: &str) -> String {
    format!(
        "zuse://open/chat/{}?workspace={}",
        encode_component(chat_id),
        encode_component(workspace)
    )
}

pub fn parse_zuse_conversation_link(url: &str) -> Result<ConversationDeepLink, &'static str> {
    let rest = url
        .strip_prefix("zuse://open/chat/")
        .ok_or("not a Zuse conversation link")?;
    let (chat_id, query) = rest.split_once('?').ok_or("missing workspace locator")?;
    if chat_id.is_empty() || chat_id.contains('/') {
        return Err("invalid conversation id");
    }
    let workspace = query
        .split('&')
        .find_map(|part| part.strip_prefix("workspace="))
        .ok_or("missing workspace locator")?;
    Ok(ConversationDeepLink {
        chat_id: decode_component(chat_id)?,
        workspace: decode_component(workspace)?,
    })
}

/// `zuse://pair?link=<invitation>`: a computer's invitation, opened in the app
/// from a browser, chat or another app. The app confirms before connecting.
#[derive(Debug, Clone)]
pub struct PairDeepLink(pub zuse_remote::PairedTarget);

pub fn parse_pair_link(url: &str) -> Option<PairDeepLink> {
    let url = url::Url::parse(url).ok()?;
    if url.scheme() != "zuse"
        || url.host_str() != Some("pair")
        || !url.username().is_empty()
        || url.port().is_some()
    {
        return None;
    }
    let link = url
        .query_pairs()
        .find(|(key, _)| key == "link")
        .map(|(_, value)| value.into_owned())?;
    zuse_remote::PairedTarget::parse_link(&link)
        .ok()
        .map(PairDeepLink)
}

/// The `zuse://pair` form of an invitation, for opening it in the app.
pub fn pair_app_link(target: &zuse_remote::PairedTarget) -> Option<String> {
    let link = target.export_link().ok()?;
    let mut url = url::Url::parse("zuse://pair").ok()?;
    url.query_pairs_mut().append_pair("link", &link);
    Some(url.into())
}

/// `zuse://github/confirm?operation=…&code=…`: the GitHub connect page handing
/// its one-time code back to the app. Settings submits it only for the
/// operation it started itself, so a link from someone else's connect does
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubConfirmLink {
    pub operation_id: String,
    pub code: String,
}

/// Whether `url` is any `zuse://github/…` link. Those are never conversation
/// links, so malformed ones are dropped quietly rather than reported.
pub fn is_github_link(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| url.scheme() == "zuse" && url.host_str() == Some("github"))
}

pub fn parse_github_confirm_link(url: &str) -> Option<GithubConfirmLink> {
    const MAX_ID: usize = 64;
    let url = url::Url::parse(url).ok()?;
    if url.scheme() != "zuse"
        || url.host_str() != Some("github")
        || url.path() != "/confirm"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let (mut operation, mut code) = (None, None);
    for (key, value) in url.query_pairs() {
        let slot = match key.as_ref() {
            "operation" => &mut operation,
            "code" => &mut code,
            _ => return None,
        };
        if slot.replace(value.into_owned()).is_some() {
            return None;
        }
    }
    let operation_id = operation?;
    if operation_id.is_empty()
        || operation_id.len() > MAX_ID
        || !operation_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    // The server is the judge of the code; this only keeps junk out of it.
    let code: String = code?.chars().filter(|c| *c != '-').collect();
    if code.len() != 8 || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(GithubConfirmLink {
        operation_id,
        code: code.to_ascii_uppercase(),
    })
}

/// Only return schemes verified against the harness app. Hermes exposes a
/// candidate scheme, but its contract is not stable enough to put on users'
/// clipboards yet.
pub fn harness_conversation_link(chat: &Chat) -> Option<HarnessConversationLink> {
    let id = chat.harness_session_id.as_deref()?.trim();
    if id.is_empty() || chat.config.as_ref()?.harness != HarnessId::Codex {
        return None;
    }
    Some(HarnessConversationLink {
        label: "Codex conversation link",
        url: format!("codex://threads/{}", encode_component(id)),
    })
}

fn encode_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn decode_component(value: &str) -> Result<String, &'static str> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let encoded = bytes
                .get(index + 1..index + 3)
                .ok_or("invalid URL escape")?;
            let text = std::str::from_utf8(encoded).map_err(|_| "invalid URL escape")?;
            out.push(u8::from_str_radix(text, 16).map_err(|_| "invalid URL escape")?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "invalid UTF-8 in URL")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_or_foreign_links_are_rejected() {
        assert!(parse_zuse_conversation_link("https://example.com").is_err());
        assert!(parse_zuse_conversation_link("zuse://open/chat/id").is_err());
        assert!(parse_zuse_conversation_link("zuse://open/chat/%GG?workspace=x").is_err());
    }

    #[test]
    fn malformed_or_foreign_github_links_are_rejected() {
        for url in [
            "https://github/confirm?operation=op&code=ABCDEFGH",
            "zuse://open/confirm?operation=op&code=ABCDEFGH",
            "zuse://github/connect?operation=op&code=ABCDEFGH",
            "zuse://github/confirm/?operation=op&code=ABCDEFGH",
            "zuse://user@github/confirm?operation=op&code=ABCDEFGH",
            "zuse://github:1/confirm?operation=op&code=ABCDEFGH",
            "zuse://github/confirm?operation=op&code=ABCDEFGH#x",
            "zuse://github/confirm?code=ABCDEFGH",
            "zuse://github/confirm?operation=op",
            "zuse://github/confirm?operation=&code=ABCDEFGH",
            "zuse://github/confirm?operation=op&code=ABCDEFG",
            "zuse://github/confirm?operation=op&code=ABCDEFGHJ",
            "zuse://github/confirm?operation=op&code=ABCD%20EFGH",
            "zuse://github/confirm?operation=op%2Fx&code=ABCDEFGH",
            "zuse://github/confirm?operation=op&operation=op2&code=ABCDEFGH",
            "zuse://github/confirm?operation=op&code=ABCDEFGH&next=x",
            "zuse://github/confirm",
            "not a url",
        ] {
            assert_eq!(parse_github_confirm_link(url), None, "{url}");
        }
        let long = format!(
            "zuse://github/confirm?operation={}&code=ABCDEFGH",
            "a".repeat(65)
        );
        assert_eq!(parse_github_confirm_link(&long), None);
    }
}
