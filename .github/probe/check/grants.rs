use super::operands; use std::path::Path;
mod zuse_protocol { pub mod pasted_keys { pub const STORE_FOLDER: &str = "pasted-keys"; } }
pub fn sensitive(path: &Path) -> bool {
    path.components().any(|part| {
        // Windows and macOS open `.env` for `.ENV` too.
        let name = part.as_os_str().to_string_lossy().to_ascii_lowercase();
        matches!(
            name.as_str(),
            ".env" | ".aws" | ".ssh" | ".netrc" | ".pgpass" | "credentials"
        ) || name.starts_with(".env.")
            || name.starts_with("credentials.")
            || ["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"]
                .iter()
                .any(|key| name == *key || name == format!("{key}.pub"))
            || [".pem", ".key", ".p12", ".pfx"]
                .iter()
                .any(|extension| name.ends_with(extension))
    })
}
fn secret_path(path: &str) -> bool {
    let path = Path::new(path.trim());
    sensitive(path)
        || path.components().any(|part| {
            [".gnupg", zuse_protocol::pasted_keys::STORE_FOLDER]
                .iter()
                .any(|folder| part.as_os_str().eq_ignore_ascii_case(folder))
        })
}
pub(super) fn command_touches_credentials(command: &str, windows: bool) -> bool {
    let words: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || "\"'`=:;|&()<>,".contains(c))
        .filter(|word| !word.is_empty())
        .collect();
    let signs_in = words.windows(2).any(|pair| {
        pair[1] == "login"
            && matches!(
                pair[0],
                "auth" | "aws" | "az" | "docker" | "gcloud" | "npm" | "vercel"
            )
    });
    // `C:\project\.env`, also inside a script.
    let on_a_drive = words.windows(2).any(|pair| {
        matches!(pair[0].as_bytes(), [drive] if drive.is_ascii_alphabetic())
            && pair[1].starts_with('\\')
            && secret_path(&pair[1].replace('\\', "/"))
    });
    // `cat credentials` opens a file, `rg credentials` doesn't.
    let opens_key = |command: &str| {
        operands::operands(command).iter().any(|word| {
            !word.contains('\n')
                && word
                    .split(['=', ':', ',', '@'])
                    .any(|part| !part.is_empty() && secret_path(part))
        })
    };
    signs_in
        || on_a_drive
        || words.into_iter().any(|word| {
            // `credentials` and `item.key` alone are words or code.
            let path = word.contains('/')
                || (!word.ends_with(".key")
                    && (word.starts_with('.')
                        || word.starts_with("id_")
                        || [".pem", ".p12", ".pfx"]
                            .iter()
                            .any(|end| word.ends_with(end))));
            path && secret_path(word)
        })
        || opens_key(command)
        || (windows && opens_key(&command.replace('\\', "/")))
}
