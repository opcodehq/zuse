//! Which files hold credentials. Every platform asks this, also Windows, where
//! the native tools themselves do not run.
use std::path::Path;

pub fn sensitive(path: &Path) -> bool {
    path.components().any(|part| {
        let name = part.as_os_str().to_string_lossy();
        let lower = name.to_ascii_lowercase();
        name == ".env"
            || name.starts_with(".env.")
            || matches!(name.as_ref(), ".aws" | ".ssh" | ".netrc" | ".pgpass")
            || lower == "credentials"
            || lower.starts_with("credentials.")
            || ["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"]
                .iter()
                .any(|key| name == *key || name == format!("{key}.pub"))
            || [".pem", ".key", ".p12", ".pfx"]
                .iter()
                .any(|extension| lower.ends_with(extension))
    })
}
