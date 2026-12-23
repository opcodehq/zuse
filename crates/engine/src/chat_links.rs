//! Links that open a chat in the app, shared by the engine and its clients.
use sha2::{Digest, Sha256};
use zuse_protocol::{AuthState, WorkspaceScope};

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

pub fn cloud_workspace_locator(account: &str, organization: Option<&str>) -> String {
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

pub fn encode_component(value: &str) -> String {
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
